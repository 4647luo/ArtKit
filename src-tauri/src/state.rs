use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex as StdMutex, RwLock as StdRwLock};
use std::time::Instant;

use artkit_color_engine::ColorInfo;
use artkit_core::AppPaths;
use artkit_plugin_manager::PluginManager;
use artkit_screen_capture::MonitorInfo;
use artkit_settings::{AppSettings, SettingsStore};
use artkit_storage::Database;
use serde::Serialize;
use tauri::menu::Submenu;
use tauri::Wry;

/// Picker session state machine (Idle / Active).
pub struct PickerController {
    pub inner: tokio::sync::Mutex<Option<ActiveSession>>,
    /// Lock-free active flag for the high-frequency probe path.
    active: AtomicBool,
    /// True when every overlay window is excluded from screen capture and the
    /// desktop can be sampled live for each probe/commit.
    live_capture: AtomicBool,
}

pub struct ActiveSession {
    /// Foreground window before the overlay appeared (drawing app).
    pub prev_fg: isize,
    pub cursor_monitor: usize,
    pub monitor_labels: Vec<String>,
    /// True when the main window was visible and had to be hidden before screen capture
    /// (so the picker never samples ArtKit's own UI); restored on finish_session.
    pub main_hidden: bool,
    pub started: Instant,
}

impl PickerController {
    pub fn new() -> Self {
        Self {
            inner: tokio::sync::Mutex::new(None),
            active: AtomicBool::new(false),
            live_capture: AtomicBool::new(false),
        }
    }

    pub fn set_live_capture(&self, enabled: bool) {
        self.live_capture.store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn live_capture(&self) -> bool {
        self.live_capture.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn set_active(&self, active: bool) {
        self.active.store(active, std::sync::atomic::Ordering::SeqCst);
    }

    /// High-frequency probe/preview path: avoids awaiting the tokio mutex on every sample.
    pub fn is_active_fast(&self) -> bool {
        self.active.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub async fn is_active(&self) -> bool {
        self.inner.lock().await.is_some()
    }
}

/// Runtime-only state of the floating color palette window.
/// `temp_pinned` is intentionally NOT persisted: restarting ArtKit cancels a
/// temporary pin. Long-term pinning lives in `settings.picker.palette_pinned`.
#[derive(Default)]
pub struct PaletteState {
    pub temp_pinned: bool,
    pub visible: bool,
    /// 屏幕取色期间临时收起（结束后按固定模式恢复）。
    pub hidden_by_pick: bool,
    /// 常驻模式因当前无绘画软件运行而自动收起；打开绘画软件后自动恢复显示。
    pub hidden_by_no_drawing: bool,
    /// 当前以弹窗形式显示在调色面板左右侧的模块 id（None 表示没有弹窗）。
    pub module_id: Option<String>,
    /// 最近一次屏幕取色确认的颜色（HEX，大写带 #）。调色面板恢复显示时若错过了事件，
    /// 可通过状态快照补同步到面板当前色。
    pub last_picked_hex: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutInfo {
    /// Currently registered shortcut in ArtKit notation (`Alt+Shift+C`).
    pub active: Option<String>,
    /// Registration error (conflict, invalid key, …).
    pub error: Option<String>,
    pub action: Option<String>,
}

#[derive(Default)]
pub struct ShortcutState {
    /// Registered shortcut in tauri-plugin-global-shortcut notation.
    pub registered: Option<String>,
    /// Same shortcut in ArtKit notation.
    pub active_canonical: Option<String>,
    pub error: Option<String>,
    pub action: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    /// `local` | `latest` | `error`
    pub status: String,
    pub message: String,
    pub checked_at: Option<i64>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            status: "local".into(),
            message: "本地构建版本，未配置远程更新源".into(),
            checked_at: None,
        }
    }
}

/// Registry entry for a window opened through the generic plugin window service.
#[derive(Debug, Clone)]
pub struct PluginWindowMeta {
    pub plugin_id: String,
    pub view: String,
    /// Optional caller-provided window identity; windows are reused only when
    /// plugin + view + key match.
    pub key: Option<String>,
}

pub struct AppState {
    pub paths: AppPaths,
    pub db: Arc<Database>,
    pub settings_store: SettingsStore,
    pub settings: StdRwLock<AppSettings>,
    /// 串行化设置文件的“读-改-写”，避免调色面板与主设置并发保存互相覆盖。
    pub settings_write: StdMutex<()>,
    pub plugins: Arc<PluginManager>,
    pub picker: PickerController,
    pub palette: StdMutex<PaletteState>,
    /// Open plugin windows: label → (plugin id, view). See `plugin_windows.rs`.
    pub plugin_windows: StdMutex<std::collections::HashMap<String, PluginWindowMeta>>,
    pub shortcut: StdMutex<ShortcutState>,
    /// All global shortcuts registered for host + plugins (see `hotkeys.rs`).
    pub hotkey_state: StdMutex<crate::hotkeys::HotkeyRegistry>,
    pub updates: StdMutex<UpdateState>,
    pub monitors: StdMutex<Vec<MonitorInfo>>,
    pub recent: StdMutex<Vec<ColorInfo>>,
    /// 最近一次待显示/已显示的取色结果面板载荷，供按需创建的 result 窗口挂载后取回。
    pub result_payload: StdMutex<Option<serde_json::Value>>,
    pub recent_menu: StdMutex<Option<Submenu<Wry>>>,
    pub tray_present: AtomicBool,
    /// True while the plugin manager is being toggled by the user (so the
    /// shortcut/tray can be re-evaluated).
    pub shutting_down: AtomicBool,
}

impl AppState {
    pub fn settings(&self) -> AppSettings {
        self.settings.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn shortcut_info(&self) -> ShortcutInfo {
        let sc = self.shortcut.lock().unwrap_or_else(|e| e.into_inner());
        ShortcutInfo { active: sc.active_canonical.clone(), error: sc.error.clone(), action: sc.action.clone() }
    }
}
