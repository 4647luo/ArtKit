//! ArtKit screen capture.
//!
//! Strategy (v1): a DPI-aware **GDI virtual-desktop snapshot** taken *before*
//! the picker overlay is shown. This works on Windows 10/11, every monitor
//! topology, mixed DPI scales, RDP sessions and inside VMs, and guarantees the
//! sampled pixels always come from the user's real desktop — never from
//! ArtKit's own overlay, magnifier or result panel (they are hidden while the
//! snapshot is taken).
//!
//! Coordinate model: everything here is in **physical screen pixels** in the
//! Windows virtual-screen coordinate space (primary monitor origin = 0,0,
//! monitors placed left/above the primary have negative coordinates). The
//! backend relies on the process being Per-Monitor-V2 DPI aware, which
//! [`dpi::ensure_per_monitor_v2`] requests explicitly.
//!
//! On systems where the GDI desktop surface is unavailable (some virtual / headless
//! display adapters return an all-black BitBlt while DWM still renders windows), the
//! snapshot falls back to a PrintWindow z-order composite of the visible windows.
//! For live picking, [`capture_region`] grabs a small rectangle from the current
//! desktop; the picker overlay is excluded from capture via `WDA_EXCLUDEFROMCAPTURE`.

pub mod dpi;
mod composite;

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use thiserror::Error;

static LIVE_GDI_USABLE: AtomicBool = AtomicBool::new(true);

/// Whether the local desktop can be sampled live through GDI right now. Set by
/// [`capture_virtual_screen`] when the initial snapshot is taken.
pub fn live_capture_supported() -> bool {
    LIVE_GDI_USABLE.load(Ordering::Relaxed)
}

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("无法获取屏幕设备上下文")]
    ScreenDc,
    #[error("无法创建离屏位图（可能需要更多显存/内存）")]
    Bitmap,
    #[error("屏幕像素拷贝失败：{0}")]
    BitBlt(String),
    #[error("屏幕像素读取失败")]
    ReadPixels,
    #[error("未检测到可用的显示器")]
    NoMonitors,
}

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum BackendError {
    #[error("前端无法访问")]
    Unavailable,
    #[error("后端未启用")]
    NotEnabled,
}

/// Implemented by every capture backend. The GDI snapshot backend is always
/// available; GPU-backed backends may be added later.
pub trait CaptureBackend {
    fn name(&self) -> &'static str;
    fn snapshot(&self) -> Result<Snapshot, CaptureError>;
}

/// GDI BitBlt backend (default, universal compatibility).
pub struct GdiBackend;

impl CaptureBackend for GdiBackend {
    fn name(&self) -> &'static str {
        "gdi-bitblt"
    }
    fn snapshot(&self) -> Result<Snapshot, CaptureError> {
        win::capture_virtual_screen()
    }
}

/// Description of one physical display in virtual-screen coordinates.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    /// Device name, e.g. `\\.\DISPLAY1`.
    pub device: String,
    /// Friendly name when available (e.g. `DISPLAY1`).
    pub name: String,
    /// Physical bounds in virtual-screen coordinates.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// Work area (excluding taskbar) in physical pixels.
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: u32,
    pub work_height: u32,
    /// Effective DPI (96 = 100 %, 120 = 125 %, 144 = 150 %, 192 = 200 %).
    pub dpi: u32,
    /// `dpi / 96`.
    pub scale_factor: f64,
    pub is_primary: bool,
}

impl MonitorInfo {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width as i32 && y < self.y + self.height as i32
    }
}

/// A full virtual-desktop snapshot, top-down RGBA8.
#[derive(Clone)]
pub struct Snapshot {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A small square block of pixels (packed `0x00RRGGBB`) used by the magnifier.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PixelPatch {
    pub width: u32,
    pub height: u32,
    /// Row-major packed `0x00RRGGBB` values; transparent/out-of-bounds = 0.
    pub pixels: Vec<u32>,
}

impl Snapshot {
    pub fn bounds(&self) -> (i32, i32, u32, u32) {
        (self.origin_x, self.origin_y, self.width, self.height)
    }

    /// RGBA of one physical pixel in virtual-screen coordinates.
    pub fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        let lx = x - self.origin_x;
        let ly = y - self.origin_y;
        if lx < 0 || ly < 0 || lx >= self.width as i32 || ly >= self.height as i32 {
            return None;
        }
        let idx = ((ly as usize) * (self.width as usize) + lx as usize) * 4;
        Some([self.pixels[idx], self.pixels[idx + 1], self.pixels[idx + 2], self.pixels[idx + 3]])
    }

    /// True when at least one pixel is not pure black.
    pub fn has_nonblack(&self) -> bool {
        self.pixels.chunks_exact(4).any(|px| px[0] != 0 || px[1] != 0 || px[2] != 0)
    }

    /// Extracts a `(2*radius+1)` square patch centered on physical pixel (cx, cy).
    pub fn patch(&self, cx: i32, cy: i32, radius: i32) -> PixelPatch {
        let radius = radius.clamp(0, 24);
        let side = (radius * 2 + 1) as u32;
        let mut out = vec![0u32; (side * side) as usize];
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if let Some([r, g, b, _]) = self.pixel(cx + dx, cy + dy) {
                    let idx = ((dy + radius) as usize) * (side as usize) + (dx + radius) as usize;
                    out[idx] = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
                }
            }
        }
        PixelPatch { width: side, height: side, pixels: out }
    }
}

/// Enumerates all active displays. The returned list is sorted left-to-right,
/// top-to-bottom, with the primary monitor first.
pub fn list_monitors() -> Result<Vec<MonitorInfo>, CaptureError> {
    dpi::ensure_per_monitor_v2();
    let mut monitors = win::enum_monitors();
    if monitors.is_empty() {
        return Err(CaptureError::NoMonitors);
    }
    monitors.sort_by(|a, b| b.is_primary.cmp(&a.is_primary).then(a.x.cmp(&b.x)).then(a.y.cmp(&b.y)));
    Ok(monitors)
}

/// Captures the whole virtual desktop (all monitors) using the default backend.
/// Falls back to a DWM window `PrintWindow` composite when the GDI desktop surface is
/// all black (some virtual/headless display adapters).
pub fn capture_virtual_screen() -> Result<Snapshot, CaptureError> {
    dpi::ensure_per_monitor_v2();
    let start = std::time::Instant::now();
    let gdi = GdiBackend.snapshot()?;
    if gdi.has_nonblack() {
        LIVE_GDI_USABLE.store(true, Ordering::Relaxed);
        log::info!(
            "screen-capture: 已捕获虚拟桌面 {}×{} @({}, {})，用时 {} ms",
            gdi.width, gdi.height, gdi.origin_x, gdi.origin_y, start.elapsed().as_millis()
        );
        return Ok(gdi);
    }
    #[cfg(windows)]
    if let Ok(composite) = composite::capture_composite_virtual_screen() {
        if composite.has_nonblack() {
            LIVE_GDI_USABLE.store(false, Ordering::Relaxed);
            log::warn!(
                "screen-capture: GDI 桌面像素全黑，已改用窗口合成快照 {}×{} @({}, {})，用时 {} ms",
                composite.width, composite.height, composite.origin_x, composite.origin_y, start.elapsed().as_millis()
            );
            return Ok(composite);
        }
    }
    LIVE_GDI_USABLE.store(true, Ordering::Relaxed);
    log::info!(
        "screen-capture: 已捕获虚拟桌面 {}×{} @({}, {})，用时 {} ms",
        gdi.width, gdi.height, gdi.origin_x, gdi.origin_y, start.elapsed().as_millis()
    );
    Ok(gdi)
}

/// Captures a small rectangle of the current desktop (physical virtual-screen coords).
/// Caller must ensure ArtKit's own overlay is excluded from capture (`WDA_EXCLUDEFROMCAPTURE`).
pub fn capture_region(x: i32, y: i32, width: u32, height: u32) -> Result<Snapshot, CaptureError> {
    dpi::ensure_per_monitor_v2();
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(CaptureError::Bitmap);
    }
    #[cfg(windows)]
    if !live_capture_supported() {
        return composite::capture_region_via_windows(x, y, width, height);
    }
    win::capture_region(x, y, width, height)
}

/// Marks a top-level window as invisible to screen capture (Windows 10 2004+).
/// Returns `true` when the system accepted the affinity.
pub fn exclude_window_from_capture(hwnd: isize) -> bool {
    #[cfg(windows)]
    {
        win::exclude_window_from_capture(hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC,
        GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
        DIB_RGB_COLORS, HDC, HGDIOBJ, HMONITOR, MONITORINFOEXW, SRCCOPY,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    struct EnumCtx {
        list: Vec<MonitorInfo>,
    }

    unsafe extern "system" fn enum_proc(hmonitor: HMONITOR, _hdc: HDC, _rect: *mut RECT, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, &mut mi.monitorInfo as *mut _).as_bool() {
            let device = String::from_utf16_lossy(
                &mi.szDevice.iter().take_while(|c| **c != 0).copied().collect::<Vec<u16>>(),
            );
            let name = device.rsplit('\\').next().unwrap_or(&device).to_string();
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            let _ = GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let dpi = if dpi_x == 0 { 96 } else { dpi_x };
            let r = mi.monitorInfo.rcMonitor;
            let w = mi.monitorInfo.rcWork;
            ctx.list.push(MonitorInfo {
                device,
                name,
                x: r.left,
                y: r.top,
                width: (r.right - r.left).max(0) as u32,
                height: (r.bottom - r.top).max(0) as u32,
                work_x: w.left,
                work_y: w.top,
                work_width: (w.right - w.left).max(0) as u32,
                work_height: (w.bottom - w.top).max(0) as u32,
                dpi,
                scale_factor: dpi as f64 / 96.0,
                is_primary: mi.monitorInfo.dwFlags & 1 != 0,
            });
        }
        BOOL(1) // continue enumeration
    }

    pub fn enum_monitors() -> Vec<MonitorInfo> {
        let mut ctx = EnumCtx { list: Vec::new() };
        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(enum_proc),
                LPARAM(&mut ctx as *mut EnumCtx as isize),
            );
        }
        ctx.list
    }

    pub fn capture_virtual_screen() -> Result<Snapshot, CaptureError> {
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

            let screen_dc = GetDC(HWND::default());
            if screen_dc.is_invalid() {
                return Err(CaptureError::ScreenDc);
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_invalid() {
                ReleaseDC(HWND::default(), screen_dc);
                return Err(CaptureError::ScreenDc);
            }
            let bitmap = CreateCompatibleBitmap(screen_dc, vw, vh);
            if bitmap.is_invalid() {
                ReleaseDC(HWND::default(), screen_dc);
                let _ = DeleteDC(mem_dc);
                return Err(CaptureError::Bitmap);
            }
            let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));

            // CAPTUREBLT makes layered windows (many drawing apps, tooltips,
            // GPU-composited overlays) part of the snapshot as well.
            let blt = BitBlt(mem_dc, 0, 0, vw, vh, screen_dc, vx, vy, SRCCOPY | CAPTUREBLT);

            let mut result: Result<Snapshot, CaptureError> = Err(CaptureError::ReadPixels);
            if blt.is_ok() {
                let mut bmi = BITMAPINFO::default();
                bmi.bmiHeader = BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: vw,
                    biHeight: -vh, // top-down DIB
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
                    height,
                    Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                if lines != 0 {
                    // GDI gives BGRA; convert in place to RGBA, force opaque alpha.
                    for px in buf.chunks_exact_mut(4) {
                        px.swap(0, 2);
                        px[3] = 255;
                    }
                    result = Ok(Snapshot { origin_x: vx, origin_y: vy, width, height, pixels: buf });
                }
            } else {
                result = Err(CaptureError::BitBlt(format!("{:?}", blt)));
            }

            SelectObject(mem_dc, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND::default(), screen_dc);
            result
        }
    }

    /// Copies one physical-pixel rectangle straight from the desktop DC.
    pub fn capture_region(x: i32, y: i32, width: u32, height: u32) -> Result<Snapshot, CaptureError> {
        unsafe {
            let w = width as i32;
            let h = height as i32;
            let screen_dc = GetDC(HWND::default());
            if screen_dc.is_invalid() {
                return Err(CaptureError::ScreenDc);
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_invalid() {
                ReleaseDC(HWND::default(), screen_dc);
                return Err(CaptureError::ScreenDc);
            }
            let bitmap = CreateCompatibleBitmap(screen_dc, w, h);
            if bitmap.is_invalid() {
                let _ = DeleteDC(mem_dc);
                ReleaseDC(HWND::default(), screen_dc);
                return Err(CaptureError::Bitmap);
            }
            let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
            let blt = BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY | CAPTUREBLT);
            let mut result: Result<Snapshot, CaptureError> = Err(CaptureError::ReadPixels);
            if blt.is_ok() {
                let mut bmi = BITMAPINFO::default();
                bmi.bmiHeader = BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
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
                    height,
                    Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                if lines != 0 {
                    for px in buf.chunks_exact_mut(4) {
                        px.swap(0, 2);
                        px[3] = 255;
                    }
                    result = Ok(Snapshot { origin_x: x, origin_y: y, width, height, pixels: buf });
                }
            } else {
                result = Err(CaptureError::BitBlt(format!("{:?}", blt)));
            }
            SelectObject(mem_dc, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND::default(), screen_dc);
            result
        }
    }

    pub fn exclude_window_from_capture(hwnd_raw: isize) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};
        if hwnd_raw == 0 {
            return false;
        }
        unsafe { SetWindowDisplayAffinity(HWND(hwnd_raw as *mut core::ffi::c_void), WDA_EXCLUDEFROMCAPTURE).is_ok() }
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;

    pub fn enum_monitors() -> Vec<MonitorInfo> {
        Vec::new()
    }

    pub fn capture_virtual_screen() -> Result<Snapshot, CaptureError> {
        Err(CaptureError::NoMonitors)
    }

    pub fn capture_region(_x: i32, _y: i32, _width: u32, _height: u32) -> Result<Snapshot, CaptureError> {
        Err(CaptureError::NoMonitors)
    }
}