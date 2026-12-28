//! Win32 process / module / memory helpers for the Software Link subsystem.
//!
//! Everything here is read-mostly and scoped to processes the user is running
//! desktop software in: enumerate processes by exe name, resolve a module base,
//! read/write another process's memory (only adapters whose version check has
//! passed ever call `write`), and query PE file versions.

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ,
};
use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Process32FirstW, Process32NextW,
    MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Memory::{
    VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, MEM_PRIVATE,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(vkey: i32) -> i16;
    fn keybd_event(vk: u8, scan: u8, flags: u32, extra: usize);
}

/// 物理鼠标/数位板笔尖或侧键当前是否按下。发送任何合成面板点击前必须确认其为 false，
/// 避免合成点击与正在进行的笔画、拖动或数位板捕获重叠（表现为误触图层、笔画断线、
/// 回到画布第一下点击失效等）。笔尖按下在 Windows 中映射为 VK_LBUTTON。
pub fn physical_button_down() -> bool {
    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const VK_MBUTTON: i32 = 0x04;
    const VK_XBUTTON1: i32 = 0x05;
    const VK_XBUTTON2: i32 = 0x06;
    unsafe {
        [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
            .iter()
            .any(|&k| (GetAsyncKeyState(k) as u16 & 0x8000) != 0)
    }
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// One running process entry with its own executable file name (not just the path).
#[derive(Clone, Debug)]
pub struct ProcEntry {
    pub pid: u32,
    pub exe_name: String,
    pub exe_path: String,
}

/// `(pid, full exe path)` for every running process whose exe name matches one of `names`
/// (case-insensitive, with or without `.exe`).
pub fn find_processes(names: &[&str]) -> Vec<(u32, String)> {
    all_processes_by_names(names).into_iter().map(|p| (p.pid, p.exe_path)).collect()
}

/// Full process entries (pid, exe file name, full image path) for the given exe names.
struct ProcSnapCache {
    at: std::time::Instant,
    raw: Vec<(u32, String)>,
    paths: std::collections::HashMap<u32, String>,
}
static PROC_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<ProcSnapCache>>> = std::sync::OnceLock::new();

fn cached_process_list() -> Vec<(u32, String)> {
    let cell = PROC_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = guard.as_ref() {
        if s.at.elapsed() < std::time::Duration::from_millis(200) {
            return s.raw.clone();
        }
    }
    let mut raw: Vec<(u32, String)> = Vec::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut pe = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut pe).is_ok();
            while ok {
                raw.push((pe.th32ProcessID, from_wide(&pe.szExeFile)));
                ok = Process32NextW(snap, &mut pe).is_ok();
            }
            let _ = CloseHandle(snap);
        }
    }
    let mut paths = match guard.as_ref() {
        Some(prev) => prev.paths.clone(),
        None => std::collections::HashMap::new(),
    };
    let live: std::collections::HashSet<u32> = raw.iter().map(|(p, _)| *p).collect();
    paths.retain(|pid, _| live.contains(pid));
    let out = raw.clone();
    *guard = Some(ProcSnapCache { at: std::time::Instant::now(), raw, paths });
    out
}

pub fn all_processes_by_names(names: &[&str]) -> Vec<ProcEntry> {
    let wanted: Vec<String> = names
        .iter()
        .map(|n| {
            let l = n.to_ascii_lowercase();
            if l.ends_with(".exe") { l } else { format!("{l}.exe") }
        })
        .collect();
    let raw = cached_process_list();
    let cell = PROC_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    let Some(snap) = guard.as_mut() else { return Vec::new() };
    let mut out = Vec::new();
    for (pid, exe_name) in raw {
        if wanted.contains(&exe_name.to_ascii_lowercase()) {
            let exe_path = if let Some(p) = snap.paths.get(&pid) {
                p.clone()
            } else {
                let p = process_image_path(pid).unwrap_or_default();
                snap.paths.insert(pid, p.clone());
                p
            };
            out.push(ProcEntry { pid, exe_name, exe_path });
        }
    }
    out
}

/// Whether a process with this PID still exists (independent of our access rights).
pub fn process_exists(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => {
                let mut code = 0u32;
                let alive = windows::Win32::System::Threading::GetExitCodeProcess(h, &mut code).is_ok() && code == 259; // STILL_ACTIVE
                let _ = CloseHandle(h);
                alive
            }
            Err(_) => false,
        }
    }
}

/// 窗口仍存在、属于指定 PID 且没有处于“未响应”状态；面板点击/消息投递前用于保护绘画软件。
pub fn window_responsive_for_pid(hwnd: isize, pid: u32) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsHungAppWindow, IsWindow};
    if hwnd == 0 || pid == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    unsafe {
        if !IsWindow(h).as_bool() {
            return false;
        }
        let mut owner = 0u32;
        GetWindowThreadProcessId(h, Some(&mut owner));
        if owner != pid {
            return false;
        }
        !IsHungAppWindow(h).as_bool()
    }
}

/// 判断某进程是否有可见的顶层窗口处于“未响应”（挂起）状态。用于在发送最终颜色写入前
/// 先做一次护栏检查，避免把同步写入/消息投递塞进已经卡死的绘画软件 UI 线程。
pub fn process_has_hung_window(pid: u32) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsHungAppWindow, IsWindowVisible};
    struct Ctx {
        pid: u32,
        saw_visible: bool,
        hung: bool,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> windows::Win32::Foundation::BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        if !IsWindowVisible(hwnd).as_bool() {
            return true.into();
        }
        let mut owner = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        if owner == ctx.pid {
            ctx.saw_visible = true;
            if IsHungAppWindow(hwnd).as_bool() {
                ctx.hung = true;
                return false.into();
            }
        }
        true.into()
    }
    let mut ctx = Ctx { pid, saw_visible: false, hung: false };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.saw_visible && ctx.hung
}

/// Process creation time in 100 ns FILETIME ticks since 1601 (stable for the lifetime of a
/// process and different for a reused PID). `None` when the process is inaccessible.
pub fn process_creation_time(pid: u32) -> Option<u64> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut created = windows::Win32::Foundation::FILETIME::default();
        let mut exited = windows::Win32::Foundation::FILETIME::default();
        let mut kernel = windows::Win32::Foundation::FILETIME::default();
        let mut user = windows::Win32::Foundation::FILETIME::default();
        let r = windows::Win32::System::Threading::GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(h);
        if r.is_ok() {
            Some(((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64)
        } else {
            None
        }
    }
}

/// PID of the process owning the current foreground window (0 when unknown).
pub fn foreground_pid() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return 0;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid
    }
}

/// 当前前台窗口是否属于 ArtKit（主程序/调色面板）。用户在 ArtKit 里选色时
/// 前台可能是 ArtKit 主窗口，此时仍应允许向绘画软件发送受控的同步面板点击。
pub fn foreground_is_artkit() -> bool {
    let pid = foreground_pid();
    if pid == 0 {
        return false;
    }
    match process_image_path(pid) {
        Some(path) => {
            let lower = path.to_lowercase();
            lower.contains("artkit") || path.contains("铜锣烧")
        }
        None => false,
    }
}

/// True only when the real cursor is over a window owned by `pid`.
/// ArtKit's floating palette is a WS_EX_NOACTIVATE tool window: clicking or dragging it
/// leaves the drawing app as the foreground process, so `foreground_pid()` alone cannot
/// tell that the user is still interacting with ArtKit. Any synthetic click to the drawing
/// app during that interaction can steal mouse capture and make the native colour wheel
/// twitch / land on other controls, so wheel clicks must require this check as well.
pub fn cursor_over_pid(pid: u32) -> bool {
    #[repr(C)]
    struct Pt {
        x: i32,
        y: i32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn GetCursorPos(pt: *mut Pt) -> i32;
        fn WindowFromPoint(pt: Pt) -> isize;
        fn GetAncestor(hwnd: isize, flags: u32) -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    }
    if pid == 0 {
        return false;
    }
    unsafe {
        let mut pt = Pt { x: 0, y: 0 };
        if GetCursorPos(&mut pt) == 0 {
            return false;
        }
        let hit = WindowFromPoint(pt);
        if hit == 0 {
            return false;
        }
        let root = GetAncestor(hit, 2); // GA_ROOT
        let target = if root != 0 { root } else { hit };
        let mut wpid = 0u32;
        GetWindowThreadProcessId(target, &mut wpid);
        wpid == pid
    }
}

/// True when the real hardware cursor is inside the given rectangle in `hwnd` client coordinates.
/// Synthetic panel clicks must only be sent while the physical cursor is already over that panel:
/// otherwise the drawing app can combine the posted message coordinates with the real cursor
/// position and enter a stuck canvas-pan/drag state (observed in 优动漫 PAINT and 画世界 Pro).
pub fn cursor_in_client_rect(hwnd: isize, left: i32, top: i32, right: i32, bottom: i32) -> bool {
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    if hwnd == 0 || right <= left || bottom <= top {
        return false;
    }
    let h = HWND(hwnd as *mut std::ffi::c_void);
    let mut a = POINT { x: left, y: top };
    let mut b = POINT { x: right, y: bottom };
    unsafe {
        if ClientToScreen(h, &mut a).0 == 0 || ClientToScreen(h, &mut b).0 == 0 {
            return false;
        }
    }
    let mut cur = POINT::default();
    if unsafe { GetCursorPos(&mut cur) }.is_err() {
        return false;
    }
    cur.x >= a.x && cur.x <= b.x && cur.y >= a.y && cur.y <= b.y
}

/// Shared safety gate for synthetic clicks into a drawing app's native colour panel.
/// Requires: the app owns the foreground, the real cursor is resting over that same app
/// (never over the ArtKit palette), no physical mouse/stylus button is held down, and
/// there has been no real user input for a short settle window.
pub fn wheel_click_environment_safe(pid: u32) -> bool {
    if pid == 0 || foreground_pid() != pid || !cursor_over_pid(pid) || physical_button_down() {
        return false;
    }
    system_idle_seconds() >= 0.35
}

/// 从调色面板触发最终写色时，绘画软件可能已被面板抢走前台，且真实光标停在面板上。
/// 允许在“面板可见 + 无按键按下 + 短暂停稳 + 前台是目标软件或 ArtKit 自身”时执行一次
/// 带光标临时定位的原生面板同步（调用方必须在点击期间把光标放到目标色环面板内，
/// 结束后立即恢复，避免软件把合成消息和画布上的真实光标组合成拖动）。
pub fn palette_wheel_click_allowed(pid: u32) -> bool {
    if pid == 0 || !palette_window_visible() || physical_button_down() {
        return false;
    }
    if system_idle_seconds() < 0.02 {
        return false;
    }
    if foreground_pid() == pid {
        return true;
    }
    let fg = foreground_pid();
    if fg == 0 {
        return false;
    }
    cached_process_list().iter().any(|(p, name)| *p == fg && {
        let n = name.to_ascii_lowercase();
        n == "artkit.exe" || n.starts_with("artkit-")
    })
}

/// 把系统光标临时定位到目标窗口的客户区坐标，离开作用域时自动恢复原位置。
/// 只用于“开启色轮同步”后的一次最终确认点击；若用户在此期间移动了鼠标（位置已变），
/// 不覆盖用户的新位置。
pub struct CursorHop {
    saved: Option<(i32, i32)>,
    moved_to: Option<(i32, i32)>,
}

impl CursorHop {
    pub fn to_client(hwnd: isize, x: i32, y: i32) -> Self {
        use windows::Win32::Foundation::{HWND, POINT};
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};
        let mut saved = POINT::default();
        if unsafe { GetCursorPos(&mut saved) }.is_err() {
            return Self { saved: None, moved_to: None };
        }
        let mut p = POINT { x, y };
        let ok = unsafe { ClientToScreen(HWND(hwnd as *mut c_void), &mut p).as_bool() };
        if !ok {
            return Self { saved: Some((saved.x, saved.y)), moved_to: None };
        }
        let moved = unsafe { SetCursorPos(p.x, p.y) }.is_ok();
        if moved {
            std::thread::sleep(std::time::Duration::from_millis(6));
        }
        Self {
            saved: Some((saved.x, saved.y)),
            moved_to: moved.then_some((p.x, p.y)),
        }
    }
}

impl Drop for CursorHop {
    fn drop(&mut self) {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};
        let (Some((sx, sy)), Some((tx, ty))) = (self.saved, self.moved_to) else { return };
        let mut cur = POINT::default();
        let still_there = unsafe { GetCursorPos(&mut cur) }.is_ok()
            && (cur.x - tx).abs() <= 3
            && (cur.y - ty).abs() <= 3;
        if still_there {
            unsafe {
                let _ = SetCursorPos(sx, sy);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

/// 原生色环面板的点击/取像素依赖屏幕画面位于最前方：调色面板和其它窗口可能遮住目标
/// 软件的色环，导致检测失败或点击落到遮挡窗口上。这里在受控点击期间把目标窗口临时
/// 提到前台，离开作用域时恢复之前的前台窗口（通常是 ArtKit 调色面板），避免用户拖完
/// 一次调色后焦点被目标软件抢走。
pub struct ForegroundSwitch {
    saved: isize,
    target: isize,
    switched: bool,
}

impl ForegroundSwitch {
    pub fn raise(hwnd: isize) -> Self {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            BringWindowToTop, GetForegroundWindow, IsIconic, SetForegroundWindow, ShowWindow,
            SwitchToThisWindow, SW_RESTORE, SW_SHOW,
        };
        let fg = unsafe { GetForegroundWindow() };
        let saved = fg.0 as isize;
        if hwnd == 0 || saved == hwnd {
            return Self { saved, target: hwnd, switched: false };
        }
        let target = HWND(hwnd as *mut c_void);
        let mut reached = false;
        for _ in 0..2 {
            unsafe {
                if IsIconic(target).as_bool() {
                    let _ = ShowWindow(target, SW_RESTORE);
                } else {
                    let _ = ShowWindow(target, SW_SHOW);
                }
                // 后台进程直接 SetForegroundWindow 会被前台锁拒绝；短暂模拟 Alt 键按下
                // 并同时 SetForegroundWindow + SwitchToThisWindow 可稳定取得前台。
                keybd_event(0x12, 0, 0, 0);
                std::thread::sleep(std::time::Duration::from_millis(30));
                let _ = SetForegroundWindow(target);
                let _ = BringWindowToTop(target);
                SwitchToThisWindow(target, true);
                keybd_event(0x12, 0, 2, 0);
            }
            for _ in 0..10 {
                std::thread::sleep(std::time::Duration::from_millis(8));
                if unsafe { GetForegroundWindow() } == target {
                    reached = true;
                    break;
                }
            }
            if reached {
                break;
            }
        }
        if reached {
            // 等 DWM 把目标窗口真正合成到屏幕上，避免紧接着的桌面 BitBlt 仍抓到
            // 之前覆盖在上面的窗口（色环检测会误判为被遮挡/折叠）。
            std::thread::sleep(std::time::Duration::from_millis(55));
        }
        Self { saved, target: hwnd, switched: true }
    }
}

impl Drop for ForegroundSwitch {
    fn drop(&mut self) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            BringWindowToTop, IsWindow, SetForegroundWindow, SwitchToThisWindow,
        };
        if !self.switched || self.saved == 0 || self.saved == self.target {
            return;
        }
        let saved_hwnd = HWND(self.saved as *mut c_void);
        if !unsafe { IsWindow(saved_hwnd).as_bool() } {
            return;
        }
        unsafe {
            keybd_event(0x12, 0, 0, 0);
            std::thread::sleep(std::time::Duration::from_millis(12));
            let _ = BringWindowToTop(saved_hwnd);
            SwitchToThisWindow(saved_hwnd, true);
            let _ = SetForegroundWindow(saved_hwnd);
            keybd_event(0x12, 0, 2, 0);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Whether the floating ArtKit colour palette window is currently on screen.
/// Cached briefly: several fast-watch threads query it, and `FindWindowW` is not free.
pub fn palette_window_visible() -> bool {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsWindowVisible};
    static CACHE: OnceLock<Mutex<(Instant, bool)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((Instant::now() - Duration::from_secs(1), false)));
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    if g.0.elapsed() < Duration::from_millis(80) {
        return g.1;
    }
    let vis = unsafe {
        let title: Vec<u16> = "铜锣烧工具箱 · 取色面板".encode_utf16().chain(std::iter::once(0)).collect();
        match FindWindowW(None, PCWSTR(title.as_ptr())) {
            Ok(hwnd) if !hwnd.0.is_null() => IsWindowVisible(hwnd).as_bool(),
            _ => false,
        }
    };
    *g = (Instant::now(), vis);
    vis
}

/// Cheap demand check for the fast reverse-sync watcher threads:
/// palette visible + a supported drawing application owns the foreground window + recent user input.
pub fn fast_watch_demand_global() -> bool {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    // Six fast-watch threads ask on every tick; share one calculation for 10 ms so the
    // foreground/idle/process checks do not multiply by thread count.
    static CACHE: OnceLock<Mutex<(Instant, bool)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((Instant::now() - Duration::from_secs(1), false)));
    {
        let g = cache.lock().unwrap_or_else(|e| e.into_inner());
        if g.0.elapsed() < Duration::from_millis(10) {
            return g.1;
        }
    }
    let result = {
        if !palette_window_visible() || system_idle_seconds() >= 8.0 {
            false
        } else {
            let fg = foreground_pid();
            if fg == 0 {
                false
            } else {
                const NAMES: [&str; 7] = [
                    "photoshop.exe",
                    "clipstudiopaint.exe",
                    "udmpaintpro.exe",
                    "udmpaint.exe",
                    "sai2.exe",
                    "krita.exe",
                    "hsjpro.exe",
                ];
                cached_process_list()
                    .iter()
                    .any(|(p, name)| *p == fg && NAMES.iter().any(|n| name.eq_ignore_ascii_case(n)))
            }
        }
    };
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    *g = (Instant::now(), result);
    result
}

/// Whether the current ArtKit plugin process runs elevated (admin token).
/// Used to explain `打开进程失败` as a privilege mismatch rather than guessing.
pub fn is_self_elevated() -> bool {
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        );
        let _ = CloseHandle(token);
        ok.is_ok() && elev.TokenIsElevated != 0
    }
}

/// Whether another process runs with an elevated (admin) token. `None` when the
/// process cannot be opened for token query (e.g. different privilege level).
pub fn process_is_elevated(pid: u32) -> Option<bool> {
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::OpenProcessToken;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut token = HANDLE::default();
        if OpenProcessToken(h, TOKEN_QUERY, &mut token).is_err() {
            let _ = CloseHandle(h);
            return None;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, Some(&mut elev as *mut _ as *mut c_void), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut ret);
        let _ = CloseHandle(token);
        let _ = CloseHandle(h);
        ok.ok().map(|_| elev.TokenIsElevated != 0)
    }
}

/// ProductName from the PE version resource (`""` when absent).
pub fn file_product_name(path: &str) -> String {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let w = wide(path);
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), Some(&mut handle));
        if size == 0 {
            return String::new();
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(PCWSTR(w.as_ptr()), 0, size, buf.as_mut_ptr() as *mut c_void).is_err() {
            return String::new();
        }
        let path: Vec<u16> = "\\VarFileInfo\\Translation".encode_utf16().chain(std::iter::once(0)).collect();
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if !VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(path.as_ptr()), &mut ptr, &mut len).as_bool()
            || ptr.is_null()
            || len < 4
        {
            return String::new();
        }
        let lang = *(ptr as *const u16);
        let cp = *(ptr as *const u16).add(1);
        let sub = format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\ProductName");
        let subw: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
        let mut vptr: *mut c_void = std::ptr::null_mut();
        let mut vlen = 0u32;
        if !VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(subw.as_ptr()), &mut vptr, &mut vlen).as_bool()
            || vptr.is_null()
        {
            return String::new();
        }
        let chars = std::slice::from_raw_parts(vptr as *const u16, vlen as usize);
        let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
        String::from_utf16_lossy(&chars[..end]).trim().to_string()
    }
}

/// One entry from the registry `Uninstall` keys: (DisplayName, InstallLocation, DisplayVersion).
#[derive(Clone, Debug, Default)]
pub struct UninstallEntry {
    pub display_name: String,
    pub install_location: String,
    pub display_version: String,
}

fn reg_value_string(parent: HKEY, value: &str) -> Option<String> {
    unsafe {
        let vw: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let mut len = 0u32;
        let mut ty = windows::Win32::System::Registry::REG_VALUE_TYPE(0);
        let probe = RegQueryValueExW(
            parent,
            PCWSTR(vw.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut len),
        );
        if !probe.is_ok() || len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let r = RegQueryValueExW(
            parent,
            PCWSTR(vw.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        );
        if !r.is_ok() {
            return None;
        }
        let chars = std::slice::from_raw_parts(buf.as_ptr() as *const u16, (len as usize / 2).max(1));
        Some(from_wide(chars).trim().to_string())
    }
}

/// Enumerate every registered uninstall entry across HKLM (native + WOW6432Node) and HKCU.
/// Returns an empty vec on any registry access failure; never panics.
pub fn registry_uninstall_entries() -> Vec<UninstallEntry> {
    let mut out = Vec::new();
    let roots: &[(HKEY, &str)] = &[
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];
    for &(hkey, sub) in roots {
        unsafe {
            let mut root = HKEY::default();
            let sw: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
            if !RegOpenKeyExW(hkey, PCWSTR(sw.as_ptr()), Default::default(), KEY_READ, &mut root).is_ok() {
                continue;
            }
            let mut idx = 0u32;
            loop {
                let mut name = vec![0u16; 512];
                let mut len = 512u32;
                if !RegEnumKeyExW(
                    root,
                    idx,
                    windows::core::PWSTR(name.as_mut_ptr()),
                    &mut len,
                    None,
                    windows::core::PWSTR(std::ptr::null_mut()),
                    None,
                    None,
                )
                .is_ok()
                {
                    break;
                }
                if let Some(dn) = reg_value_string(root, "DisplayName") {
                    let loc = reg_value_string(root, "InstallLocation").unwrap_or_default();
                    let ver = reg_value_string(root, "DisplayVersion").unwrap_or_default();
                    out.push(UninstallEntry { display_name: dn, install_location: loc, display_version: ver });
                }
                idx += 1;
            }
            let _ = RegCloseKey(root);
        }
    }
    out
}

/// Product version string from the PE `ProductVersion` VS string resource (`""` when absent).
pub fn file_product_version(path: &str) -> String {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let w = wide(path);
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), Some(&mut handle));
        if size == 0 {
            return String::new();
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(PCWSTR(w.as_ptr()), 0, size, buf.as_mut_ptr() as *mut c_void).is_err() {
            return String::new();
        }
        let path: Vec<u16> = "\\VarFileInfo\\Translation".encode_utf16().chain(std::iter::once(0)).collect();
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if !VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(path.as_ptr()), &mut ptr, &mut len).as_bool()
            || ptr.is_null()
            || len < 4
        {
            return String::new();
        }
        let lang = *(ptr as *const u16);
        let cp = *(ptr as *const u16).add(1);
        let sub = format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\ProductVersion");
        let subw: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
        let mut vptr: *mut c_void = std::ptr::null_mut();
        let mut vlen = 0u32;
        if !VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(subw.as_ptr()), &mut vptr, &mut vlen).as_bool()
            || vptr.is_null()
        {
            return String::new();
        }
        let chars = std::slice::from_raw_parts(vptr as *const u16, vlen as usize);
        String::from_utf16_lossy(&chars[..end_or_len(chars)]).trim().to_string()
    }
}

fn end_or_len(chars: &[u16]) -> usize {
    chars.iter().position(|&c| c == 0).unwrap_or(chars.len())
}

#[cfg(test)]
mod version_info_tests {
    use super::*;

    #[test]
    fn csp_pe_product_strings_are_not_truncated() {
        let p = r"C:\Program Files\CELSYS\CLIP STUDIO 1.5\CLIP STUDIO PAINT\CLIPStudioPaint.exe";
        if !std::path::Path::new(p).is_file() {
            return;
        }
        let name = file_product_name(p);
        let ver = file_product_version(p);
        eprintln!("name={name:?} version={ver:?}");
        assert!(name.contains("CLIP STUDIO PAINT"), "product name truncated: {name:?}");
        assert!(ver.starts_with("5.2.1"), "product version truncated: {ver:?}");
    }
}

/// Full image path of a process (empty string when inaccessible).
pub fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), windows::core::PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        if r.is_ok() { Some(String::from_utf16_lossy(&buf[..len as usize])) } else { None }
    }
}

/// Base address of the module whose file name equals `exe_name` inside `pid`.
pub fn module_base(pid: u32, exe_name: &str) -> Option<usize> {
    let want = exe_name.to_ascii_lowercase();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid).ok()?;
        let mut me = MODULEENTRY32W { dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
        let mut ok = Module32FirstW(snap, &mut me).is_ok();
        let mut found = None;
        while ok {
            let name = from_wide(&me.szModule).to_ascii_lowercase();
            if name == want {
                found = Some(me.modBaseAddr as usize);
                break;
            }
            ok = Module32NextW(snap, &mut me).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// Handle to another process opened for memory inspection (and optionally writing).
pub struct ProcessMem {
    handle: HANDLE,
    pub pid: u32,
    pub writable: bool,
}

// SAFETY: `ProcessMem` only wraps a Windows kernel handle + plain integers. The handle is not
// thread-affine (ReadProcessMemory / WriteProcessMemory / CloseHandle accept it from any thread)
// and every `LinkManager` that owns one is only accessed while holding its mutex, so moving the
// value to a worker thread (or protecting it with a mutex) is sound.
unsafe impl Send for ProcessMem {}

impl ProcessMem {
    pub fn open(pid: u32, write: bool) -> Result<Self, String> {
        let mut access =
            PROCESS_VM_READ | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_QUERY_INFORMATION;
        if write {
            access |= PROCESS_VM_WRITE | PROCESS_VM_OPERATION;
        }
        unsafe {
            match OpenProcess(access, false, pid) {
                Ok(h) if !h.is_invalid() => Ok(Self { handle: h, pid, writable: write }),
                _ => Err(format!("无法打开进程 {pid}（权限不足或进程已退出）")),
            }
        }
    }

    /// Read into a caller-provided buffer so scans can reuse a single 4 MiB scratch block
/// instead of allocating/freeing one per chunk (Windows heap otherwise retains ~60 MiB).
    fn read_into(&self, addr: usize, buf: &mut [u8]) -> bool {
        let len = buf.len();
        if addr == 0 || len == 0 {
            return false;
        }
        let mut got = 0usize;
        unsafe {
            ReadProcessMemory(self.handle, addr as *const c_void, buf.as_mut_ptr() as *mut c_void, len, Some(&mut got)).is_ok()
                && got == len
        }
    }

    pub fn read(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
        if addr == 0 || len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len];
        if self.read_into(addr, &mut buf) {
            Some(buf)
        } else {
            None
        }
    }

    pub fn read_u32(&self, addr: usize) -> Option<u32> {
        self.read(addr, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_u64(&self, addr: usize) -> Option<u64> {
        self.read(addr, 8).map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    /// Scan committed private read/write regions for an 8-byte pattern, returning the
    /// addresses of up to `max_results` matches.  Reads in 4 MiB chunks so huge heaps do
    /// not allocate one giant buffer; only the bytes are inspected, nothing is written.
    pub fn scan_private_rw_qcolor(&self, pattern: &[u8; 8], max_results: usize) -> Vec<usize> {
        // First pass only looks at normal heap/allocator regions (≤ 4 MiB): 画世界 Pro 的
        // QColor 副本都在这些小块里，跳过大块图像/缓存缓冲区可把附加扫描从近 1 GB 降到
        // ~350 MB；若版本变化没找到，再退回全量扫描。
        let mut out: Vec<usize> = Vec::new();
        for &limit in &[4usize * 1024 * 1024, usize::MAX] {
            self.scan_private_rw_qcolor_pass(pattern, max_results, limit, &mut out);
            if !out.is_empty() {
                break;
            }
        }
        out
    }

    /// Scan private RW regions for Qt 6 16-bit QColor values (`aa aa rr rr gg gg bb bb`)
    /// whose 8-bit high channels are within `tolerance` of `target`.
    ///
    /// 画世界 Pro 的真实 QColor 是 16 位精度：从配置/预设启动时通道低字节恰好等于高字节，
    /// 但一旦用户在色轮/色块上操作过，通道会变成任意 16 位值（如 `d0 d1`），配置里只保存
    /// 四舍五入后的 8 位 `#RRGGBB`。因此不能再用精确 8 字节匹配定位前景色副本。
    pub fn scan_private_rw_qcolor_near(&self, target: (u8, u8, u8), tolerance: u8, max_results: usize) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for &limit in &[4usize * 1024 * 1024, usize::MAX] {
            self.scan_private_rw_qcolor_near_pass(target, tolerance, max_results, limit, &mut out);
            if !out.is_empty() {
                break;
            }
        }
        out
    }

    /// 全量扫描所有 private RW 区域（不跳过 >4 MiB 的分配），用于需要同时改写全部活跃
    /// QColor 副本的场景。画世界 Pro 的真实前景色副本有相当一部分位于大块堆分配中，
    /// 只扫小块会漏掉活跃副本，导致写入后界面/画笔仍使用旧色。
    pub fn scan_private_rw_qml_color_near_all(
        &self,
        target: (u8, u8, u8),
        tolerance: u8,
        max_results: usize,
    ) -> Vec<usize> {
        let mut out = Vec::new();
        self.scan_private_rw_qml_color_near_pass(target, tolerance, max_results, usize::MAX, &mut out);
        out
    }

    fn scan_private_rw_qml_color_near_pass(
        &self,
        target: (u8, u8, u8),
        tolerance: u8,
        max_results: usize,
        max_region: usize,
        out: &mut Vec<usize>,
    ) {
        // 画世界 Pro 画笔实际读取的前景色是 Qt/QML 颜色属性对象：
        // `01 00 00 00 <B G R A=FF> 00 00 00 00 00 00 00 00`，返回颜色字段地址。
        const CHUNK: usize = 4 * 1024 * 1024;
        let mut scratch = vec![0u8; CHUNK];
        let (tr, tg, tb) = target;
        let tol = tolerance as i16;
        let mut addr: usize = 0;
        let max_addr: usize = 0x7FFF_FFFF_0000;
        while addr < max_addr && out.len() < max_results {
            let mut mbi = MEMORY_BASIC_INFORMATION::default();
            let n = unsafe {
                VirtualQueryEx(
                    self.handle,
                    Some(addr as *const c_void),
                    &mut mbi,
                    std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if n == 0 {
                break;
            }
            let base = mbi.BaseAddress as usize;
            let size = mbi.RegionSize;
            if size == 0 {
                addr = addr.saturating_add(0x1000);
                continue;
            }
            let next = base.saturating_add(size);
            let is_private = mbi.Type == MEM_PRIVATE;
            let committed = mbi.State == MEM_COMMIT;
            let prot = mbi.Protect.0 & 0xff;
            let readable = matches!(prot, 0x04 | 0x08 | 0x40 | 0x80);
            if committed && is_private && readable && size <= max_region {
                let mut off = 0usize;
                while off < size && out.len() < max_results {
                    let len = (size - off).min(CHUNK);
                    if self.read_into(base + off, &mut scratch[..len]) {
                        let buf = &scratch[..len];
                        let mut i = 0usize;
                        while i + 16 <= buf.len() && out.len() < max_results {
                            if buf[i] == 0x01
                                && buf[i + 1] == 0
                                && buf[i + 2] == 0
                                && buf[i + 3] == 0
                                && buf[i + 7] == 0xff
                                && buf[i + 9..i + 16].iter().all(|&b| b == 0)
                                && buf[i + 8] <= 0x08
                            {
                                let r = buf[i + 6] as i16;
                                let g = buf[i + 5] as i16;
                                let b = buf[i + 4] as i16;
                                if (r - tr as i16).abs() <= tol
                                    && (g - tg as i16).abs() <= tol
                                    && (b - tb as i16).abs() <= tol
                                {
                                    out.push(base + off + i + 4);
                                    i += 16;
                                    continue;
                                }
                            }
                            i += 1;
                        }
                    }
                    off += len;
                }
            }
            if next <= addr {
                break;
            }
            addr = next;
        }
    }

    pub fn scan_private_rw_qcolor_near_all(&self, target: (u8, u8, u8), tolerance: u8, max_results: usize) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        self.scan_private_rw_qcolor_near_pass(target, tolerance, max_results, usize::MAX, &mut out);
        out
    }

    /// Scan committed private RW regions for a byte pattern (overlapping matches allowed).
    /// Used to find live copies of a colour struct held by drawing apps outside the primary slot.
    pub fn scan_private_rw_bytes_all(&self, pattern: &[u8], max_results: usize) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        if pattern.len() < 8 || pattern.len() > 256 {
            return out;
        }
        self.scan_private_rw_bytes_pass(pattern, max_results, usize::MAX, &mut out);
        out
    }

    pub fn scan_private_rw_bytes(&self, pattern: &[u8], max_results: usize) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        if pattern.len() < 8 || pattern.len() > 256 {
            return out;
        }
        for &limit in &[4usize * 1024 * 1024, 128 * 1024 * 1024, usize::MAX] {
            self.scan_private_rw_bytes_pass(pattern, max_results, limit, &mut out);
            if !out.is_empty() {
                break;
            }
        }
        out
    }

    fn scan_private_rw_bytes_pass(&self, pattern: &[u8], max_results: usize, max_region: usize, out: &mut Vec<usize>) {
        const CHUNK: usize = 4 * 1024 * 1024;
        let mut scratch = vec![0u8; CHUNK];
        let mut addr: usize = 0;
        let max_addr: usize = 0x7FFF_FFFF_0000;
        let m = pattern.len();
        while addr < max_addr && out.len() < max_results {
            let mut mbi = MEMORY_BASIC_INFORMATION::default();
            let n = unsafe {
                VirtualQueryEx(
                    self.handle,
                    Some(addr as *const c_void),
                    &mut mbi,
                    std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if n == 0 {
                break;
            }
            let base = mbi.BaseAddress as usize;
            let size = mbi.RegionSize;
            if size == 0 {
                addr = addr.saturating_add(0x1000);
                continue;
            }
            let next = base.saturating_add(size);
            let is_private = mbi.Type == MEM_PRIVATE;
            let committed = mbi.State == MEM_COMMIT;
            let prot = mbi.Protect.0 & 0xff;
            let readable = matches!(prot, 0x04 | 0x08 | 0x40 | 0x80);
            let writable = matches!(prot, 0x04 | 0x08);
            if committed && is_private && readable && writable && size <= max_region {
                let mut off = 0usize;
                while off < size && out.len() < max_results {
                    let len = (size - off).min(CHUNK);
                    if self.read_into(base + off, &mut scratch[..len]) {
                        let buf = &scratch[..len];
                        if buf.len() >= m {
                            let mut i = 0usize;
                            while i + m <= buf.len() && out.len() < max_results {
                                if buf[i..i + m] == *pattern {
                                    out.push(base + off + i);
                                    i += m;
                                    continue;
                                }
                                i += 1;
                            }
                        }
                    }
                    off += len;
                }
            }
            if next <= addr {
                break;
            }
            addr = next;
        }
    }

    fn scan_private_rw_qcolor_near_pass(
        &self,
        target: (u8, u8, u8),
        tolerance: u8,
        max_results: usize,
        max_region: usize,
        out: &mut Vec<usize>,
    ) {
        const CHUNK: usize = 4 * 1024 * 1024;
        let mut scratch = vec![0u8; CHUNK];
        let (tr, tg, tb) = target;
        let tol = tolerance as i16;
        let mut addr: usize = 0;
        let max_addr: usize = 0x7FFF_FFFF_0000;
        while addr < max_addr && out.len() < max_results {
            let mut mbi = MEMORY_BASIC_INFORMATION::default();
            let n = unsafe {
                VirtualQueryEx(
                    self.handle,
                    Some(addr as *const c_void),
                    &mut mbi,
                    std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if n == 0 {
                break;
            }
            let base = mbi.BaseAddress as usize;
            let size = mbi.RegionSize;
            if size == 0 {
                addr = addr.saturating_add(0x1000);
                continue;
            }
            let next = base.saturating_add(size);
            let is_private = mbi.Type == MEM_PRIVATE;
            let committed = mbi.State == MEM_COMMIT;
            let prot = mbi.Protect.0 & 0xff;
            let readable = matches!(prot, 0x04 | 0x08 | 0x40 | 0x80);
            if committed && is_private && readable && size <= max_region {
                let mut off = 0usize;
                while off < size && out.len() < max_results {
                    let len = (size - off).min(CHUNK);
                    if self.read_into(base + off, &mut scratch[..len]) {
                        let buf = &scratch[..len];
                        let mut i = 0usize;
                        while i + 8 <= buf.len() && out.len() < max_results {
                            // Alpha must be opaque (`0xFFFF`), like a foreground QColor.
                            if buf[i] == 0xff && buf[i + 1] == 0xff {
                                let r16 = u16::from_le_bytes([buf[i + 2], buf[i + 3]]);
                                let g16 = u16::from_le_bytes([buf[i + 4], buf[i + 5]]);
                                let b16 = u16::from_le_bytes([buf[i + 6], buf[i + 7]]);
                                let r = (r16 >> 8) as i16;
                                let g = (g16 >> 8) as i16;
                                let b = (b16 >> 8) as i16;
                                if (r - tr as i16).abs() <= tol
                                    && (g - tg as i16).abs() <= tol
                                    && (b - tb as i16).abs() <= tol
                                {
                                    // 浅色/白色在堆或缓冲区里会出现大段 0xFF 填充；只排除
                                    // “前后各有 4 个 0xFF”的长填充段，避免把填充当 QColor 写坏。
                                    let ff_left = i >= 4 && buf[i - 4..i].iter().all(|&b| b == 0xff);
                                    let ff_right = i + 12 <= buf.len() && buf[i + 8..i + 12].iter().all(|&b| b == 0xff);
                                    if ff_left && ff_right {
                                        i += 8;
                                        continue;
                                    }
                                    out.push(base + off + i);
                                    i += 8;
                                    continue;
                                }
                            }
                            i += 1;
                        }
                    }
                    off += len;
                }
            }
            if next <= addr {
                break;
            }
            addr = next;
        }
    }

    fn scan_private_rw_qcolor_pass(
        &self,
        pattern: &[u8; 8],
        max_results: usize,
        max_region: usize,
        out: &mut Vec<usize>,
    ) {
        const CHUNK: usize = 4 * 1024 * 1024;
        let mut scratch = vec![0u8; CHUNK];
        let mut addr: usize = 0;
        let max_addr: usize = 0x7FFF_FFFF_0000;
        while addr < max_addr && out.len() < max_results {
            let mut mbi = MEMORY_BASIC_INFORMATION::default();
            let n = unsafe {
                VirtualQueryEx(
                    self.handle,
                    Some(addr as *const c_void),
                    &mut mbi,
                    std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if n == 0 {
                break;
            }
            let base = mbi.BaseAddress as usize;
            let size = mbi.RegionSize;
            if size == 0 {
                addr = addr.saturating_add(0x1000);
                continue;
            }
            let next = base.saturating_add(size);
            let is_private = mbi.Type == MEM_PRIVATE;
            let committed = mbi.State == MEM_COMMIT;
            // PAGE_READWRITE (0x04), PAGE_WRITECOPY (0x08), PAGE_EXECUTE_READWRITE (0x40),
            // PAGE_EXECUTE_WRITECOPY (0x80); reject guard/no-access pages.
            let prot = mbi.Protect.0 & 0xff;
            let readable = matches!(prot, 0x04 | 0x08 | 0x40 | 0x80);
            if committed && is_private && readable && size <= max_region {
                let mut off = 0usize;
                while off < size && out.len() < max_results {
                    let len = (size - off).min(CHUNK);
                    if self.read_into(base + off, &mut scratch[..len]) {
                        let buf = &scratch[..len];
                        let mut i = 0usize;
                        let limit = buf.len().saturating_sub(8);
                        while i <= limit && out.len() < max_results {
                            if buf[i] == pattern[0]
                                && buf[i + 1] == pattern[1]
                                && &buf[i..i + 8] == pattern
                            {
                                out.push(base + off + i);
                                i += 8;
                            } else {
                                i += 1;
                            }
                        }
                    }
                    off += len;
                }
            }
            if next <= addr {
                break;
            }
            addr = next;
        }
    }

    pub fn write(&self, addr: usize, data: &[u8]) -> bool {
        if !self.writable {
            return false;
        }
        let mut got = 0usize;
        unsafe {
            WriteProcessMemory(self.handle, addr as *const c_void, data.as_ptr() as *const c_void, data.len(), Some(&mut got)).is_ok()
                && got == data.len()
        }
    }

    pub fn write_u32(&self, addr: usize, value: u32) -> bool {
        self.write_checked(addr, &value.to_le_bytes())
    }

    /// 写入前先确认整段目标地址仍位于 committed/private/普通可写页内，再 WriteProcessMemory。
    /// 比裸写多一次很轻的 VirtualQueryEx，防止软件重排/释放结构后写进已回收页面导致崩溃。
    pub fn write_checked(&self, addr: usize, data: &[u8]) -> bool {
        if data.is_empty() {
            return false;
        }
        let Some(end) = addr.checked_add(data.len()) else { return false };
        let Some(region_end) = self.private_writable_end(addr) else { return false };
        if end > region_end {
            return false;
        }
        self.write(addr, data)
    }

    /// 写入前确认目标页仍是 committed/private/可写，返回该可写区域末尾；失败返回 None。
    pub fn private_writable_end(&self, addr: usize) -> Option<usize> {
        if !self.writable || addr == 0 {
            return None;
        }
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        let n = unsafe {
            VirtualQueryEx(
                self.handle,
                Some(addr as *const c_void),
                &mut mbi,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        // 颜色槽既可能是私有堆分配（MEM_PRIVATE），也可能是模块 .data 段的可写全局变量
        // （MEM_IMAGE，写入时由系统做写时复制）。此前只允许 MEM_PRIVATE，会让 SAI2 等
        // 把颜色槽放在模块全局区的软件连接成功却每次写入都被拒绝。这里允许可写的映像页，
        // 仍拒绝真正的无保护/只读/共享映射页，避免误写代码段或外部映射文件。
        if n == 0 || mbi.State != MEM_COMMIT || (mbi.Type != MEM_PRIVATE && mbi.Type != MEM_IMAGE) {
            return None;
        }
        let base = mbi.BaseAddress as usize;
        let end = base.saturating_add(mbi.RegionSize);
        if addr < base || addr >= end {
            return None;
        }
        // 仅允许普通读写/写时复制页；拒绝 guard(0x100)、no-access(0x01) 等保护位。
        let raw = mbi.Protect.0;
        if raw & 0xFF00 != 0 || !matches!(raw & 0xff, 0x04 | 0x08 | 0x40 | 0x80) {
            return None;
        }
        Some(end)
    }
}

impl Drop for ProcessMem {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Product version string (a.b.c.d) from the PE VS_FIXEDFILEINFO resource; empty on failure.
pub fn file_version(path: &str) -> String {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    };
    let w = wide(path);
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), Some(&mut handle));
        if size == 0 {
            return String::new();
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(PCWSTR(w.as_ptr()), 0, size, buf.as_mut_ptr() as *mut c_void).is_err() {
            return String::new();
        }
        let sub = wide("\\");
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(sub.as_ptr()), &mut ptr, &mut len).as_bool()
            && !ptr.is_null()
            && (len as usize) >= std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            let info = &*(ptr as *const VS_FIXEDFILEINFO);
            let ms = info.dwFileVersionMS;
            let ls = info.dwFileVersionLS;
            return format!("{}.{}.{}.{}", (ms >> 16) & 0xFFFF, ms & 0xFFFF, (ls >> 16) & 0xFFFF, ls & 0xFFFF);
        }
        String::new()
    }
}

/// Seconds since the last system-wide keyboard/mouse/stylus input (fail-open: 0 on error).
pub fn system_idle_seconds() -> f64 {
    #[repr(C)]
    struct LastInputInfo {
        cb_size: u32,
        dw_time: u32,
    }
    extern "system" {
        fn GetLastInputInfo(plii: *mut LastInputInfo) -> i32;
        fn GetTickCount() -> u32;
    }
    unsafe {
        let mut lii = LastInputInfo { cb_size: std::mem::size_of::<LastInputInfo>() as u32, dw_time: 0 };
        if GetLastInputInfo(&mut lii) == 0 {
            return 0.0;
        }
        let now = GetTickCount();
        now.wrapping_sub(lii.dw_time) as f64 / 1000.0
    }
}
/// Invalidate the small visible child windows (colour swatches / previews) of every
/// top-level window owned by `pid`, so the target application repaints them from its
/// own state. Returns how many windows were invalidated. Purely asynchronous
/// (`InvalidateRect` posts WM_PAINT); never blocks on the target's UI thread.
pub fn invalidate_small_windows(pid: u32) -> usize {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetClientRect, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::Win32::Graphics::Gdi::InvalidateRect;
    struct Ctx { pid: u32, count: usize }
    unsafe extern "system" fn top(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid == ctx.pid {
            EnumChildWindows(hwnd, Some(child), lp);
        }
        true.into()
    }
    unsafe extern "system" fn child(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        if IsWindowVisible(hwnd).as_bool() {
            let mut rc = RECT::default();
            if GetClientRect(hwnd, &mut rc).is_ok() {
                let w = rc.right - rc.left;
                let h = rc.bottom - rc.top;
                if w >= 8 && h >= 8 && w <= 240 && h <= 80 {
                    let _ = InvalidateRect(hwnd, None, true);
                    ctx.count += 1;
                }
            }
        }
        true.into()
    }
    let mut ctx = Ctx { pid, count: 0 };
    unsafe {
        let _ = EnumWindows(Some(top), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.count
}

/// Invalidate larger visible child windows (e.g. colour-wheel / palette panels) of `pid`.
/// Used as a best-effort repaint request after memory writes; the target app still
/// decides what to repaint from its own state. Asynchronous, never blocks the UI thread.
pub fn invalidate_panel_windows(pid: u32) -> usize {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetClientRect, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::Win32::Graphics::Gdi::InvalidateRect;
    struct Ctx { pid: u32, count: usize }
    unsafe extern "system" fn top(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid == ctx.pid {
            EnumChildWindows(hwnd, Some(child), lp);
        }
        true.into()
    }
    unsafe extern "system" fn child(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        if IsWindowVisible(hwnd).as_bool() {
            let mut rc = RECT::default();
            if GetClientRect(hwnd, &mut rc).is_ok() {
                let w = rc.right - rc.left;
                let h = rc.bottom - rc.top;
                if w >= 40 && h >= 40 && w <= 480 && h <= 480 {
                    let _ = InvalidateRect(hwnd, None, false);
                    ctx.count += 1;
                }
            }
        }
        true.into()
    }
    let mut ctx = Ctx { pid, count: 0 };
    unsafe {
        let _ = EnumWindows(Some(top), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.count
}

