//! DWM window-composite fallback for environments where GDI BitBlt of the desktop
//! returns an all-black frame (certain virtual/headless display adapters).
//!
//! It starts from the shell background, then paints every visible top-level window in
//! bottom-to-top Z order with `PrintWindow(PW_RENDERFULLCONTENT)`. ArtKit's own windows
//! and layered/click-through helper windows are skipped.

use super::{CaptureError, Snapshot};
use windows::core::PWSTR;
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HGDIOBJ,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetShellWindow, GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, GWL_EXSTYLE, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, WS_EX_LAYERED, WS_EX_TRANSPARENT,
};

#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, hdc: HDC, flags: u32) -> BOOL;
}

const PW_RENDERFULLCONTENT: u32 = 2;

/// True for the capture-host process itself and for the ArtKit desktop host (`ArtKit.exe`),
/// whose windows (fullscreen picker overlay, palette panel, main window) must never be
/// treated as the screen content underneath the cursor. The plugin runs in its own
/// process, so `GetCurrentProcessId()` alone only covers the plugin, not the host.
unsafe fn is_artkit_window_process(pid: u32) -> bool {
    if pid == 0 || pid == GetCurrentProcessId() {
        return true;
    }
    let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return false;
    };
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
    let _ = CloseHandle(handle);
    if !ok || len == 0 {
        return false;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    let name = path.rsplit(['\\', '/']).next().unwrap_or(&path);
    name.eq_ignore_ascii_case("artkit.exe")
}

fn bgra_all_black(pixels: &[u8]) -> bool {
    !pixels.chunks_exact(4).any(|px| px[0] != 0 || px[1] != 0 || px[2] != 0)
}

/// Captures a top-down BGRA bitmap of one HWND via PrintWindow.
unsafe fn print_hwnd_bgra(hwnd: HWND, width: i32, height: i32) -> Option<Vec<u8>> {
    if width <= 0 || height <= 0 || width > 12000 || height > 12000 {
        return None;
    }
    let screen_dc = GetDC(HWND::default());
    if screen_dc.is_invalid() {
        return None;
    }
    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_invalid() {
        ReleaseDC(HWND::default(), screen_dc);
        return None;
    }
    // Fill the bitmap black first so transparent regions never leak uninitialised memory.
    let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
    if bitmap.is_invalid() {
        let _ = DeleteDC(mem_dc);
        ReleaseDC(HWND::default(), screen_dc);
        return None;
    }
    let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
    let ok = PrintWindow(hwnd, mem_dc, PW_RENDERFULLCONTENT).as_bool();
    let mut out = None;
    if ok {
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
        let lines = GetDIBits(
            mem_dc,
            bitmap,
            0,
            height as u32,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        if lines != 0 {
            out = Some(buf);
        }
    }
    SelectObject(mem_dc, old);
    let _ = DeleteObject(HGDIOBJ(bitmap.0));
    let _ = DeleteDC(mem_dc);
    ReleaseDC(HWND::default(), screen_dc);
    out
}

unsafe fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut core::ffi::c_void,
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
}

/// Blits `src` (BGRA, top-down, `sw×sh`) onto `dst` at window top-left in screen coords.
fn blit_window(dst: &mut [u8], vw: i32, vh: i32, vx: i32, vy: i32, wx: i32, wy: i32, sw: i32, sh: i32, src: &[u8]) {
    let x0 = (wx - vx).max(0);
    let y0 = (wy - vy).max(0);
    let x1 = (wx - vx + sw).min(vw);
    let y1 = (wy - vy + sh).min(vh);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let row_bytes = (x1 - x0) as usize * 4;
    for y in y0..y1 {
        let src_row = ((y - (wy - vy)) as usize) * (sw as usize) * 4 + ((x0 - (wx - vx)) as usize) * 4;
        let dst_row = (y as usize) * (vw as usize) * 4 + (x0 as usize) * 4;
        dst[dst_row..dst_row + row_bytes].copy_from_slice(&src[src_row..src_row + row_bytes]);
    }
}

/// Captures one window at physical screen coordinate `(x, y)` — reserved for fallback
/// diagnostics; the picker uses the composite snapshot when GDI capture is unavailable.
pub(super) fn capture_composite_virtual_screen() -> Result<Snapshot, CaptureError> {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            return Err(CaptureError::NoMonitors);
        }
        let width = vw as u32;
        let height = vh as u32;
        let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];

        // 1) Wallpaper / desktop background from the shell window.
        let shell = GetShellWindow();
        if !shell.0.is_null() {
            let mut r = RECT::default();
            if GetWindowRect(shell, &mut r).is_ok() {
                let sw = r.right - r.left;
                let sh = r.bottom - r.top;
                if let Some(bg) = print_hwnd_bgra(shell, sw, sh) {
                    blit_window(&mut pixels, vw, vh, vx, vy, r.left, r.top, sw, sh, &bg);
                }
            }
        }

        // 2) Top-level windows in enumeration order (top → bottom). Collect, then paint
        //    bottom → top so upper windows overlap lower ones.
        struct EnumCtx {
            list: Vec<HWND>,
        }
        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut EnumCtx);
            ctx.list.push(hwnd);
            BOOL(1)
        }
        let mut ctx = EnumCtx { list: Vec::new() };
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut EnumCtx as isize));
        for &hwnd in ctx.list.iter().rev() {
            if hwnd == shell || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || is_cloaked(hwnd) {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if is_artkit_window_process(pid) {
                continue;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) != 0 {
                continue;
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() {
                continue;
            }
            let sw = r.right - r.left;
            let sh = r.bottom - r.top;
            if sw <= 0 || sh <= 0 || sw > 12000 || sh > 12000 {
                continue;
            }
            if r.right <= vx || r.bottom <= vy || r.left >= vx + vw || r.top >= vy + vh {
                continue;
            }
            if let Some(src) = print_hwnd_bgra(hwnd, sw, sh) {
                // Failed PrintWindow calls usually yield an all-zero bitmap; do not let
                // them punch a black hole through the desktop or a window below.
                if !src.chunks_exact(4).any(|px| px[0] != 0 || px[1] != 0 || px[2] != 0) {
                    continue;
                }
                blit_window(&mut pixels, vw, vh, vx, vy, r.left, r.top, sw, sh, &src);
            }
        }

        // BGRA → RGBA.
        for px in pixels.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        Ok(Snapshot { origin_x: vx, origin_y: vy, width, height, pixels })
    }
}

struct WinCache {
    hwnd: isize,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    at: std::time::Instant,
    pixels: Vec<u8>,
}

fn cached_print_window(hwnd: HWND, left: i32, top: i32, width: i32, height: i32) -> Option<(i32, i32, i32, i32, Vec<u8>)> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<WinCache>>> = std::sync::OnceLock::new();
    let lock = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = lock.lock() {
        if let Some(c) = guard.as_ref() {
            if c.hwnd == hwnd.0 as isize
                && c.left == left
                && c.top == top
                && c.width == width
                && c.height == height
                && c.at.elapsed().as_millis() < 70
            {
                return Some((c.left, c.top, c.width, c.height, c.pixels.clone()));
            }
        }
    }
    let pixels = unsafe { print_hwnd_bgra(hwnd, width, height) }?;
    // Do not cache an all-black result: it usually means PrintWindow failed transiently
    // (window mid-redraw / protected helper window), and caching it would poison the
    // next 70 ms of sampling. Caller skips it and tries the next covering window.
    if bgra_all_black(&pixels) {
        return None;
    }
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(WinCache { hwnd: hwnd.0 as isize, left, top, width, height, at: std::time::Instant::now(), pixels: pixels.clone() });
    }
    Some((left, top, width, height, pixels))
}

struct WinAt {
    hwnd: HWND,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

/// Finds visible non-layered external windows covering `(x, y)`, topmost first.
unsafe fn windows_at(x: i32, y: i32) -> Vec<WinAt> {
    struct EnumCtx {
        list: Vec<HWND>,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx);
        ctx.list.push(hwnd);
        BOOL(1)
    }
    let mut ctx = EnumCtx { list: Vec::new() };
    let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut EnumCtx as isize));
    let mut out = Vec::new();
    for &hwnd in ctx.list.iter() {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || is_cloaked(hwnd) {
            continue;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if is_artkit_window_process(pid) {
            continue;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) != 0 {
            continue;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            continue;
        }
        if x >= r.left && x < r.right && y >= r.top && y < r.bottom {
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            if w > 0 && h > 0 && w <= 12000 && h <= 12000 {
                out.push(WinAt { hwnd, left: r.left, top: r.top, width: w, height: h });
            }
        }
    }
    out
}

/// Live region capture through DWM `PrintWindow` of the window under the cursor.
/// Used only when the GDI desktop surface is unavailable; ArtKit's own windows (including
/// the host process overlay/palette) are skipped, equivalent to `WDA_EXCLUDEFROMCAPTURE`.
pub(super) fn capture_region_via_windows(x: i32, y: i32, width: u32, height: u32) -> Result<Snapshot, CaptureError> {
    let cx = x + width as i32 / 2;
    let cy = y + height as i32 / 2;
    let mut black_fallback: Option<(i32, i32, i32, i32, Vec<u8>)> = None;
    let target = unsafe {
        let mut chosen = None;
        for cand in windows_at(cx, cy) {
            match cached_print_window(cand.hwnd, cand.left, cand.top, cand.width, cand.height) {
                Some(v) => {
                    chosen = Some(v);
                    break;
                }
                None => {
                    if black_fallback.is_none() {
                        if let Some(px) = print_hwnd_bgra(cand.hwnd, cand.width, cand.height) {
                            if bgra_all_black(&px) {
                                black_fallback = Some((cand.left, cand.top, cand.width, cand.height, px));
                            }
                        }
                    }
                }
            }
        }
        match chosen {
            Some(v) => Some(v),
            None => black_fallback,
        }
    };
    let (win_left, win_top, win_w, win_h, pixels) = match target {
        Some(v) => v,
        None => unsafe {
            let shell = GetShellWindow();
            let mut r = RECT::default();
            if shell.0.is_null() || GetWindowRect(shell, &mut r).is_err() {
                return Err(CaptureError::NoMonitors);
            }
            cached_print_window(shell, r.left, r.top, r.right - r.left, r.bottom - r.top)
                .ok_or(CaptureError::ReadPixels)?
        },
    };
    let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
    for row in 0..height as i32 {
        let sy = y + row;
        let ly = sy - win_top;
        if ly < 0 || ly >= win_h {
            continue;
        }
        for col in 0..width as i32 {
            let sx = x + col;
            let lx = sx - win_left;
            if lx < 0 || lx >= win_w {
                continue;
            }
            let si = ((ly as usize) * (win_w as usize) + lx as usize) * 4;
            let di = ((row as usize) * (width as usize) + col as usize) * 4;
            out[di] = pixels[si + 2];
            out[di + 1] = pixels[si + 1];
            out[di + 2] = pixels[si];
            out[di + 3] = 255;
        }
    }
    Ok(Snapshot { origin_x: x, origin_y: y, width, height, pixels: out })
}