//! Process-wide DPI awareness.
//!
//! ArtKit computes every coordinate — monitor bounds, cursor position, overlay
//! window placement and sampled pixels — in **physical pixels**. That is only
//! reliable when the process is Per-Monitor-V2 DPI aware; otherwise Windows
//! virtualizes coordinates (100 % → 125 % → 150 % → 200 % scaling would make
//! `GetSystemMetrics` return logical values and `BitBlt` would capture a
//! stretched bitmap). Every ArtKit executable (main app, plugin backends,
//! installer) calls [`ensure_per_monitor_v2`] before creating any window.

use std::sync::Once;

static ONCE: Once = Once::new();

/// Requests Per-Monitor-V2 DPI awareness for the current process.
///
/// Safe to call multiple times; failures (for example when the manifest
/// already set the awareness) are ignored on purpose.
pub fn ensure_per_monitor_v2() {
    ONCE.call_once(|| {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::HiDpi::{
                SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            };
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    });
}