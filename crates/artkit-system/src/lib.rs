//! Windows system helpers shared by the core app, plugins and installer.

use std::path::{Path, PathBuf};

// ---------- process snapshot ----------

/// Fast check whether any running process image name matches `names`
/// (case-insensitive, `.exe` optional). Uses a Toolhelp snapshot — a few
/// milliseconds at most, unlike spawning `tasklist`.
pub fn any_process_running(names: &[&str]) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };
        let wanted: Vec<String> = names
            .iter()
            .map(|n| {
                let l = n.to_ascii_lowercase();
                if l.ends_with(".exe") { l } else { format!("{l}.exe") }
            })
            .collect();
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut pe = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        if Process32FirstW(snap, &mut pe).is_ok() {
            loop {
                let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                if wanted.iter().any(|w| *w == name) {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
    #[cfg(not(windows))]
    {
        let _ = names;
        false
    }
}

// ---------- cursor & foreground window ----------

/// Current mouse cursor position in physical virtual-screen pixels.
pub fn cursor_position() -> Option<(i32, i32)> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            return Some((pt.x, pt.y));
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Opaque handle (HWND) of the current foreground window, 0 when none.
pub fn foreground_window() -> isize {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        GetForegroundWindow().0 as isize
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Process id that owns window `hwnd` (0 / None when unavailable).
pub fn window_pid(hwnd: isize) -> Option<u32> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
        if hwnd == 0 {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(HWND(hwnd as *mut core::ffi::c_void), Some(&mut pid));
        if pid == 0 {
            None
        } else {
            Some(pid)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        None
    }
}

/// Tries to bring `hwnd` back to the foreground (used after picking a color to
/// hand control back to Photoshop / CSP / 优动漫 PAINT / SAI2).
pub fn restore_foreground_window(hwnd: isize) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow, ShowWindowAsync, SW_RESTORE};
        if hwnd == 0 {
            return false;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }
        // If the previous window was minimized, restore it first.
        let _ = ShowWindowAsync(h, SW_RESTORE);
        SetForegroundWindow(h).as_bool() || force_foreground_window(hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Brings `hwnd` to the foreground even when Windows' foreground lock rejects a plain
/// `SetForegroundWindow` (cross-process handoff after global hotkeys / picker sessions).
/// Temporarily attaches to the current foreground thread's input queue, then detaches.
pub fn force_foreground_window(hwnd: isize) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::WindowsAndMessaging::{
            BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsWindow, SetForegroundWindow,
        };
        if hwnd == 0 {
            return false;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }
        let cur_tid = GetCurrentThreadId();
        let fg = GetForegroundWindow();
        let fg_tid = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = BringWindowToTop(h);
        let ok = SetForegroundWindow(h).as_bool();
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
        ok
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Marks a window as non-activating (tool window): showing it never steals
/// focus from the drawing application. `hwnd` is the raw window handle.
pub fn set_no_activate(hwnd: isize) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        };
        if hwnd == 0 {
            return;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let new_style = style | WS_EX_NOACTIVATE.0 as isize | WS_EX_TOOLWINDOW.0 as isize;
        if new_style != style {
            SetWindowLongPtrW(h, GWL_EXSTYLE, new_style);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

/// Enables or disables mouse click-through on a window (`WS_EX_LAYERED | WS_EX_TRANSPARENT`).
/// While enabled the window keeps rendering but ignores mouse input, so a floating
/// reference board never steals clicks from the drawing application underneath.
pub fn set_click_through(hwnd: isize, enabled: bool) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
        };
        if hwnd == 0 {
            return;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let new_style = if enabled {
            style | WS_EX_LAYERED.0 as isize | WS_EX_TRANSPARENT.0 as isize
        } else {
            style & !(WS_EX_TRANSPARENT.0 as isize)
        };
        if new_style != style {
            SetWindowLongPtrW(h, GWL_EXSTYLE, new_style);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, enabled);
    }
}

/// Shows a window without activating it.
pub fn show_no_activate(hwnd: isize) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
        if hwnd != 0 {
            let _ = ShowWindow(HWND(hwnd as *mut core::ffi::c_void), SW_SHOWNOACTIVATE);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

/// Hides a window directly through Win32. Windows created with `.visible(false)` and shown
/// via `show_no_activate` keep a stale "hidden" flag inside tao, so `WebviewWindow::hide()`
/// becomes a no-op; calling ShowWindow directly keeps show/hide symmetric.
pub fn hide_window(hwnd: isize) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        if hwnd != 0 {
            let _ = ShowWindow(HWND(hwnd as *mut core::ffi::c_void), SW_HIDE);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

/// Native Win32 visibility query matching `show_no_activate` / `hide_window`.
pub fn is_window_visible(hwnd: isize) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        if hwnd == 0 {
            return false;
        }
        return IsWindowVisible(HWND(hwnd as *mut core::ffi::c_void)).as_bool();
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

// ---------- filesystem ----------

/// Recursively copies a directory tree (`dst` is created; existing files overwritten).
pub fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Free bytes available on the volume that contains `path` (walks up to the
/// closest existing ancestor).
pub fn available_space(path: &Path) -> u64 {
    #[cfg(windows)]
    unsafe {
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let mut probe: PathBuf = path.to_path_buf();
        while !probe.exists() {
            match probe.parent() {
                Some(p) if !p.as_os_str().is_empty() => probe = p.to_path_buf(),
                _ => return 0,
            }
        }
        let wide: Vec<u16> = probe.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        let mut free = 0u64;
        if GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None).is_ok() {
            return free;
        }
        0
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        0
    }
}

// ---------- shell ----------

#[cfg(windows)]
fn hidden_command(program: &str, args: &[&str]) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Opens a folder in Windows Explorer (no console window).
pub fn open_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let target = path.to_string_lossy().to_string();
        let _ = hidden_command("explorer.exe", &[&target]).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}

/// Creates a Windows `.lnk` shortcut via the WScript.Shell COM object.
pub fn create_shortcut(
    lnk_path: &Path,
    target: &Path,
    args: &str,
    working_dir: &Path,
    icon: Option<&Path>,
    description: &str,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        if let Some(parent) = lnk_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let ps = r#"$ws = New-Object -ComObject WScript.Shell; $s = $ws.CreateShortcut($env:AK_LNK); $s.TargetPath = $env:AK_TARGET; $s.Arguments = $env:AK_ARGS; $s.WorkingDirectory = $env:AK_WD; $s.Description = $env:AK_DESC; if ($env:AK_ICON) { $s.IconLocation = $env:AK_ICON }; $s.Save()"#;
        let icon_loc = icon.map(|p| format!("{},0", p.to_string_lossy())).unwrap_or_default();
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", ps])
            .env("AK_LNK", lnk_path)
            .env("AK_TARGET", target)
            .env("AK_ARGS", args)
            .env("AK_WD", working_dir)
            .env("AK_DESC", description)
            .env("AK_ICON", icon_loc)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("无法启动 PowerShell 创建快捷方式：{e}"))?;
        if !output.status.success() {
            return Err(format!("创建快捷方式失败：{}", String::from_utf8_lossy(&output.stderr)));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (lnk_path, target, args, working_dir, icon, description);
        Err("仅支持 Windows".into())
    }
}

/// Deletes a file if it exists (ignores "not found").
pub fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

// ---------- registry (uninstall entry for the installer) ----------

/// Writes a `REG_SZ` value under `HKCU\<subkey>`. Only used by the installer.
pub fn reg_set_string(subkey: &str, name: &str, value: &str) -> Result<(), String> {
    #[cfg(windows)]
    unsafe {
        use windows::core::{PCWSTR, HSTRING};
        use windows::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE,
            REG_SZ,
        };
        let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut key = HKEY::default();
        let res = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        );
        if res.0 != 0 {
            return Err(format!("无法写入注册表项 HKCU\\{subkey}"));
        }
        let name_h = HSTRING::from(name);
        let data = value.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
        let set = RegSetValueExW(key, PCWSTR(name_h.as_ptr()), 0, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);
        if set.0 != 0 {
            return Err(format!("无法写入注册表值 {name}（错误码 {}）", set.0));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (subkey, name, value);
        Err("仅支持 Windows".into())
    }
}

/// Writes a `REG_DWORD` value under `HKCU\<subkey>`. Windows「已安装的应用」按 DWORD 解析这些字段。
pub fn reg_set_dword(subkey: &str, name: &str, value: u32) -> Result<(), String> {
    #[cfg(windows)]
    unsafe {
        use windows::core::{PCWSTR, HSTRING};
        use windows::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE,
        };
        let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut key = HKEY::default();
        let res = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        );
        if res.0 != 0 {
            return Err(format!("无法写入注册表项 HKCU\\{subkey}"));
        }
        let name_h = HSTRING::from(name);
        let bytes = value.to_le_bytes();
        let set = RegSetValueExW(key, PCWSTR(name_h.as_ptr()), 0, REG_DWORD, Some(&bytes));
        let _ = RegCloseKey(key);
        if set.0 != 0 {
            return Err(format!("无法写入注册表值 {name}（错误码 {}）", set.0));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (subkey, name, value);
        Err("仅支持 Windows".into())
    }
}

/// Deletes a registry key tree under `HKCU`. Only used by the uninstaller.
pub fn reg_delete_tree(subkey: &str) -> Result<(), String> {
    #[cfg(windows)]
    unsafe {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
        let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let res = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()));
        if res.0 != 0 {
            // 2 = ERROR_FILE_NOT_FOUND: nothing to delete.
            if res.0 != 2 {
                return Err(format!("无法删除注册表项 HKCU\\{subkey}（错误码 {}）", res.0));
            }
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = subkey;
        Err("仅支持 Windows".into())
    }
}

/// Deletes a single registry value under `HKCU` (ignores missing values).
pub fn reg_delete_value(subkey: &str, name: &str) -> Result<(), String> {
    #[cfg(windows)]
    unsafe {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::{RegDeleteValueW, RegOpenKeyExW, RegCloseKey, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE};
        let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_SET_VALUE, &mut key).0 != 0 {
            return Ok(());
        }
        let n: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = RegDeleteValueW(key, PCWSTR(n.as_ptr()));
        let _ = RegCloseKey(key);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (subkey, name);
        Ok(())
    }
}

/// Reads a `REG_SZ` value under `HKCU\<subkey>`. Used by the installer to detect an
/// existing installation (uninstall registry entry).
pub fn reg_get_string(subkey: &str, name: &str) -> Option<String> {
    #[cfg(windows)]
    unsafe {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ};
        let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut key).0 != 0 {
            return None;
        }
        let n: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut len: u32 = 0;
        let mut ty = windows::Win32::System::Registry::REG_VALUE_TYPE::default();
        let q = RegQueryValueExW(key, PCWSTR(n.as_ptr()), None, Some(&mut ty), None, Some(&mut len));
        if q.0 != 0 || len == 0 {
            let _ = RegCloseKey(key);
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let mut len2 = len;
        let q2 = RegQueryValueExW(key, PCWSTR(n.as_ptr()), None, Some(&mut ty), Some(buf.as_mut_ptr()), Some(&mut len2));
        let _ = RegCloseKey(key);
        if q2.0 != 0 {
            return None;
        }
        let u16s: Vec<u16> = buf[..len2 as usize]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        Some(String::from_utf16_lossy(&u16s))
    }
    #[cfg(not(windows))]
    {
        let _ = (subkey, name);
        None
    }
}
// ---------- system locale ----------

/// Windows user default locale name in BCP-47 form (for example `zh-CN`, `zh-TW`, `pt-BR`).
/// Falls back to an empty string when the locale cannot be queried.
#[cfg(windows)]
pub fn system_locale() -> String {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
    }
    unsafe {
        let mut buf = [0u16; 85];
        let len = GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32);
        if len > 1 {
            String::from_utf16_lossy(&buf[..(len - 1) as usize])
        } else {
            String::new()
        }
    }
}

#[cfg(not(windows))]
pub fn system_locale() -> String {
    std::env::var("LANG")
        .or_else(|_| std::env::var("LC_ALL"))
        .unwrap_or_default()
}
