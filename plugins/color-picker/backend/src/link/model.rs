// 连接层共享数据模型：颜色、槽位快照、写入请求、设置与适配器句柄。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::{csp, hsjpro, krita, photoshop, sai2, udm};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub transparent: bool,
}

impl SlotColor {
    pub fn opaque(rgb: Rgb) -> Self {
        Self { r: rgb.r, g: rgb.g, b: rgb.b, transparent: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkSnapshot {
    pub fg: SlotColor,
    pub bg: SlotColor,
    pub active: u8,
}

impl LinkSnapshot {
    pub fn hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.fg.r, self.fg.g, self.fg.b)
    }
}

/// What ArtKit asks an adapter to write.
#[derive(Clone, Debug)]
pub struct WriteSpec {
    /// `fg` | `bg` | `both` | `swap`
    pub op: String,
    pub rgb: Rgb,
    pub bg: Option<Rgb>,
    pub transparent: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LinkSettings {
    /// Poll connected adapters for external colour changes (bidirectional sync).
    pub watch_external: bool,
    /// Adapters that receive colours when ArtKit writes (picker commit / inject button).
    pub write_enabled: BTreeMap<String, bool>,
    /// Auto-write the active software's colour when ArtKit picks a new screen colour.
    pub auto_push_on_pick: bool,
    /// Preferred Photoshop instance PID (multi-instance routing). `None` follows the
    /// foreground healthy Photoshop instance, then the freshest heartbeat.
    pub photoshop_pid: Option<u32>,
    /// Preferred 优动漫 PAINT instance PID. `None` follows the foreground instance when
    /// several are running; never attaches the first process blindly.
    pub udm_pid: Option<u32>,
    /// Automatically reconnect CSP Companion after ArtKit starts / connection drops.
    pub csp_auto_connect: bool,
    /// 是否允许通过合成点击同步优动漫 PAINT 的原生色轮/色三角。
    /// 默认 true：颜色双向互通并同步色轮；遇到鼠标跳动/卡住时可在取色器设置里关闭，仅同步精确颜色槽。
    pub udm_wheel_sync: bool,
    /// 是否允许同步画世界 Pro 原生色轮。默认 true；关闭后只写颜色副本，绝不发送面板点击。
    #[serde(default = "default_true")]
    pub hsj_wheel_sync: bool,
    /// 是否允许同步 PaintTool SAI 2 原生色轮（写色后请求色轮/色块面板重绘）。
    #[serde(default = "default_true")]
    pub sai_wheel_sync: bool,
    /// 画世界 Pro 固定使用内存写入（已作为默认且唯一主方式，不再提供界面开关）。
    #[serde(default = "default_true")]
    pub hsj_memory_write: bool,
    /// 链接设置版本：v2 将优动漫色轮同步迁移为默认开启；v3 为画世界 Pro 增加色轮同步开关。
    #[serde(default)]
    pub settings_version: u32,
    /// Manual adapter-type overrides for misidentified processes: `pid -> adapterId`.
    pub type_overrides: BTreeMap<String, String>,
}

impl Default for LinkSettings {
    fn default() -> Self {
        let mut write_enabled = BTreeMap::new();
        write_enabled.insert("photoshop".to_string(), true);
        write_enabled.insert("csp".to_string(), false);
        write_enabled.insert("udm".to_string(), true);
        write_enabled.insert("sai2".to_string(), true);
        write_enabled.insert("krita".to_string(), true);
        write_enabled.insert("hsjpro".to_string(), true);
        Self {
            watch_external: true,
            write_enabled,
            // Auto-apply after a screen pick is the primary workflow of the simplified
            // picker; it can still be turned off with `autoPushOnPick=false`.
            auto_push_on_pick: true,
            photoshop_pid: None,
            udm_pid: None,
            csp_auto_connect: true,
            udm_wheel_sync: true,
            hsj_wheel_sync: true,
            sai_wheel_sync: true,
            hsj_memory_write: true,
            settings_version: 5,
            type_overrides: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConnHistoryItem {
    pub at: i64,
    pub event: String,
    pub detail: String,
}

/// Per-adapter connection diagnostics (Connection Diagnostics center, phase 9).
#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConnStats {
    pub state: String,
    pub connected_at: Option<i64>,
    pub disconnected_at: Option<i64>,
    pub reconnect_count: u64,
    pub pid: Option<u32>,
    pub version: Option<String>,
    pub connect_latency_ms: Option<u64>,
    pub last_read_ok_at: Option<i64>,
    pub last_write_ok_at: Option<i64>,
    pub last_verified_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
    pub history: Vec<ConnHistoryItem>,
}

impl ConnStats {
    pub(super) fn push(&mut self, event: &str, detail: impl Into<String>) {
        let detail = detail.into();
        // Never keep secrets in the history (CSP pairing password etc.).
        let safe: String = detail.chars().filter(|c| !c.is_control()).take(240).collect();
        self.history.push(ConnHistoryItem { at: crate::store::now_millis(), event: event.to_string(), detail: safe });
        if self.history.len() > 40 {
            self.history.remove(0);
        }
    }
}

/// 每个适配器独立持有自己的互斥锁：实时预览线程可只锁当前目标适配器写入，
/// 不再被 `LinkManager` 的全局锁串行化，也不会阻塞其他适配器或 RPC。
#[derive(Clone)]
pub struct AdapterHandles {
    pub ps: Arc<Mutex<photoshop::PhotoshopLink>>,
    pub csp: Arc<Mutex<csp::CspLink>>,
    pub udm: Arc<Mutex<udm::UdmLink>>,
    pub sai2: Arc<Mutex<sai2::Sai2Link>>,
    pub krita: Arc<Mutex<krita::KritaLink>>,
    pub hsjpro: Arc<Mutex<hsjpro::HsjLink>>,
}


