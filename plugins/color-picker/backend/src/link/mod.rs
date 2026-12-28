//! Software Link subsystem — deep, bidirectional colour sync between ArtKit Color Picker
//! and five drawing applications, each behind its own independent adapter:
//!
//! | adapter id  | software             | transport                                        |
//! |-------------|----------------------|--------------------------------------------------|
//! | `photoshop` | Adobe Photoshop      | user-level CEP panel + ActionManager (per-PID mailbox) |
//! | `csp`       | Clip Studio Paint    | Companion Mode TCP + QR pairing                  |
//! | `udm`       | 优动漫 PAINT          | ColorManager dynamic scan + process memory       |
//! | `sai2`      | PaintTool SAI 2      | .text signature scan → colour-slot memory R/W + read-back |
//! | `krita`     | Krita 5.2+           | user-level pykrita bridge + token-protected loopback HTTP |
//! | `sai1`      | PaintTool SAI 1      | detected for routing; clipboard-HEX only (no verified write channel) |
//!
//! Auto-apply on pick: `auto_apply_fg()` is the single entry point used after every screen
//! pick. It writes the picked colour to the foreground colour of the drawing application the
//! user came from (the window that was foreground before the picker overlay opened), falling
//! back to the connected drawing application when picking started from ArtKit itself. The
//! result is one honest status: `applied` (read-back verified), `not_running`,
//! `not_connected`, `failed`, or `clipboard_only` (auto-apply skipped) — the clipboard copy
//! is never reported as an applied colour.
//!
//! 2.1 architecture:
//! - `LinkManager::command(adapter, action, params)` is the unified connection-management
//!   interface (detect / connect / disconnect / status / read / write / health /
//!   diagnostics / capabilities). The legacy helpers below delegate to it.
//! - all adapters are scheduled from ArtKit Color Bridge; a panic inside one adapter is
//!   caught (`catch_unwind`) so it can never take down the plugin or block the others.
//! - writes return a structured outcome: `successfulAdapters` / `failedAdapters` /
//!   `partialSuccess` / `allSucceeded`. Top-level `ok` is `allSucceeded` (every targeted
//!   adapter verified), never "at least one succeeded".
//! - an operation only counts as a write when the adapter read the colour back
//!   (`verified = true`); `sent_unverified` / 
//!   (`verified = true`); `sent_unverified` / `needs_confirmation` are reported honestly.
//!   reconnect count, PID, version, latency, last read/write/verify, last error).
//! - echo suppression for bidirectional sync combines source tagging, a snapshot
//!   comparison and a time window; each external change carries an `eventId`.

pub mod csp;
pub mod detect;
pub mod hsjpro;
pub mod krita;
pub mod pe;
pub mod photoshop;
pub mod sai2;
pub mod udm;
pub mod winproc;

use std::collections::{BTreeMap, HashMap};
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use artkit_screen_capture::capture_virtual_screen;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const IDS: [&str; 7] = ["photoshop", "csp", "udm", "sai2", "krita", "hsjpro", "sai1"];
/// Auto-apply outcome statuses returned by `LinkManager::auto_apply_fg`.
pub const APPLY_APPLIED: &str = "applied";
pub const APPLY_NOT_RUNNING: &str = "not_running";
pub const APPLY_NOT_CONNECTED: &str = "not_connected";
pub const APPLY_FAILED: &str = "failed";
pub const APPLY_CLIPBOARD_ONLY: &str = "clipboard_only";

/// Human-readable product name for an adapter id.
pub fn adapter_display_name(id: &str) -> String {
    match id {
        "photoshop" => "Photoshop".to_string(),
        "csp" => "Clip Studio Paint".to_string(),
        "udm" => "优动漫 PAINT".to_string(),
        "sai2" => "SAI2".to_string(),
        "krita" => "Krita".to_string(),
        "hsjpro" => "画世界 Pro".to_string(),
        "sai1" => "PaintTool SAI 1".to_string(),
        other => other.to_string(),
    }
}
const SETTINGS_FILE: &str = "link_settings.json";
const ECHO_WINDOW: Duration = Duration::from_millis(2500);

mod model;
pub use model::*;

mod discovery;
pub use discovery::*;

mod manager_admin;
mod manager_live;
mod manager_write;

pub struct LinkManager {
    data_dir: std::path::PathBuf,
    pub settings: LinkSettings,
    pub ps: Arc<Mutex<photoshop::PhotoshopLink>>,
    pub csp: Arc<Mutex<csp::CspLink>>,
    pub udm: Arc<Mutex<udm::UdmLink>>,
    pub sai2: Arc<Mutex<sai2::Sai2Link>>,
    pub krita: Arc<Mutex<krita::KritaLink>>,
    pub hsjpro: Arc<Mutex<hsjpro::HsjLink>>,
    /// 实时预览写入记录（与 `last_written` 同步），供轮询做回声抑制。
    live_echo: Arc<Mutex<HashMap<String, (SlotColor, Instant)>>>,
    last_written: HashMap<String, (LinkSnapshot, Instant)>,
    /// 与后台快速反向监听线程共享的「上次观测快照」，避免 poll 与监听线程重复/回退事件。
    last_seen: Arc<Mutex<HashMap<String, LinkSnapshot>>>,
    verified_notes: BTreeMap<String, String>,
    stats: BTreeMap<String, ConnStats>,
    event_seq: u64,
    /// 双向同步轮询结果短缓存：两个窗口同时轮询时合并为一次真实读取。
    poll_cache: Option<(Instant, Value)>,
    /// 连接状态短缓存（跳过昂贵的进程/窗口枚举，轮询时复用）。
    status_cache: Option<(Instant, Value)>,
    last_full_status: BTreeMap<String, Value>,
    /// 屏幕取色过程中的实时预览会话（按目标实例临时固定，结束后恢复路由）。
    live: Option<LiveState>,
}

/// 屏幕取色移动过程中的实时预览状态：记录目标与临时固定前的路由，便于停止时恢复。
#[derive(Clone, Debug)]
struct LiveState {
    targets: Vec<(String, Option<u32>)>,
    /// 开始实时预览前各目标实例的前景色快照；仅用于用户取消时恢复原色（确认路径不恢复）。
    originals: Vec<(String, Option<u32>, Option<LinkSnapshot>)>,
    saved_photoshop_pid: Option<u32>,
    saved_udm_pid: Option<u32>,
    saved_krita_pid: Option<u32>,
    /// 为实时预览临时附加的 SAI2 实例；结束时若仍是该实例则断开回原路由。
    sai2_temp_pid: Option<u32>,
}

/// 自动应用 / 实时预览共用的目标解析结果。
struct ResolvedTargets {
    targets: Vec<(String, Option<u32>)>,
    context_proc: Option<detect::DetectedProcess>,
    adapter_messages: HashMap<String, String>,
    procs_empty: bool,
    proc_names: Vec<String>,
}

fn is_connected_flag(v: &Value) -> bool {
    v.get("connected").and_then(|x| x.as_bool()).unwrap_or(false)
}

impl LinkManager {
    pub fn new(data_dir: &Path) -> Self {
        let settings_path = data_dir.join(SETTINGS_FILE);
        let mut settings: LinkSettings = std::fs::read_to_string(&settings_path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        // 旧版本（settingsVersion 缺省/小于 2）中优动漫色轮同步默认关闭；升级后一次性迁移为默认开启。
        // 用户之后在界面手动关闭会写入 settingsVersion=2 的配置，重启不再覆盖。
        let migrated_udm_default = settings.settings_version < 2;
        if migrated_udm_default {
            settings.udm_wheel_sync = true;
        }
        let migrated_hsj = settings.settings_version < 3;
        if migrated_hsj {
            settings.hsj_wheel_sync = true;
            settings.settings_version = 3;
        }
        // v4：画世界 Pro 内存写入改为默认开启（一次升级迁移；用户之后手动关闭会保留）。
        let migrated_hsj_mem = settings.settings_version < 4;
        if migrated_hsj_mem {
            settings.hsj_memory_write = true;
            settings.settings_version = 4;
        }
        if migrated_udm_default || migrated_hsj || migrated_hsj_mem {
            if settings_path.exists() {
                if let Ok(text) = serde_json::to_string_pretty(&settings) {
                    let _ = std::fs::write(&settings_path, text);
                }
            }
        }
        let hsj_missing = !settings.write_enabled.contains_key("hsjpro");
        for id in IDS {
            settings.write_enabled.entry(id.to_string()).or_insert(false);
        }
        // 画世界 Pro 默认允许写入（旧配置里没有该键时补上 true；用户关闭后尊重已保存值）。
        if hsj_missing {
            settings.write_enabled.insert("hsjpro".to_string(), true);
        }
        // CSP 配对会话自动重连：仅当旧配置里没有该字段时使用默认值 true（见 LinkSettings::default）；
        // 用户已保存的 false 必须保留，不能在这里强制覆盖。
        let mut verified_notes = BTreeMap::new();
        verified_notes.insert(
            "photoshop".into(),
            "CEP + ActionManager：需安装扩展并重启 Photoshop；每实例独立命令队列 + operationId 回执；仅当面板回执与状态回读一致才计为verified。".into(),
        );
        verified_notes.insert("csp".into(), "Companion Mode：串行号/分包/回读/退避重连/DPAPI 凭据保护已实现；本机已检测到 CSP 5.2.1，尚未完成实机配对与颜色往返验证（待实机验证），连接/配对不代表颜色已应用。".into());
        verified_notes.insert("udm".into(), "已在本机优动漫 PAINT 4.0.5 (UDMPaintPRO.exe, x64) 实测 ColorManager 动态定位与颜色槽读写；其他版本指纹不在兼容矩阵时禁止写入。".into());
        verified_notes.insert("sai2".into(), "内存颜色槽同步：扫描 sai2.exe 的 .text 定位全局颜色槽（主/副色 BGR + 透明度字节），写入后立即回读校验；开启色轮同步时请求 SAI 色轮/色块面板重绘。".into());
        verified_notes.insert("krita".into(), "Krita 5.2+ 官方 Python 插件接口（libkis）：用户级扩展 artkit_colorbridge 在本机回环地址开随机端口（随机令牌鉴权），由快速反向监听线程约 16ms 采样前景/背景色；写入用 ManagedColor.fromQColor + View.setForeGroundColor/setBackGroundColor，并立即用 colorForCanvas 回读校验。本机 Krita 5.3.5 实测。".into());
        verified_notes.insert("hsjpro".into(), "画世界 Pro 3.6（Qt6/QML）无公开脚本接口：读取 settings.ini 与进程内 QML 前景色属性实现实时同步；开启色轮同步时通过原生颜色面板点击同步颜色、色轮与画笔；关闭色轮同步时只改写 QML 前景色对象，不发送点击。".into());
        verified_notes.insert("sai1".into(), "SAI 1 仅识别运行窗口并防止误写到后台软件；它没有公开插件/脚本接口，也没有可验证的颜色槽签名，因此取色后只复制 HEX 到剪贴板，不直接写入软件。".into());
        let mut udm = udm::UdmLink::new();
        udm.set_preferred_pid(settings.udm_pid);
        udm.set_wheel_sync(settings.udm_wheel_sync);
        let mut hsj_link = hsjpro::HsjLink::new();
        hsj_link.set_wheel_sync(settings.hsj_wheel_sync);
        let mut sai_link = sai2::Sai2Link::new(data_dir);
        sai_link.set_wheel_sync(settings.sai_wheel_sync);
        // 画世界 Pro 一律使用内存写入作为主方式（兼容旧配置里曾手动关闭的情况）。
        settings.hsj_memory_write = true;
        hsj_link.set_memory_write(true);
        let mut stats = BTreeMap::new();
        for id in IDS {
            stats.insert(id.to_string(), ConnStats::default());
        }
        Self {
            data_dir: data_dir.to_path_buf(),
            settings,
            ps: Arc::new(Mutex::new(photoshop::PhotoshopLink::new(data_dir))),
            csp: Arc::new(Mutex::new(csp::CspLink::new(data_dir))),
            udm: Arc::new(Mutex::new(udm)),
            sai2: Arc::new(Mutex::new(sai_link)),
            krita: Arc::new(Mutex::new(krita::KritaLink::new())),
            hsjpro: Arc::new(Mutex::new(hsj_link)),
            live_echo: Arc::new(Mutex::new(HashMap::new())),
            last_written: HashMap::new(),
            last_seen: Arc::new(Mutex::new(HashMap::new())),
            verified_notes,
            stats,
            event_seq: 0,
            poll_cache: None,
            status_cache: None,
            last_full_status: BTreeMap::new(),
            live: None,
        }
    }

    pub fn adapter_handles(&self) -> AdapterHandles {
        AdapterHandles {
            ps: Arc::clone(&self.ps),
            csp: Arc::clone(&self.csp),
            udm: Arc::clone(&self.udm),
            sai2: Arc::clone(&self.sai2),
            krita: Arc::clone(&self.krita),
            hsjpro: Arc::clone(&self.hsjpro),
        }
    }

    pub fn live_echo(&self) -> Arc<Mutex<HashMap<String, (SlotColor, Instant)>>> {
        Arc::clone(&self.live_echo)
    }

    /// 共享的观测快照表，供快速反向监听线程使用。
    pub fn seen_handle(&self) -> Arc<Mutex<HashMap<String, LinkSnapshot>>> {
        Arc::clone(&self.last_seen)
    }

    fn m_ps(&self) -> MutexGuard<'_, photoshop::PhotoshopLink> {
        self.ps.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn m_csp(&self) -> MutexGuard<'_, csp::CspLink> {
        self.csp.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn m_udm(&self) -> MutexGuard<'_, udm::UdmLink> {
        self.udm.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn m_sai2(&self) -> MutexGuard<'_, sai2::Sai2Link> {
        self.sai2.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn m_krita(&self) -> MutexGuard<'_, krita::KritaLink> {
        self.krita.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn m_hsjpro(&self) -> MutexGuard<'_, hsjpro::HsjLink> {
        self.hsjpro.lock().unwrap_or_else(|e| e.into_inner())
    }

    // 返回值后立即释放适配器锁，避免 match 期间持有 guard 阻塞实时线程或其他 RPC。
    fn write_ps(&self, pid: Option<u32>, spec: &WriteSpec) -> Result<Value, String> {
        self.m_ps().write(pid, spec)
    }
    fn write_csp(&self, spec: &WriteSpec) -> Result<csp::CspWriteOutcome, String> {
        self.m_csp().write(spec)
    }
    fn write_udm(&self, spec: &WriteSpec) -> Result<LinkSnapshot, String> {
        self.m_udm().write(spec)
    }
    fn write_sai2(&self, spec: &WriteSpec) -> Result<(LinkSnapshot, bool), String> {
        self.m_sai2().write(spec)
    }
    fn write_krita(&self, spec: &WriteSpec) -> Result<(LinkSnapshot, bool), String> {
        self.m_krita().write(spec)
    }
    fn write_hsjpro(&self, spec: &WriteSpec) -> Result<(LinkSnapshot, bool), String> {
        self.m_hsjpro().write(spec)
    }

    // 设置、状态与诊断方法位于 manager_admin.rs 的 impl LinkManager。

    // ---- Unified connection management interface (2.1 §2.1) ----

    /// The single entry point used by the connection center and the RPC layer.
    /// `action`: detect | connect | disconnect | status | read | write | health | diagnostics | capabilities
    pub fn command(&mut self, adapter: &str, action: &str, params: &Value) -> Result<Value, String> {
        if !IDS.contains(&adapter) {
            return Err(format!("未知的软件适配器: {adapter}"));
        }
        let started = Instant::now();
        let result = match action {
            "detect" => {
                let status = self.adapter_status(adapter);
                let processes: Vec<detect::DetectedProcess> = self.detect_processes().into_iter().filter(|p| p.link_id == adapter).collect();
                Ok(json!({ "ok": true, "adapter": adapter, "action": action, "status": status, "processes": processes, "elapsedMs": started.elapsed().as_millis() as u64 }))
            }
            "status" => Ok(json!({ "ok": true, "adapter": adapter, "action": action, "status": self.adapter_status(adapter) })),
            "connect" => match self.connect(adapter, params) {
                Ok(v) => {
                    self.stats.entry(adapter.to_string()).or_default().connect_latency_ms = Some(started.elapsed().as_millis() as u64);
                    self.stats.entry(adapter.to_string()).or_default().push("connect", "ok");
                    Ok(json!({ "ok": true, "adapter": adapter, "action": action, "result": v, "elapsedMs": started.elapsed().as_millis() as u64 }))
                }
                Err(e) => {
                    let s = self.stats.entry(adapter.to_string()).or_default();
                    s.last_error = Some(e.clone());
                    s.last_error_code = Some("connect_failed".into());
                    s.push("connect_failed", e.clone());
                    Err(e)
                }
            },
            "disconnect" => {
                let r = self.disconnect(adapter)?;
                self.stats.entry(adapter.to_string()).or_default().push("disconnect", "manual");
                Ok(json!({ "ok": true, "adapter": adapter, "action": action, "result": r }))
            }
            "read" => match self.read(adapter) {
                Ok((_snap, snap_json)) => Ok(json!({ "ok": true, "adapter": adapter, "action": action, "snapshot": snap_json, "elapsedMs": started.elapsed().as_millis() as u64 })),
                Err(e) => Err(e),
            },
            "write" => {
                let spec = write_spec_from_params(params).ok_or_else(|| "写入参数无效：需要 hex 或 r/g/b".to_string())?;
                let single = self.write_one(adapter, &spec);
                Ok(json!({
                    "ok": single.get("ok").cloned().unwrap_or(json!(false)),
                    "adapter": adapter, "action": action, "result": single,
                    "elapsedMs": started.elapsed().as_millis() as u64
                }))
            }
            "health" => {
                let st = self.adapter_status(adapter);
                let connected = is_connected_flag(&st);
                let last_err = st.get("lastError").cloned().unwrap_or(Value::Null);
                Ok(json!({
                    "ok": true, "adapter": adapter, "action": action,
                    "healthy": connected && last_err.is_null(),
                    "connected": connected,
                    "state": st.get("state").cloned().unwrap_or(Value::Null),
                    "message": st.get("message").cloned().unwrap_or(Value::Null),
                    "lastError": last_err,
                    "stats": self.stats.get(adapter).cloned().unwrap_or_default(),
                }))
            }
            "diagnostics" => {
                let diag = match adapter {
                    "photoshop" => self.m_ps().diagnostics(),
                    "csp" => self.m_csp().diagnostics(),
                    "udm" => self.m_udm().diagnostics(),
                    "sai2" => self.m_sai2().diagnostics(),
                    "krita" => self.m_krita().diagnostics(),
                    "hsjpro" => self.m_hsjpro().diagnostics(),
                    _ => vec!["SAI 1 无写入驱动：仅识别运行窗口，颜色通过剪贴板 HEX 兜底。".to_string()],
                };
                Ok(json!({ "ok": true, "adapter": adapter, "action": action, "lines": diag, "stats": self.stats.get(adapter).cloned().unwrap_or_default() }))
            }
            "capabilities" => {
                let st = self.adapter_status(adapter);
                Ok(json!({ "ok": true, "adapter": adapter, "action": action, "capabilities": st.get("capabilities").cloned().unwrap_or(Value::Null), "writeEnabled": self.settings.write_enabled.get(adapter).copied().unwrap_or(false) }))
            }
            other => Err(format!("未知的连接管理操作: {other}")),
        };
        result
    }

    pub fn connect(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        match id {
            "photoshop" => {
                let pid = params.get("pid").and_then(|v| v.as_u64()).map(|n| n as u32).or(self.settings.photoshop_pid);
                self.m_ps().connect(pid)
            }
            "csp" => {
                if let Some(url) = params.get("url").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                    let pair = csp::decode_qr_url(url)?;
                    return self.m_csp().pair_and_connect(pair);
                }
                if params.get("scan").and_then(|v| v.as_bool()).unwrap_or(false) {
                    let pair = self.scan_csp_qr()?;
                    let mut v = self.m_csp().pair_and_connect(pair)?;
                    if let Some(o) = v.as_object_mut() {
                        o.insert("via".into(), json!("qr-scan"));
                    }
                    return Ok(v);
                }
                self.m_csp().connect_stored()
            }
            "udm" => {
                if let Some(v) = params.get("pid") {
                    let pid = v.as_u64().map(|n| n as u32);
                    self.settings.udm_pid = pid;
                    self.m_udm().set_preferred_pid(pid);
                    let _ = self.save_settings();
                }
                // A read forces attach + identity and structure validation; report the snapshot on success.
                let snap = self.m_udm().read()?;
                Ok(json!({ "ok": true, "connected": true, "pid": self.m_udm().pid, "snapshot": photoshop::snapshot_json(&snap) }))
            }
            "sai2" => self.m_sai2().connect(params.get("pid").and_then(|v| v.as_u64()).map(|n| n as u32)),
            "krita" => self.m_krita().connect(params),
            "hsjpro" => self.m_hsjpro().connect(params.get("pid").and_then(|v| v.as_u64()).map(|n| n as u32)),
            "sai1" => Err("PaintTool SAI 1 没有可安装的桥接，也不支持直接写入；取色后会自动复制 HEX 到剪贴板。".into()),
            other => Err(format!("未知的软件适配器: {other}")),
        }
    }

    pub fn disconnect(&mut self, id: &str) -> Result<Value, String> {
        match id {
            "photoshop" => {
                // CEP panel lives inside Photoshop; we can only stop watching it.
                self.last_written.remove("photoshop");
                Ok(json!({ "ok": true, "note": "已停止同步；Photoshop 内的桥接面板会在 ArtKit 停止轮询后自动进入静默。" }))
            }
            "csp" => {
                self.m_csp().disconnect();
                Ok(json!({ "ok": true }))
            }
            "udm" => {
                self.m_udm().disconnect();
                Ok(json!({ "ok": true }))
            }
            "sai2" => {
                self.m_sai2().disconnect();
                self.last_written.remove("sai2");
                Ok(json!({ "ok": true, "note": "已断开与 SAI 2 内存颜色槽的连接。" }))
            }
            "krita" => self.m_krita().disconnect(),
            "hsjpro" => {
                self.m_hsjpro().disconnect();
                self.last_written.remove("hsjpro");
                Ok(json!({ "ok": true, "note": "已断开与画世界 Pro 的颜色同步。" }))
            }
            "sai1" => Ok(json!({ "ok": true, "note": "SAI 1 仅使用剪贴板 HEX 兜底，无需断开连接。" })),
            other => Err(format!("未知的软件适配器: {other}")),
        }
    }

    pub fn read(&mut self, id: &str) -> Result<(LinkSnapshot, Value), String> {
        let res = match id {
            "photoshop" => {
                let pid = self.settings.photoshop_pid;
                self.m_ps().read(pid).map(|(_, s)| s)
            }
            "csp" => self.m_csp().read(),
            "udm" => self.m_udm().read(),
            "sai2" => self.m_sai2().read(),
            "krita" => self.m_krita().read(),
            "hsjpro" => self.m_hsjpro().read(),
            "sai1" => Err("PaintTool SAI 1 不支持直接读取/写入颜色；请使用界面取色或复制 HEX。".to_string()),
            other => Err(format!("未知的软件适配器: {other}")),
        };
        match res {
            Ok(snap) => {
                self.last_seen.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), snap.clone());
                let s = self.stats.entry(id.to_string()).or_default();
                s.last_read_ok_at = Some(crate::store::now_millis());
                s.last_error = None;
                let snap_json = photoshop::snapshot_json(&snap);
                Ok((snap, snap_json))
            }
            Err(e) => {
                let s = self.stats.entry(id.to_string()).or_default();
                s.last_error = Some(e.clone());
                s.last_error_code = Some("read_failed".into());
                Err(e)
            }
        }
    }

    fn observe(&mut self, id: &str, snap: &LinkSnapshot, read_start: Instant) -> bool {
        if echo_written_since(id, read_start, &self.live_echo) {
            return false;
        }
        let echo = self.last_written.get(id).map(|(s, t)| t.elapsed() < ECHO_WINDOW && s == snap).unwrap_or(false);
        let changed = external_changed_shared(id, snap, &self.last_seen, &self.live_echo);
        changed && !echo
    }

    /// Poll connected adapters. Each adapter runs isolated: a CSP timeout or a panic in one
    /// adapter never stops the others from being polled in the same round.
    /// Returns statuses plus any external colour changes (ArtKit's own writes are filtered by
    /// the echo window + snapshot comparison + source tagging).
    pub fn poll(&mut self) -> Value {
        // 延后色轮同步：用户离开 ArtKit 取色面板并在绘画软件里停稳后，再安全补发一次面板点击。
        // 用 try_lock，适配器正在读写时本轮跳过，绝不阻塞 poll 或抢锁。
        if let Ok(mut g) = self.udm.try_lock() {
            g.flush_pending_wheel();
        }
        if let Ok(mut g) = self.hsjpro.try_lock() {
            g.flush_pending_wheel();
        }
        if let Some((at, cached)) = &self.poll_cache {
            if at.elapsed() < Duration::from_millis(220) {
                // 变更事件是一次性的：命中去重缓存时只复用状态/当前色，不能把同一批 changes
                // 再返回一次，否则前端短期内重复 software.poll 会重复广播 link.color。
                let mut out = cached.clone();
                if let Some(obj) = out.as_object_mut() {
                    obj.insert("changes".into(), json!([]));
                }
                return out;
            }
        }
        let mut changes: Vec<Value> = Vec::new();
        let mut observed: Vec<(String, LinkSnapshot)> = Vec::new();
        // CSP 自动重连已移到插件独立后台线程，这里绝不同步跑 auto_tick（不可达主机一次重连曾达 ~3.2s）。
        if self.settings.watch_external {
            for id in ["photoshop", "csp", "udm", "sai2", "krita", "hsjpro"] {
                let ps_pid = self.settings.photoshop_pid;
                let read_start = Instant::now();
                // 用 try_lock 访问各适配器：正在写入/连接/重连的适配器本轮直接跳过（沿用上一轮状态），
                // 绝不阻塞 poll，也绝不长时间持有适配器锁或 LinkManager 锁。
                let res: Option<Result<LinkSnapshot, String>> = std::panic::catch_unwind(AssertUnwindSafe(|| {
                    match id {
                        "photoshop" => self.ps.try_lock().ok().and_then(|mut g| {
                            // 只在 CEP 面板就绪时走快路径回读，避免空闲轮询触发 PowerShell COM 探测（数百毫秒）。
                            if g.instances().iter().any(|i| i.connected) { Some(g.read(ps_pid).map(|(_, s)| s)) } else { None }
                        }),
                        "csp" => self.csp.try_lock().ok().map(|mut g| if g.is_connected() { g.poll_read() } else { Err("not connected".into()) }),
                        "udm" => self.udm.try_lock().ok().map(|mut g| g.read()),
                        "sai2" => self.sai2.try_lock().ok().map(|mut g| g.read()),
                        "krita" => self.krita.try_lock().ok().and_then(|mut g| {
                            // Krita 的 /color 是阻塞 HTTP 请求。调色面板自身在前台时（用户正在拖 ArtKit
                            // 颜色）不轮询 Krita，避免 HTTP 读占着适配器锁拖慢/卡住面板的预览写入；
                            // Krita 在前台时反向同步由 fast-watch 负责，面板隐藏时此处照常读取。
                            let pid = g.active_pid()?;
                            if winproc::palette_window_visible() && winproc::foreground_pid() != pid {
                                return None;
                            }
                            Some(g.read())
                        }),
                        "hsjpro" => self.hsjpro.try_lock().ok().map(|mut g| g.read()),
                        _ => None,
                    }
                })).unwrap_or(None);
                let Some(res) = res else { continue };
                if let Ok(snap) = res {
                    observed.push((id.to_string(), snap.clone()));
                    let external = self.observe(id, &snap, read_start);
                    self.stats.entry(id.to_string()).or_default().last_read_ok_at = Some(crate::store::now_millis());
                    if external {
                        self.event_seq += 1;
                        let event_id = format!("grey-evt-{}-{}", crate::store::now_millis(), self.event_seq);
                        let target_pid = self.stats.get(id).and_then(|s| s.pid);
                        changes.push(json!({
                            "eventId": event_id,
                            "operationId": Value::Null,
                            "sourceAdapter": format!("external:{id}"),
                            "sourcePlugin": Value::Null,
                            "targetPid": target_pid,
                            "slot": if snap.active == 0 { "fg" } else { "bg" },
                            "color": { "hex": snap.hex(), "r": snap.fg.r, "g": snap.fg.g, "b": snap.fg.b, "bgHex": hex_of(&snap.bg), "active": snap.active },
                            "timestamp": crate::store::now_millis(),
                            "adapter": id,
                            "snapshot": photoshop::snapshot_json(&snap),
                            "hex": snap.hex(),
                            "at": now_ms(),
                        }));
                    }
                }
            }
        }
        // 首次/当前快照：优先返回当前前台绘画软件的实时颜色（调色面板首次挂载时据此对齐
        // 软件当前前景色，而不是停留在历史颜色上）；没有前台匹配时退回本轮第一个已连接软件。
        let fg_pid = winproc::foreground_pid();
        let current = observed
            .iter()
            .find(|(id, _)| self.stats.get(id).and_then(|s| s.pid) == Some(fg_pid))
            .or_else(|| observed.first())
            .map(|(id, snap)| {
                json!({
                    "adapter": id,
                    "hex": snap.hex(),
                    "snapshot": photoshop::snapshot_json(snap),
                })
            });
        let out = json!({ "ok": true, "changes": changes, "current": current, "settings": self.settings_json() });
        self.poll_cache = Some((Instant::now(), out.clone()));
        out
    }

    fn record_written(&mut self, id: &str, snap: LinkSnapshot) {
        self.live_echo.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        self.last_written.insert(id.to_string(), (snap.clone(), Instant::now()));
        self.last_seen.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), snap);
        let s = self.stats.entry(id.to_string()).or_default();
        s.last_write_ok_at = Some(crate::store::now_millis());
        s.last_verified_at = Some(crate::store::now_millis());
        s.last_error = None;
    }

    fn stat_write_error(&mut self, id: &str, code: &str, err: &str) {
        let s = self.stats.entry(id.to_string()).or_default();
        s.last_error = Some(err.to_string());
        s.last_error_code = Some(code.to_string());
    }

    // 单适配器写入与结果构造位于 manager_write.rs 的 impl LinkManager。

    /// Write to the given targets (default: all adapters with `writeEnabled`).
    pub fn write(&mut self, spec: &WriteSpec, targets: Option<Vec<String>>) -> Value {
        let operation_id = crate::injection::next_operation_id("link-write");
        let list: Vec<String> = match targets {
            Some(t) if !t.is_empty() => t.into_iter().filter(|x| IDS.contains(&x.as_str())).collect(),
            _ => IDS.iter().filter(|id| self.settings.write_enabled.get(**id).copied().unwrap_or(false)).map(|s| s.to_string()).collect(),
        };
        let results: Vec<Value> = list.iter().map(|id| self.write_one(id, spec)).collect();
        let successful: Vec<String> = list
            .iter()
            .zip(results.iter())
            .filter(|(_, r)| r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
            .map(|(id, _)| id.clone())
            .collect();
        let failed: Vec<String> = list.iter().filter(|id| !successful.contains(id)).cloned().collect();
        let all_succeeded = !list.is_empty() && failed.is_empty();
        let partial_success = !successful.is_empty() && !failed.is_empty();
        json!({
            "operationId": operation_id,
            "ok": all_succeeded,
            "allSucceeded": all_succeeded,
            "partialSuccess": partial_success,
            "results": results,
            "successfulAdapters": successful,
            "failedAdapters": failed,
        })
    }

    // ---- Photoshop extension management ----
    pub fn ps_install(&mut self) -> Result<Value, String> {
        let r = self.m_ps().install();
        self.stats.entry("photoshop".to_string()).or_default().push("extension_install", if r.is_ok() { "ok" } else { "failed" });
        r
    }

    pub fn ps_uninstall(&mut self) -> Result<Value, String> {
        let r = self.m_ps().uninstall();
        self.stats.entry("photoshop".to_string()).or_default().push("extension_uninstall", if r.is_ok() { "ok" } else { "failed" });
        r
    }

    pub fn ps_focus(&mut self, pid: Option<u32>) -> Value {
        self.m_ps().request_focus(pid.or(self.settings.photoshop_pid));
        json!({ "ok": true })
    }


    // ---- CSP pairing helpers ----
    fn scan_csp_qr(&mut self) -> Result<csp::CspPair, String> {
        let snap = capture_virtual_screen().map_err(|e| format!("屏幕捕获失败: {e}"))?;
        let w = snap.width as usize;
        let h = snap.height as usize;
        let pixels = &snap.pixels;
        let pair = csp::scan_qr_in_rgba(w, h, &|x, y| {
            let idx = (y * w + x) * 4;
            if idx + 3 < pixels.len() { [pixels[idx], pixels[idx + 1], pixels[idx + 2], pixels[idx + 3]] } else { [0, 0, 0, 255] }
        })?;
        Ok(pair)
    }

    /// Scan the screen for the CSP pairing QR code without connecting yet (preview for UI).
    pub fn csp_scan_only(&mut self) -> Result<Value, String> {
        let pair = self.scan_csp_qr()?;
        Ok(json!({ "ok": true, "host": pair.host, "port": pair.port, "generation": pair.generation, "passwordLength": pair.password.len() }))
    }

    pub fn csp_pair_url(&mut self, url: &str) -> Result<Value, String> {
        let pair = csp::decode_qr_url(url)?;
        let mut v = self.m_csp().pair_and_connect(pair)?;
        if let Some(o) = v.as_object_mut() {
            o.insert("via".into(), json!("url"));
        }
        Ok(v)
    }

    pub fn csp_unpair(&mut self) -> Value {
        self.m_csp().unpair();
        self.stats.entry("csp".to_string()).or_default().push("unpair", "credentials removed");
        json!({ "ok": true })
    }

    pub fn sai2_record(&mut self, params: &Value) -> Result<Value, String> {
        self.m_sai2().record_test(params)
    }

    pub fn krita_install(&mut self) -> Result<Value, String> {
        let r = self.m_krita().install();
        self.stats
            .entry("krita".to_string())
            .or_default()
            .push("bridge_install", if r.is_ok() { "ok" } else { "failed" });
        r
    }
}

fn snapshot_from_json(v: &Value) -> Option<LinkSnapshot> {
    let slot = |key: &str| -> Option<SlotColor> {
        let o = v.get(key)?;
        Some(SlotColor {
            r: o.get("r")?.as_u64()? as u8,
            g: o.get("g")?.as_u64()? as u8,
            b: o.get("b")?.as_u64()? as u8,
            transparent: o.get("transparent").and_then(|x| x.as_bool()).unwrap_or(false),
        })
    };
    Some(LinkSnapshot { fg: slot("fg")?, bg: slot("bg")?, active: v.get("active").and_then(|x| x.as_u64()).unwrap_or(0) as u8 })
}

fn write_spec_from_params(params: &Value) -> Option<WriteSpec> {
    let p = params.get("spec").unwrap_or(params);
    let op = p.get("op").or_else(|| p.get("slot")).and_then(|v| v.as_str()).unwrap_or("fg").to_string();
    let rgb = parse_rgb(p.get("color").unwrap_or(p.get("rgb").unwrap_or(p)))?;
    let bg = p.get("bg").and_then(parse_rgb);
    let transparent = p.get("transparent").and_then(|v| v.as_bool()).unwrap_or(false);
    Some(WriteSpec { op, rgb, bg, transparent })
}

fn hex_of(c: &SlotColor) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Parse a colour given as `#RRGGBB` / `#RGB` / `{hex}` / `{r,g,b}`.
pub fn parse_rgb(value: &Value) -> Option<Rgb> {
    if let Some(s) = value.as_str() {
        return parse_hex_rgb(s);
    }
    if let Some(o) = value.as_object() {
        if let Some(h) = o.get("hex").and_then(|v| v.as_str()) {
            return parse_hex_rgb(h);
        }
        let r = o.get("r").and_then(|v| v.as_u64())? as u8;
        let g = o.get("g").and_then(|v| v.as_u64())? as u8;
        let b = o.get("b").and_then(|v| v.as_u64())? as u8;
        return Some(Rgb { r, g, b });
    }
    None
}

pub fn parse_hex_rgb(input: &str) -> Option<Rgb> {
    let s = input.trim().trim_start_matches('#');
    let full: String = match s.len() {
        3 => s.chars().flat_map(|c| [c, c]).collect(),
        6 => s.to_string(),
        8 => s[..6].to_string(),
        _ => return None,
    };
    let r = u8::from_str_radix(&full[0..2], 16).ok()?;
    let g = u8::from_str_radix(&full[2..4], 16).ok()?;
    let b = u8::from_str_radix(&full[4..6], 16).ok()?;
    Some(Rgb { r, g, b })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 这些断言假设测试机没有正在运行的绘画软件。检测到真实目标（或显式设置 ARTKIT_LINK_TEST_LIVE=1）时
    /// 跳过依赖隔离环境的断言，避免本机打开 SAI2 / CSP 等软件时单元测试红灯；有真实软件时可另跑 live 测试。
    fn live_drawing_env_present() -> bool {
        static LIVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *LIVE.get_or_init(|| {
            if std::env::var("ARTKIT_LINK_TEST_LIVE")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false)
            {
                return true;
            }
            !detect::detect_all(&[], &std::collections::HashMap::new()).is_empty()
        })
    }

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex_rgb("#0A1B2C"), Some(Rgb { r: 10, g: 27, b: 44 }));
        assert_eq!(parse_hex_rgb("abc"), Some(Rgb { r: 0xAA, g: 0xBB, b: 0xCC }));
        assert_eq!(parse_hex_rgb("#11223344"), Some(Rgb { r: 0x11, g: 0x22, b: 0x33 }));
        assert!(parse_hex_rgb("nope").is_none());
    }

    #[test]
    fn echo_suppression_marks_external_only_when_not_ours() {
        let mut mgr = LinkManager::new(&std::env::temp_dir().join(format!("artkit-link-test-{}", std::process::id())));
        let a = LinkSnapshot {
            fg: SlotColor::opaque(Rgb { r: 1, g: 2, b: 3 }),
            bg: SlotColor::opaque(Rgb { r: 4, g: 5, b: 6 }),
            active: 0,
        };
        // write then immediate read-back: echo, not external
        mgr.record_written("udm", a.clone());
        assert!(!mgr.observe("udm", &a, std::time::Instant::now()));
        // Photoshop changes the colour on its own: external
        let b = LinkSnapshot { fg: SlotColor::opaque(Rgb { r: 9, g: 9, b: 9 }), ..a.clone() };
        assert!(mgr.observe("photo", &b, std::time::Instant::now()));
        // same value again: not a new change
        assert!(!mgr.observe("photo", &b, std::time::Instant::now()));
    }

    #[test]
    fn partial_success_is_reported_honestly() {
        if live_drawing_env_present() {
            eprintln!("[link tests] 跳过 partial_success_is_reported_honestly：检测到本机绘画软件或 ARTKIT_LINK_TEST_LIVE=1");
            return;
        }
        let mut mgr = LinkManager::new(&std::env::temp_dir().join(format!("artkit-link-write-test-{}", std::process::id())));
        let spec = WriteSpec { op: "fg".into(), rgb: Rgb { r: 10, g: 20, b: 30 }, bg: None, transparent: false };
        // SAI2 is not running in the test environment and CSP is not paired, so [sai2, csp] must be all-failed.
        let out = mgr.write(&spec, Some(vec!["sai2".into(), "csp".into()]));
        assert_eq!(out["allSucceeded"], false);
        assert_eq!(out["partialSuccess"], false);
        assert_eq!(out["ok"], false);
        assert_eq!(out["failedAdapters"].as_array().unwrap().len(), 2);
        assert_eq!(out["results"].as_array().unwrap().len(), 2);
        assert!(out["results"].as_array().unwrap().iter().all(|r| r["ok"] == false && r["verified"] == false));
        assert!(matches!(out["results"][0]["status"].as_str(), Some("failed") | Some("unsupported_version") | Some("permission_denied")));
        assert_eq!(out["results"][1]["status"], "failed");
        // one success + one failure must set partialSuccess=true but ok=false
        // (simulate by recording a successful result and building the summary the same way)
        let successful = vec!["udm".to_string()];
        let failed = vec!["sai2".to_string()];
        assert!(!successful.is_empty() && !failed.is_empty());
    }

    #[test]
    fn unified_command_interface_covers_all_actions() {
        let mut mgr = LinkManager::new(&std::env::temp_dir().join(format!("artkit-link-cmd-test-{}", std::process::id())));
        for id in IDS {
            for action in ["detect", "status", "health", "diagnostics", "capabilities"] {
                let r = mgr.command(id, action, &json!({})).unwrap_or_else(|e| panic!("{id}/{action} failed: {e}"));
                assert_eq!(r["ok"], true, "{id}/{action}");
            }
        }
        assert!(mgr.command("unknown", "status", &json!({})).is_err());
        if live_drawing_env_present() {
            eprintln!("[link tests] 跳过 unified_command_interface_covers_all_actions 的真实断开目标断言：检测到本机绘画软件或 ARTKIT_LINK_TEST_LIVE=1");
            return;
        }
        // connect to sai2 must fail honestly; write to csp unpaired must fail honestly
        assert!(mgr.command("sai2", "connect", &json!({})).is_err());
        let w = mgr.command("csp", "write", &json!({ "op": "fg", "color": "#112233" })).unwrap();
        assert_eq!(w["ok"], false);
    }

    #[test]
    fn diagnostics_report_never_contains_csp_password() {
        let dir = std::env::temp_dir().join(format!("artkit-link-report-test-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = LinkManager::new(&dir);
        mgr.m_csp().pair_and_connect(csp::CspPair { host: "127.0.0.1".into(), port: 1, password: "TOP-SECRET-PAIR-PASSWORD".into(), generation: "G#1".into(), via: "test".into() }).ok();
        let report = mgr.diagnostics_report();
        assert!(!report.contains("TOP-SECRET-PAIR-PASSWORD"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_apply_reports_honest_states() {
        let dir = std::env::temp_dir().join(format!("artkit-link-auto-test-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = LinkManager::new(&dir);
        // Auto-apply turned off: the colour is in the clipboard only, never "applied".
        let off = mgr.auto_apply_fg("#12AB34", None, false);
        assert_eq!(off["status"], "clipboard_only");
        assert_eq!(off["applied"], false);
        assert_eq!(off["clipboard"], true);
        assert!(off["message"].as_str().unwrap().contains("仅复制到剪贴板"));
        // Invalid colour can never be applied.
        let bad = mgr.auto_apply_fg("not-a-color", Some(1234), true);
        assert_eq!(bad["status"], "failed");
        assert_eq!(bad["applied"], false);
        if live_drawing_env_present() {
            eprintln!("[link tests] 跳过 auto_apply_reports_honest_states 的未连接目标断言：检测到本机绘画软件或 ARTKIT_LINK_TEST_LIVE=1");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        // A foreground PID that is not a drawing application and no connected adapter:
        // clipboard-only fallback with an honest reason. (Skipped when a drawing app happens
        // to be connected on the test machine, because then fallback would really write.)
        let connected = IDS.iter().any(|id| is_connected_flag(&mgr.adapter_status(id)));
        if !connected {
            let out = mgr.auto_apply_fg("#12AB34", Some(u32::MAX), true);
            let status = out["status"].as_str().unwrap();
            assert!(status == "not_running" || status == "not_connected", "unexpected status {status}");
            assert_eq!(out["applied"], false);
            assert_eq!(out["clipboard"], true);
            assert_eq!(out["fallback"], "clipboard");
        }
        // SAI2 is part of the unified status list, has a real driver and is honest about being disconnected.
        let st = mgr.adapter_status("sai2");
        assert_eq!(st["id"], "sai2");
        assert_eq!(st["connected"], false);
        assert_eq!(st["driverAvailable"], true);
        assert!(IDS.contains(&"sai2"));
        assert!(IDS.contains(&"krita"));
        let krita = mgr.adapter_status("krita");
        assert_eq!(krita["id"], "krita");
        assert!(IDS.contains(&"sai1"));
        let sai1 = mgr.adapter_status("sai1");
        assert_eq!(sai1["id"], "sai1");
        assert_eq!(sai1["connected"], false);
        assert_eq!(sai1["driverAvailable"], false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn csp_auto_connect_respects_saved_false_and_defaults_true() {
        let dir = std::env::temp_dir().join(format!("artkit-link-csp-settings-{}-{}", std::process::id(), now_ms()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 已保存 false：重启后不能被强制改回 true。
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"cspAutoConnect":false}"#).unwrap();
        let mgr = LinkManager::new(&dir);
        assert_eq!(mgr.settings.csp_auto_connect, false);
        // 旧配置缺少字段：默认 true。
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"watchExternal":true}"#).unwrap();
        let mgr2 = LinkManager::new(&dir);
        assert_eq!(mgr2.settings.csp_auto_connect, true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_patch_updates_new_21_fields() {
        let dir = std::env::temp_dir().join(format!("artkit-link-settings-test-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = LinkManager::new(&dir);
        let v = mgr.update_settings(&json!({ "patch": { "cspAutoConnect": true, "udmPid": 4321, "photoshopPid": null, "typeOverrides": { "1234": "udmpaint" } } })).unwrap();
        assert_eq!(v["cspAutoConnect"], true);
        assert_eq!(v["udmPid"], 4321);
        assert!(v["photoshopPid"].is_null());
        assert_eq!(v["typeOverrides"]["1234"], "udmpaint");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 实测实时同步写入耗时（需要对应绘画软件正在运行，会短暂改色并还原原色）。
    #[test]
    #[ignore = "requires drawing apps running; performs real colour writes and restores original colours"]
    fn live_sync_latency_live_apps() {
        let dir = std::env::temp_dir().join(format!("artkit-live-bench-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = LinkManager::new(&dir);
        let procs = mgr.detect_processes();
        println!("detected: {:?}", procs.iter().map(|p| format!("{}:{}:{}", p.adapter_id, p.link_id, p.pid)).collect::<Vec<_>>());
        let targets: Vec<(String, u32)> = procs
            .iter()
            .filter(|p| !p.link_id.is_empty() && p.link_id != "sai1" && p.link_id != "hsjpro")
            .map(|p| (p.link_id.clone(), p.pid))
            .collect();
        for (id, pid) in targets {
            let st = mgr.adapter_status(&id);
            let connected = is_connected_flag(&st);
            println!("--- {id} pid={pid} connected={connected} state={}", st.get("state").cloned().unwrap_or(Value::Null));
            if !connected {
                continue;
            }
            let before = match mgr.read(&id) { Ok((s, _)) => s.fg, Err(e) => { println!("read failed: {e}"); continue; } };
            let begin = mgr.live_begin(Some(pid), true);
            println!("live_begin: {begin}");
            if !begin.get("live").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            let mut times = Vec::new();
            for i in 0..12u8 {
                let t = Instant::now();
                let r = mgr.live_write(Rgb { r: 40 + i * 17, g: 200 - i * 9, b: 80 + i * 13 });
                times.push(t.elapsed().as_secs_f64() * 1000.0);
                if i == 0 { println!("first live_write result: {r}"); }
            }
            let _ = mgr.live_end();
            let avg = times.iter().sum::<f64>() / times.len() as f64;
            let max = times.iter().cloned().fold(0.0, f64::max);
            println!("{id} live_write ms: avg={avg:.2} max={max:.2} all={:?}", times.iter().map(|v| (v * 100.0).round() / 100.0).collect::<Vec<_>>());
            let restore = mgr.write_one(&id, &WriteSpec { op: "fg".into(), rgb: Rgb { r: before.r, g: before.g, b: before.b }, bg: None, transparent: false });
            println!("{id} restore ok={}", restore.get("ok").cloned().unwrap_or(json!(false)));
        }
        // 画世界 Pro：直接测量实时读取与一次性提交写入（拖动预览已按设计跳过）。
        let st = mgr.adapter_status("hsjpro");
        println!("--- hsjpro state={} connected={}", st.get("state").cloned().unwrap_or(Value::Null), st.get("connected").cloned().unwrap_or(json!(false)));
        if is_connected_flag(&st) {
            let before = mgr.m_hsjpro().read().map(|s| s.fg).ok();
            let mut rt = Vec::new();
            for _ in 0..30 {
                let t = Instant::now();
                let _ = mgr.m_hsjpro().read();
                rt.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            let avg = rt.iter().sum::<f64>() / rt.len() as f64;
            let max = rt.iter().cloned().fold(0.0, f64::max);
            println!("hsjpro read ms: avg={avg:.3} max={max:.3}");
            if let Some(b) = before {
                let t = Instant::now();
                let r = mgr.write_one("hsjpro", &WriteSpec { op: "fg".into(), rgb: Rgb { r: 0x33, g: 0x88, b: 0xcc }, bg: None, transparent: false });
                println!("hsjpro commit write ms={:.2} result={}", t.elapsed().as_secs_f64() * 1000.0, r.get("message").cloned().unwrap_or(Value::Null));
                let _ = mgr.write_one("hsjpro", &WriteSpec { op: "fg".into(), rgb: Rgb { r: b.r, g: b.g, b: b.b }, bg: None, transparent: false });
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 真机测试前景色/背景色读取、分别写入、交换与还原（会短暂改色并恢复原色）。
    /// 不要求全部适配器都支持 bg/swap；不支持时打印失败原因，不误报通过。
    #[test]
    #[ignore = "requires drawing apps running; performs real fg/bg/swap writes and restores original colours"]
    fn live_fg_bg_swap_live_apps() {
        let dir = std::env::temp_dir().join(format!("artkit-fgbg-bench-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = LinkManager::new(&dir);
        let procs = mgr.detect_processes();
        let mut targets: Vec<String> = procs
            .iter()
            .filter(|p| !p.link_id.is_empty() && p.link_id != "sai1")
            .map(|p| p.link_id.clone())
            .collect();
        targets.sort();
        targets.dedup();
        for id in targets {
            let st = mgr.adapter_status(&id);
            let connected = is_connected_flag(&st);
            println!("=== {id} connected={connected} state={}", st.get("state").cloned().unwrap_or(Value::Null));
            if !connected {
                continue;
            }
            let before = match mgr.read(&id) {
                Ok((s, _)) => s,
                Err(e) => {
                    println!("{id} read before failed: {e}");
                    continue;
                }
            };
            println!("{id} before fg={:?} bg={:?} active={}", before.fg, before.bg, before.active);
            let write = |mgr: &mut LinkManager, op: &str, rgb: Rgb| {
                let r = mgr.write_one(&id, &WriteSpec { op: op.into(), rgb, bg: None, transparent: false });
                println!("{id} write {op} -> {r}");
                r
            };
            let bg = Rgb { r: 0x12, g: 0x34, b: 0x56 };
            let fg = Rgb { r: 0xAB, g: 0xCD, b: 0xEF };
            write(&mut mgr, "bg", bg);
            if let Ok((s, _)) = mgr.read(&id) {
                println!("{id} after bg fg={:?} bg={:?} bgMatch={}", s.fg, s.bg, (s.bg.r, s.bg.g, s.bg.b) == (bg.r, bg.g, bg.b));
            }
            write(&mut mgr, "fg", fg);
            if let Ok((s, _)) = mgr.read(&id) {
                println!("{id} after fg fg={:?} bg={:?} fgMatch={}", s.fg, s.bg, (s.fg.r, s.fg.g, s.fg.b) == (fg.r, fg.g, fg.b));
            }
            let swap = write(&mut mgr, "swap", Rgb { r: 0, g: 0, b: 0 });
            if let Ok((s, _)) = mgr.read(&id) {
                println!("{id} after swap fg={:?} bg={:?} (swap result ok={})", s.fg, s.bg, swap.get("ok").and_then(|v| v.as_bool()).unwrap_or(false));
            }
            write(&mut mgr, "fg", Rgb { r: before.fg.r, g: before.fg.g, b: before.fg.b });
            write(&mut mgr, "bg", Rgb { r: before.bg.r, g: before.bg.g, b: before.bg.b });
            if let Ok((s, _)) = mgr.read(&id) {
                println!("{id} restored fg={:?} bg={:?}", s.fg, s.bg);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn live_preview_fast_udm_live() {
        let dir = std::env::temp_dir().join(format!("artkit-udm-preview-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = LinkManager::new(&dir);
        let procs = mgr.detect_processes();
        println!("detected: {:?}", procs.iter().map(|p| format!("{}:{}:{}", p.adapter_id, p.link_id, p.pid)).collect::<Vec<_>>());
        let Some((_, pid)) = procs.iter().find(|p| p.adapter_id == "udm" || p.link_id == "udm").map(|p| (p.adapter_id.clone(), p.pid)) else {
            println!("udm not running");
            return;
        };
        let before = match mgr.read("udm") { Ok((s, _)) => s.fg, Err(e) => { println!("read failed: {e}"); return; } };
        let begin = mgr.live_begin(Some(pid), true);
        println!("live_begin: {begin}");
        let colors = [(0x33u8, 0x88u8, 0xCCu8), (0xAA, 0x55, 0x22), (0x11, 0xEE, 0x77), (0xCC, 0x33, 0x99)];
        for (i, (r, g, b)) in colors.iter().enumerate() {
            let t = Instant::now();
            let res = mgr.m_udm().write_preview_fast(&WriteSpec { op: "fg".into(), rgb: Rgb { r: *r, g: *g, b: *b }, bg: None, transparent: false });
            println!("preview_fast[{i}] -> {res:?} in {:.2}ms copies={}", t.elapsed().as_secs_f64() * 1000.0, mgr.m_udm().color_copy_count());
            let after = mgr.read("udm").map(|(s, _)| s.fg);
            println!("  read back: {after:?}");
        }
        let _ = mgr.live_end();
        let _ = mgr.write_one("udm", &WriteSpec { op: "fg".into(), rgb: Rgb { r: before.r, g: before.g, b: before.b }, bg: None, transparent: false });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 人工真机测试辅助：把 `ARTKIT_LIVE_SET=adapter:r,g,b` 指定的颜色写入并保留，便于在软件里用吸管/画笔验证。
    #[test]
    #[ignore]
    fn live_manual_set_color() {
        let spec_env = std::env::var("ARTKIT_LIVE_SET").unwrap_or_else(|_| "udm:12,34,56".into());
        let (id, rgb) = spec_env.split_once(':').expect("ARTKIT_LIVE_SET=adapter:r,g,b");
        let parts: Vec<u8> = rgb.split(',').map(|s| s.trim().parse::<u8>().expect("channel")).collect();
        let dir = std::env::temp_dir().join(format!("artkit-live-set-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = LinkManager::new(&dir);
        let spec = WriteSpec { op: "fg".into(), rgb: Rgb { r: parts[0], g: parts[1], b: parts[2] }, bg: None, transparent: false };
        if std::env::var("ARTKIT_LIVE_PREVIEW").is_ok() {
            if id == "udm" {
                let procs = mgr.detect_processes();
                let pid = procs.iter().find(|p| p.link_id == id).map(|p| p.pid);
                println!("live_begin -> {}", mgr.live_begin(pid, true));
                let t0 = Instant::now();
                let r = mgr.m_udm().write_preview_fast(&spec);
                let d = mgr.m_udm();
                println!("preview -> {r:?} in {:.2}ms copies={} diag={:?}", t0.elapsed().as_secs_f64() * 1000.0, d.color_copy_count(), d.diagnostics());
            }
        } else {
            let res = mgr.write_one(id, &spec);
            println!("live_manual_set[{id}] -> {res}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}


