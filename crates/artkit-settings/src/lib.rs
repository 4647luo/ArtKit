//! User settings persisted as JSON (`settings.json`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use artkit_color_engine::CopyFormat;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("无法读写设置文件：{0}")]
    Io(#[from] std::io::Error),
    #[error("设置格式无效：{0}")]
    Invalid(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MagnifierSize {
    Compact,
    #[default]
    Standard,
    Large,
}

impl MagnifierSize {
    /// Multiplier applied to the magnifier cell size.
    pub fn scale(&self) -> f64 {
        match self {
            MagnifierSize::Compact => 0.75,
            MagnifierSize::Standard => 1.0,
            MagnifierSize::Large => 1.3,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            MagnifierSize::Compact => "紧凑",
            MagnifierSize::Standard => "标准",
            MagnifierSize::Large => "大号",
        }
    }
}

pub const DEFAULT_SHORTCUT: &str = "Alt+Shift+C";

/// 调色面板外观主题：跟随系统 / 深色 / 浅色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PaletteTheme {
    #[default]
    System,
    Dark,
    Light,
}

/// 调色面板背景效果：纯透明 / 纯色 / 高斯模糊。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PaletteBackground {
    #[default]
    Solid,
    Blur,
    Glass,
    Transparent,
}

/// 跟随模式下调色面板相对鼠标/数位笔的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PaletteFollowAnchor {
    /// 默认贴在光标右下方；贴近屏幕边缘时自动翻到另一侧。
    #[default]
    Auto,
    Right,
    Left,
    Above,
    Below,
}

/// 调色面板每次打开时的摆放位置：默认回到上次摆放的位置，也可改为跟随鼠标旁边弹出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PaletteOpenPosition {
    /// 默认：打开上次摆放的位置；尚无记录时停靠主屏右侧。
    #[default]
    Last,
    /// 每次打开都跟随鼠标/数位笔光标旁边。
    Cursor,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct GeneralSettings {
    pub launch_at_startup: bool,
    pub tray_enabled: bool,
    pub minimize_to_tray: bool,
    pub theme: Theme,
    pub language: String,
    /// 性能模式：关闭界面动画、毛玻璃与多余阴影，降低 GPU/CPU 占用（不影响取色与颜色同步）。
    pub performance_mode: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            launch_at_startup: true,
            tray_enabled: true,
            minimize_to_tray: true,
            theme: Theme::System,
            language: "zh-CN".into(),
            performance_mode: false,
        }
    }
}

/// 调色面板模块布局：左右两栏各自的模块 id 列表（由宿主持久化，两个窗口共享）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct PaletteLayout {
    pub left: Vec<String>,
    pub right: Vec<String>,
}

impl PaletteLayout {
    pub fn default_panel() -> Self {
        // 默认双栏：左栏 = HSL\HSV 色轮 + RGB + 色板；右栏 = 藏色盘 + HSV + 历史颜色。
        Self {
            left: vec!["wheel-hsv".into(), "sliders-rgb".into(), "swatches".into()],
            right: vec!["cangse".into(), "sliders-hsv".into(), "history".into()],
        }
    }
}

/// 用户自己保存的调色面板预设（只保存布局，不内置任何预设）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct PalettePreset {
    pub id: String,
    pub name: String,
    pub layout: PaletteLayout,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PickerSettings {
    pub shortcut: String,
    pub copy_format: CopyFormat,
    pub magnifier_zoom: u32,
    pub magnifier_size: MagnifierSize,
    pub auto_copy: bool,
    pub auto_save_history: bool,
    pub show_result_panel: bool,
    pub auto_close: bool,
    /// 独立调色面板（色轮/滑块小窗）尺寸（逻辑像素），支持自定义面板长度。
    pub palette_width: u32,
    pub palette_height: u32,
    /// 长期固定在屏幕上（跨重启保留）；临时固定只在本次运行有效，不落盘。
    pub palette_pinned: bool,
    /// 打开受支持的绘画软件时自动弹出调色面板，全部退出后自动收起；独立于「常驻/跟随」呼出方式。
    pub palette_auto_show_on_drawing: bool,
    /// 长期固定时记住的窗口位置（物理像素）；未设置时首次显示在主屏右侧。
    pub palette_x: Option<i32>,
    pub palette_y: Option<i32>,
    /// 开启后仅在检测到绘画软件进程运行时，才允许用快捷键呼出 / 收起调色面板。
    pub palette_drawing_only: bool,
    /// 调色面板主题：跟随系统 / 深色 / 浅色。
    pub palette_theme: PaletteTheme,
    /// 自定义窗口：开启后调色面板内各模块以卡片形式自由拖动摆放；关闭时纵向排列。
    pub palette_custom_layout: bool,
    /// 调色面板背景效果：纯透明 / 纯色 / 高斯模糊。
    pub palette_background: PaletteBackground,
    /// 跟随模式下相对光标的位置：自动避让 / 右 / 左 / 上 / 下。
    pub palette_follow_anchor: PaletteFollowAnchor,
    /// 调色面板打开位置：默认上次摆放的位置，可切换为鼠标旁边。
    pub palette_open_position: PaletteOpenPosition,
    /// 调色面板左右两栏模块布局。
    pub palette_layout: PaletteLayout,
    /// 用户保存的调色面板预设（仅自定义）。
    pub palette_presets: Vec<PalettePreset>,
    /// 调色面板改色后是否实时写入已连接的绘画软件（在宿主控制台设置）。
    pub palette_live_sync: bool,
    /// 调色面板界面版本：用于一次性迁移旧版被自动撑宽的窗口尺寸。
    pub palette_ui_version: u32,
}

impl Default for PickerSettings {
    fn default() -> Self {
        Self {
            shortcut: DEFAULT_SHORTCUT.into(),
            copy_format: CopyFormat::Hex,
            magnifier_zoom: 8,
            magnifier_size: MagnifierSize::Standard,
            auto_copy: true,
            auto_save_history: true,
            show_result_panel: true,
            auto_close: true,
            palette_width: 400,
            palette_height: 640,
            // 默认常驻：按一次快捷键显示/隐藏；如需按住才显示可在功能设置里切换为「跟随」。
            palette_pinned: true,
            palette_auto_show_on_drawing: true,
            palette_x: None,
            palette_y: None,
            palette_drawing_only: false,
            palette_theme: PaletteTheme::System,
            palette_custom_layout: false,
            palette_background: PaletteBackground::Blur,
            palette_follow_anchor: PaletteFollowAnchor::Auto,
            palette_open_position: PaletteOpenPosition::Last,
            palette_layout: PaletteLayout::default_panel(),
            palette_presets: Vec::new(),
            palette_live_sync: true,
            palette_ui_version: 9,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PluginSettings {
    pub auto_update: bool,
    /// Empty = default plugin store inside the app directory.
    pub store_dir: String,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self { auto_update: false, store_dir: String::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct DataSettings {
    pub history_limit: u32,
}

impl Default for DataSettings {
    fn default() -> Self {
        Self { history_limit: RECENT_COLOR_LIMIT }
    }
}

/// 极简版取色器只保留最近 10 个取色记录。
pub const RECENT_COLOR_LIMIT: u32 = 10;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AppSettings {
    pub general: GeneralSettings,
    pub picker: PickerSettings,
    pub plugins: PluginSettings,
    pub data: DataSettings,
    /// Per-plugin shortcut overrides keyed `"<pluginId>:<action>"` → ArtKit
    /// notation (empty string = action disabled). Missing key means the
    /// manifest default applies (except `picker.start`, which keeps using
    /// `picker.shortcut` for backwards compatibility).
    pub hotkeys: std::collections::BTreeMap<String, String>,
}

pub const MAGNIFIER_ZOOMS: [u32; 4] = [5, 8, 12, 16];

impl AppSettings {
    /// Clamps values into supported ranges. Returns a list of corrections.
    pub fn sanitize(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        if !MAGNIFIER_ZOOMS.contains(&self.picker.magnifier_zoom) {
            self.picker.magnifier_zoom = 8;
            notes.push("放大倍率无效，已重置为 8×".to_string());
        }
        if self.picker.shortcut.trim().is_empty() {
            self.picker.shortcut = DEFAULT_SHORTCUT.into();
            notes.push("快捷键为空，已重置为默认快捷键".to_string());
        }
        // 极简取色器：始终自动复制 HEX、自动保存最近 10 个记录、取色后显示结果并自动收起遮罩。
        // 旧版设置文件中可能保存了其它取值，这里统一归位（保留字段结构以兼容旧 settings.json）。
        self.data.history_limit = RECENT_COLOR_LIMIT;
        self.picker.copy_format = CopyFormat::Hex;
        self.picker.auto_copy = true;
        self.picker.auto_save_history = true;
        self.picker.show_result_panel = true;
        self.picker.auto_close = true;
        // 调色面板界面版本 2：模块改为点击后在面板左右弹出，主面板恢复单列紧凑宽度；
        // 旧版在编辑/双栏时会把窗口自动撑到 460px，这里只迁移一次，之后仍尊重用户手动调整。
        if self.picker.palette_ui_version < 2 {
            self.picker.palette_width = 344;
            self.picker.palette_ui_version = 2;
        }
        // 调色面板界面版本 4：默认改为长期常驻；默认快捷键由三键 Alt+Shift+V 改为两键 Alt+Q，
        // 避开系统 Alt+Shift 输入法切换及已被占用的 Alt+`。只迁移明确等于旧默认值的覆盖项。
        if self.picker.palette_ui_version < 4 {
            self.picker.palette_pinned = true;
            if let Some(v) = self.hotkeys.get_mut("com.artkit.color-picker:picker.palette") {
                if v.eq_ignore_ascii_case("Alt+Shift+V") || v == "Alt+`" {
                    *v = "Alt+Q".to_string();
                }
            }
            self.picker.palette_ui_version = 4;
        }
        // 调色面板界面版本 5：默认改为双栏布局（图1），背景默认纯透明且不再使用渐变；
        // 只迁移仍处于旧版默认单列布局 / 旧玻璃背景的用户，保留用户自定义布局。
        if self.picker.palette_ui_version < 5 {
            let l = &self.picker.palette_layout;
            let old_default_ids = ["wheel-hsv", "sliders-rgb", "swatches", "history"];
            let looks_like_old_default = l.right.is_empty()
                && l.left.iter().any(|id| id == "wheel-hsv")
                && l.left.iter().all(|id| old_default_ids.contains(&id.as_str()));
            if looks_like_old_default {
                self.picker.palette_layout = PaletteLayout::default_panel();
                if self.picker.palette_width <= 360 {
                    self.picker.palette_width = 400;
                }
            }
            if !matches!(self.picker.palette_background, PaletteBackground::Solid) {
                // 旧版默认模糊/玻璃背景统一改为单纯透明（不再使用渐变与背景模糊光斑）。
                self.picker.palette_background = PaletteBackground::Transparent;
            }
            self.picker.palette_ui_version = 5;
        }
        // 调色面板界面版本 6：默认改为「按快捷键才弹出」（非长期常驻、不随绘画软件自动出现），
        // 背景默认改为高斯模糊；用户若明确选择过纯色则保留，其余统一恢复模糊。
        if self.picker.palette_ui_version < 6 {
            self.picker.palette_pinned = false;
            self.picker.palette_auto_show_on_drawing = false;
            if !matches!(self.picker.palette_background, PaletteBackground::Solid) {
                self.picker.palette_background = PaletteBackground::Blur;
            }
            self.picker.palette_ui_version = 6;
        }
        // 调色面板界面版本 7：默认恢复为「常驻模式」——按一次快捷键显示/隐藏，长按不会误关闭；
        // 仍默认不随绘画软件自动出现（只通过快捷键打开），想按住才显示可在功能设置切换为「跟随」。
        if self.picker.palette_ui_version < 7 {
            self.picker.palette_pinned = true;
            self.picker.palette_ui_version = 7;
        }
        // 调色面板界面版本 8：开机自启动默认开启；调色面板打开位置默认改为「上次位置」。
        // 旧配置一次性迁移为新的默认行为，之后用户在设置里的修改都会保留。
        if self.picker.palette_ui_version < 8 {
            self.general.launch_at_startup = true;
            self.picker.palette_open_position = PaletteOpenPosition::Last;
            self.picker.palette_ui_version = 8;
        }
        // 调色面板界面版本 9：新增/默认开启「打开绘画软件自动弹出调色面板」，独立于常驻模式。
        // 旧配置一次性迁移为开启（此前没有独立于常驻模式的自动弹出行为），之后尊重用户在设置里的开关。
        if self.picker.palette_ui_version < 9 {
            self.picker.palette_auto_show_on_drawing = true;
            self.picker.palette_ui_version = 9;
        }
        self.picker.palette_width = self.picker.palette_width.clamp(240, 560);
        // 与宿主 palette.rs 的 MIN_H/MAX_H 保持一致，允许用户拉高面板后跨重启保留。
        self.picker.palette_height = self.picker.palette_height.clamp(200, 4000);
        if !matches!(
            self.general.language.as_str(),
            "zh-CN" | "zh-TW" | "en-US" | "ja-JP" | "ru-RU" | "ko-KR" | "es-ES" | "pt-BR" | "vi-VN"
        ) {
            self.general.language = "en-US".into();
        }
        // Drop overrides whose value is whitespace-only noise (kept as "" = disabled).
        for v in self.hotkeys.values_mut() {
            *v = v.trim().to_string();
            if v.eq_ignore_ascii_case("none") {
                v.clear();
            }
        }
        notes
    }
}

/// Loads/saves `settings.json` atomically.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads settings. A missing file yields defaults; a corrupt file is
    /// backed up as `settings.json.bak` and defaults are returned.
    pub fn load(&self) -> AppSettings {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => match serde_json::from_str::<AppSettings>(&text) {
                Ok(mut s) => {
                    s.sanitize();
                    s
                }
                Err(e) => {
                    log::warn!("settings.json 解析失败（{}），已备份并恢复默认设置", e);
                    let _ = std::fs::rename(&self.path, self.path.with_extension("json.bak"));
                    AppSettings::default()
                }
            },
            Err(_) => AppSettings::default(),
        }
    }

    pub fn save(&self, settings: &AppSettings) -> Result<(), SettingsError> {
        static SAVE_LOCK: Mutex<()> = Mutex::new(());
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        // 同一进程内所有 SettingsStore 克隆共享写锁，避免 .tmp 竞争与旧快照覆盖新值。
        let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(settings).map_err(|e| SettingsError::Invalid(e.to_string()))?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self.path.with_file_name(format!(
            ".settings.json.{}.{}.tmp",
            std::process::id(),
            seq
        ));
        let write_result = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &self.path)
        })();
        if let Err(e) = write_result {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_roundtrip() {
        let dir = std::env::temp_dir().join(format!("artkit-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = SettingsStore::new(dir.join("settings.json"));
        let mut s = store.load();
        assert_eq!(s.picker.shortcut, "Alt+Shift+C");
        assert_eq!(s.picker.magnifier_zoom, 8);
        assert_eq!(s.data.history_limit, 10);
        assert_eq!(s.picker.copy_format, CopyFormat::Hex);
        s.picker.magnifier_zoom = 16;
        s.picker.copy_format = CopyFormat::Rgb;
        s.data.history_limit = 200;
        store.save(&s).unwrap();
        let loaded = store.load();
        assert_eq!(loaded.picker.magnifier_zoom, 16);
        // 极简模式固定复制 HEX、只保留最近 10 条记录（旧设置被归位）。
        assert_eq!(loaded.picker.copy_format, CopyFormat::Hex);
        assert_eq!(loaded.data.history_limit, 10);
        assert!(loaded.picker.auto_copy && loaded.picker.auto_save_history && loaded.picker.show_result_panel && loaded.picker.auto_close);

        // Corrupt file falls back to defaults and creates a backup.
        std::fs::write(store.path(), "{ not json").unwrap();
        let recovered = store.load();
        assert_eq!(recovered.picker.magnifier_zoom, 8);
        assert!(store.path().with_extension("json.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_clamps() {
        let mut s = AppSettings::default();
        s.picker.magnifier_zoom = 7;
        s.data.history_limit = 9999;
        s.picker.copy_format = CopyFormat::Cmyk;
        s.picker.auto_copy = false;
        s.picker.palette_height = 1800;
        let notes = s.sanitize();
        assert_eq!(s.picker.magnifier_zoom, 8);
        assert_eq!(notes.len(), 1);
        assert_eq!(s.data.history_limit, 10);
        assert_eq!(s.picker.copy_format, CopyFormat::Hex);
        assert!(s.picker.auto_copy);
        assert_eq!(s.picker.palette_height, 1800);
    }

    #[test]
    fn palette_auto_show_defaults_on_and_persists() {
        let mut s = AppSettings::default();
        // 界面版本 9 起：「打开绘画软件自动弹出调色面板」默认开启，默认常驻、背景默认高斯模糊。
        assert!(s.picker.palette_auto_show_on_drawing);
        assert!(s.picker.palette_pinned);
        assert_eq!(s.picker.palette_background, PaletteBackground::Blur);
        assert_eq!(s.picker.palette_ui_version, 9);
        assert!(s.general.launch_at_startup);
        assert_eq!(s.picker.palette_open_position, PaletteOpenPosition::Last);
        // 旧版 settings.json 没有自动显示字段时使用新的默认值（开启）。
        let legacy: AppSettings = serde_json::from_str(r#"{"picker":{"palettePinned":true}}"#).unwrap();
        assert!(legacy.picker.palette_auto_show_on_drawing);
        let kept: AppSettings = serde_json::from_str(r#"{"picker":{"palettePinned":true,"paletteAutoShowOnDrawing":true,"paletteUiVersion":7}}"#).unwrap();
        assert!(kept.picker.palette_auto_show_on_drawing);
        assert!(kept.picker.palette_pinned);
        let mut kept = kept;
        kept.sanitize();
        assert!(kept.picker.palette_auto_show_on_drawing);
        assert!(kept.picker.palette_pinned);
        // 版本 9 之后用户手动切到「跟随」模式或关闭自动弹出，不再被迁移覆盖。
        let mut hold: AppSettings = serde_json::from_str(r#"{"picker":{"palettePinned":false,"paletteAutoShowOnDrawing":false,"paletteUiVersion":9}}"#).unwrap();
        hold.sanitize();
        assert!(!hold.picker.palette_pinned);
        assert!(!hold.picker.palette_auto_show_on_drawing);

        // 旧界面版本 5/6：迁移到“默认常驻 + 模糊背景”，并最终一次性迁移开启自动弹出。
        let mut old: AppSettings = serde_json::from_str(r#"{"picker":{"palettePinned":false,"paletteAutoShowOnDrawing":false,"paletteBackground":"transparent","paletteUiVersion":5}}"#).unwrap();
        old.sanitize();
        assert!(old.picker.palette_pinned);
        assert!(old.picker.palette_auto_show_on_drawing);
        assert_eq!(old.picker.palette_background, PaletteBackground::Blur);
        assert_eq!(old.picker.palette_ui_version, 9);

        s.picker.palette_auto_show_on_drawing = false;
        s.picker.palette_ui_version = 9;
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"paletteAutoShowOnDrawing\":false"));
        let restored: AppSettings = serde_json::from_str(&json).unwrap();
        assert!(!restored.picker.palette_auto_show_on_drawing);
    }

    #[test]
    fn concurrent_saves_keep_last_value() {
        let dir = std::env::temp_dir().join(format!("artkit-settings-concurrent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = SettingsStore::new(dir.join("settings.json"));
        let mut handles = Vec::new();
        for i in 0..8u32 {
            let store = store.clone();
            handles.push(std::thread::spawn(move || {
                let mut s = AppSettings::default();
                s.picker.magnifier_zoom = if i % 2 == 0 { 12 } else { 16 };
                store.save(&s).unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let loaded = store.load();
        assert!(loaded.picker.magnifier_zoom == 12 || loaded.picker.magnifier_zoom == 16);
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}