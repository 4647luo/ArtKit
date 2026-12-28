//! Plugin bridge: the unified `ColorData` payload exchanged over the ArtKit
//! host message bus, plus the plugin's own preferences.
//!
//! Other plugins (Reference Finder, Drawing Assistant) never call into this
//! plugin directly — they send `COLOR_PICKED` / `COLOR_ADDED_TO_PALETTE` /
//! `COLOR_INJECTION_REQUESTED` through the host, which routes by capability to
//! this plugin; the host then pushes a `comm.message` event into our stdin.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use artkit_color_engine::{parse_hex, ColorInfo};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Unified color payload for inter-plugin messages (see docs/architecture.md).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorData {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub hex: String,
    #[serde(default)]
    pub r: u8,
    #[serde(default)]
    pub g: u8,
    #[serde(default)]
    pub b: u8,
    #[serde(default = "default_alpha")]
    pub a: u8,
    #[serde(default)]
    pub rgb: String,
    #[serde(default)]
    pub rgba: String,
    #[serde(default)]
    pub hsl: String,
    #[serde(default)]
    pub hsv: String,
    /// `screen` | `reference-finder` | `drawing-assistant` | `manual`
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub source_image: String,
    #[serde(default)]
    pub timestamp: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_alpha() -> u8 {
    255
}

impl ColorData {
    pub fn from_info(info: &ColorInfo, source: &str, source_image: &str, name: &str) -> Self {
        let now = crate::store::now_millis();
        Self {
            id: format!("c-{now}-{:02X}{:02X}{:02X}", info.r, info.g, info.b),
            hex: info.hex.clone(),
            r: info.r,
            g: info.g,
            b: info.b,
            a: info.a,
            rgb: info.rgb.clone(),
            rgba: info.rgba.clone(),
            hsl: info.hsl.clone(),
            hsv: info.hsv.clone(),
            source: source.to_string(),
            source_image: source_image.to_string(),
            timestamp: now,
            name: name.to_string(),
            tags: Vec::new(),
        }
    }

    /// Tolerant parser for payloads coming over the bus: accepts a full
    /// `ColorData`, a `{ color: ColorData }` wrapper, or minimal shapes such as
    /// `{hex}` / `{r,g,b}`. Fills derived fields through the color engine.
    pub fn parse(payload: &Value) -> Option<Self> {
        // Accepts `{ color: { …ColorData } }`, `{ color: "#RRGGBB" }` shorthand, or a bare color object.
        let color_field = payload.get("color").filter(|v| !v.is_null());
        let shorthand = color_field.and_then(|v| v.as_str());
        let obj = match color_field {
            Some(v) if !v.is_string() => v,
            _ => payload,
        };
        let hex = match shorthand {
            Some(s) => Some(s.to_string()),
            None => obj.get("hex").and_then(|v| v.as_str()).map(|s| s.to_string()),
        };
        let (r, g, b, a) = match hex.as_deref().and_then(parse_hex) {
            Some(v) => v,
            None => {
                let r = obj.get("r").and_then(|v| v.as_u64())? as u8;
                let g = obj.get("g").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                let b = obj.get("b").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                let a = obj.get("a").and_then(|v| v.as_u64()).unwrap_or(255) as u8;
                (r, g, b, a)
            }
        };
        let info = ColorInfo::from_rgba(r, g, b, a);
        let mut data = Self::from_info(
            &info,
            obj.get("source").and_then(|v| v.as_str()).unwrap_or("unknown"),
            obj.get("sourceImage").and_then(|v| v.as_str()).unwrap_or(""),
            obj.get("name").and_then(|v| v.as_str()).unwrap_or(""),
        );
        if let Some(id) = obj.get("id").and_then(|v| v.as_str()) {
            if !id.is_empty() {
                data.id = id.to_string();
            }
        }
        if let Some(ts) = obj.get("timestamp").and_then(|v| v.as_i64()) {
            if ts > 0 {
                data.timestamp = ts;
            }
        }
        if let Some(tags) = obj.get("tags").and_then(|v| v.as_array()) {
            data.tags = tags.iter().filter_map(|t| t.as_str().map(|s| s.to_string())).collect();
        }
        Some(data)
    }

    pub fn to_json(&self) -> Value {
        json!(self)
    }
}

/// Plugin-local preferences (persisted in `prefs.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    /// Whether colors sent by other plugins are accepted into history/favorites/palettes.
    pub accept_plugin_colors: bool,
    /// 快速注入模式：取色确认后立即注入当前目标软件。
    pub quick_inject: bool,
    /// 连续取色：取色确认后自动再次开始取色。
    pub continuous_pick: bool,
    /// 是否把当前颜色作为标记色同步给绘画辅助（若已安装并启用）。
    pub sync_marker_with_drawing_assistant: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            accept_plugin_colors: true,
            quick_inject: false,
            continuous_pick: false,
            sync_marker_with_drawing_assistant: false,
        }
    }
}

pub struct PrefsStore {
    path: PathBuf,
    prefs: Mutex<Prefs>,
}

impl PrefsStore {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("prefs.json");
        let prefs = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Prefs>(&t).ok())
            .unwrap_or_default();
        Self { path, prefs: Mutex::new(prefs) }
    }

    pub fn get(&self) -> Prefs {
        self.prefs.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn update(&self, patch: &Value) -> Prefs {
        let mut cur = self.get();
        if let Some(v) = patch.get("acceptPluginColors").and_then(|v| v.as_bool()) {
            cur.accept_plugin_colors = v;
        }
        if let Some(v) = patch.get("quickInject").and_then(|v| v.as_bool()) {
            cur.quick_inject = v;
        }
        if let Some(v) = patch.get("continuousPick").and_then(|v| v.as_bool()) {
            cur.continuous_pick = v;
        }
        if let Some(v) = patch.get("syncMarkerWithDrawingAssistant").and_then(|v| v.as_bool()) {
            cur.sync_marker_with_drawing_assistant = v;
        }
        if let Ok(text) = serde_json::to_string_pretty(&cur) {
            let _ = std::fs::write(&self.path, text);
        }
        *self.prefs.lock().unwrap_or_else(|e| e.into_inner()) = cur.clone();
        cur
    }
}