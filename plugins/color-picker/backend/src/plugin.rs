//! RPC surface + message-bus handler of the simplified Color Picker plugin.
//!
//! 极简取色器只暴露日常会用到的能力：
//! - `picker.begin / probe / commit / cancel`：真实屏幕抓取 + 单像素采样（放大镜像素块）
//! - `history.list / delete / clear`：最近取色记录（最多保留 10 条）
//! - `software.* / inject.*`：保留的 Photoshop / CSP / 优动漫 / SAI2 底层联动适配器；
//!   取色确认后由 `LinkManager::auto_apply_fg` 自动写入当前绘画软件前景色并回读校验
//! - `favorites.* / folders.* / favcolors.* / data.export / data.import`：旧数据兼容与备份
//!
//! 色相环、多格式调色面板、配色算法、渐变色板、图片提色、批量/质量/设计规范等
//! 工作台功能已从插件中移除；`palette_io / gradient / recommend / tokens / quality /
//! batch / extract / colorx / ops / settings` 等模块与前端入口一并清理。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use artkit_color_engine::{parse_hex, ColorInfo, CopyFormat};
use artkit_plugin_api::guest::{ok_json, parse_params, Emit};
use artkit_plugin_api::protocol::RpcError;
use artkit_plugin_api::EVENT_COMM_MESSAGE;
use artkit_screen_capture::{capture_region, capture_virtual_screen, list_monitors, MonitorInfo, Snapshot};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::bridge::{ColorData, PrefsStore};
use crate::injection::{InjectionResult, Injector};
use crate::library::FavoritePatch;
use crate::link::{parse_rgb, LinkManager, Rgb, WriteSpec};
use crate::live::LiveEngine;
use crate::color_lane::ColorLane;
use crate::store::{now_millis, BackupFile, ColorStore};

/// Half-size of the pixel patch returned by `picker.probe` (7 → 15×15 pixels).
pub const PATCH_RADIUS: i32 = 7;

/// 最近取色记录最多保留 10 条。
pub const MAX_RECENT: u32 = 10;

#[derive(Debug, Clone)]
struct RuntimeSettings {
    history_limit: u32,
    auto_save_history: bool,
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self { history_limit: MAX_RECENT, auto_save_history: true }
    }
}

pub struct PickerPlugin {
    store: Mutex<ColorStore>,
    data_dir: PathBuf,
    snapshot: Mutex<Option<Snapshot>>,
    settings: Mutex<RuntimeSettings>,
    prefs: PrefsStore,
    injector: Injector,
    /// Deep software links (Photoshop / CSP / UDM / SAI2 / Krita) — see `link/mod.rs`.
    link: Arc<Mutex<LinkManager>>,
    color_lane: ColorLane,
    live: LiveCtl,
    last_comm: Mutex<Option<Value>>,
    last_received: Mutex<Option<ColorData>>,
    started_at: Instant,
    version: String,
}

/// 实时同步控制：token 过滤陈旧颜色，真正的单槽队列/每适配器线程/统计在 `live.rs`。
struct LiveCtl {
    engine: LiveEngine,
    /// 当前可接收颜色投递的会话 token；0 表示没有实时预览。
    current: Arc<AtomicU64>,
    /// 单调递增的会话编号（避免停止后复用旧编号导致陈旧颜色被误接收）。
    next_token: AtomicU64,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PreviewBeginParams {
    foreground_pid: Option<u32>,
    auto_apply: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ConfigureParams {
    history_limit: Option<u32>,
    auto_save_history: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ProbeParams {
    x: i32,
    y: i32,
    /// 高精度 epoch 毫秒（与前端 performance.timeOrigin + performance.now() 对齐）。
    event_ms: Option<f64>,
    /// 前端调用 invoke 之前的高精度时间戳，用于拆分鼠标事件→RPC 发出与 RPC 往返。
    rpc_sent_ms: Option<f64>,
    /// 是否在同一次采样中投递实时预览；默认 true（合并 picker.probe + picker.preview）。
    preview: Option<bool>,
    /// 宿主已将遮罩排除出屏幕捕获时，每次采样都从当前屏幕实时抓取。
    live_capture: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitParams {
    x: i32,
    y: i32,
    #[serde(default)]
    format: Option<String>,
    #[serde(default = "default_true")]
    save_history: bool,
    #[serde(default)]
    live_capture: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct HistoryListParams {
    query: String,
    only_favorite: bool,
    limit: u32,
    offset: u32,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct FolderIdParams {
    folder_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdParams {
    id: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NameParams {
    name: String,
    #[serde(default)]
    #[allow(dead_code)]
    note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameParams {
    id: i64,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToggleFavoriteParams {
    hex: String,
    #[serde(default)]
    folder_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddFavoriteParams {
    #[serde(default)]
    folder_id: Option<i64>,
    hex: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    tags: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct FavoritesListParams {
    folder_id: Option<i64>,
    query: String,
    category: String,
    tag: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateFavoriteParams {
    id: i64,
    #[serde(default)]
    patch: FavoritePatch,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ExportParams {
    path: String,
    scope: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportParams {
    path: String,
    #[serde(default)]
    replace: bool,
}

fn parse_color<T: serde::de::DeserializeOwned + Default>(params: Value) -> Result<T, RpcError> {
    if params.is_null() {
        Ok(T::default())
    } else {
        parse_params::<T>(params)
    }
}

fn parse_hex_or_err(input: &str) -> Result<(u8, u8, u8, u8), RpcError> {
    parse_hex(input).ok_or_else(|| RpcError::invalid_params(format!("无法解析颜色值 “{input}”，请输入 #RRGGBB")))
}

fn parse_copy_format(s: &str) -> CopyFormat {
    match s {
        "rgb" => CopyFormat::Rgb,
        "rgba" => CopyFormat::Rgba,
        "hsl" => CopyFormat::Hsl,
        "hsv" => CopyFormat::Hsv,
        "cmyk" => CopyFormat::Cmyk,
        _ => CopyFormat::Hex,
    }
}

/// Builds a `ColorInfo` from an RPC `color` argument: either `"#RRGGBB"` or
/// `{ hex }` / `{ r, g, b }`.
fn color_from_param(v: &Value) -> Result<ColorInfo, RpcError> {
    let (hex, rgb) = match v {
        Value::String(s) => (Some(s.clone()), None),
        Value::Object(o) => (
            o.get("hex").and_then(|x| x.as_str()).map(|s| s.to_string()),
            match (
                o.get("r").and_then(|x| x.as_u64()),
                o.get("g").and_then(|x| x.as_u64()),
                o.get("b").and_then(|x| x.as_u64()),
            ) {
                (Some(r), Some(g), Some(b)) => Some((r as u8, g as u8, b as u8)),
                _ => None,
            },
        ),
        _ => (None, None),
    };
    if let Some(h) = hex {
        let (r, g, b, a) = parse_hex_or_err(&h)?;
        return Ok(ColorInfo::from_rgba(r, g, b, a));
    }
    if let Some((r, g, b)) = rgb {
        return Ok(ColorInfo::from_rgba(r, g, b, 255));
    }
    Err(RpcError::invalid_params("缺少颜色参数（hex 或 r/g/b）"))
}

impl PickerPlugin {
    pub fn new(data_dir: &PathBuf) -> Result<Self, String> {
        let store = ColorStore::open(data_dir).map_err(|e| {
            // The error already carries context from the store; keep it readable.
            e
        })?;
        // 兼容旧数据：历史只保留最近的 MAX_RECENT 条（若旧库中有更多，截断到最新 10 条）。
        let _ = store.trim_history(MAX_RECENT);
        let link = Arc::new(Mutex::new(LinkManager::new(data_dir)));
        let (adapter_handles, live_echo, seen) = {
            let g = link.lock().unwrap_or_else(|e| e.into_inner());
            (g.adapter_handles(), g.live_echo(), g.seen_handle())
        };
        let engine = LiveEngine::new(adapter_handles, live_echo, seen);
        let color_lane = ColorLane::new(&link);
        Ok(Self {
            store: Mutex::new(store),
            data_dir: data_dir.clone(),
            snapshot: Mutex::new(None),
            settings: Mutex::new(RuntimeSettings::default()),
            prefs: PrefsStore::open(data_dir),
            injector: Injector::new(data_dir),
            link,
            color_lane,
            live: LiveCtl { engine, current: Arc::new(AtomicU64::new(0)), next_token: AtomicU64::new(0) },
            last_comm: Mutex::new(None),
            last_received: Mutex::new(None),
            started_at: Instant::now(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        })
    }

    fn store(&self) -> std::sync::MutexGuard<'_, ColorStore> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn history_limit(&self) -> u32 {
        self.settings.lock().unwrap_or_else(|e| e.into_inner()).history_limit
    }

    pub fn handle(&self, method: &str, params: Value, emit: &Emit<'_>) -> Result<Value, RpcError> {
        match method {
            "lifecycle.activate" => self.on_activate(),
            "lifecycle.configure" => self.on_configure(params),
            "lifecycle.deactivate" => {
                self.live_stop_with(true);
                *self.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                Ok(json!({ "ok": true }))
            }
            "lifecycle.health" => {
                let stats = self.store().stats().map_err(RpcError::internal)?;
                ok_json(&json!({
                    "ok": true,
                    "plugin": "com.artkit.color-picker",
                    "version": self.version,
                    "uptimeMs": self.started_at.elapsed().as_millis() as u64,
                    "dataDir": self.data_dir.to_string_lossy(),
                    "historyCount": stats.history_count,
                    "historyLimit": self.history_limit(),
                }))
            }
            // ---- screen capture / picking（真实屏幕像素 + 放大镜像素块）----
            "picker.begin" => self.picker_begin(),
            "picker.probe" => self.picker_probe(params),
            "picker.commit" => self.picker_commit_and_maybe_push(params),
            "picker.cancel" => {
                // 用户取消：停止实时写入，并把已经预览写入的软件前景色恢复为取色前原色。
                self.live_stop_with(true);
                *self.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                Ok(json!({ "ok": true }))
            }
            // ---- 取色遮罩移动时的实时同步（后台线程写色，不阻塞 probe）----
            "picker.preview.begin" => self.picker_preview_begin(params),
            "picker.preview" => self.picker_preview(params),
            "picker.preview.end" => {
                self.live_stop_with(true);
                Ok(json!({ "ok": true }))
            }
            // 实时同步分阶段耗时 / 各适配器统计（平均、P50、P95、最大、覆盖次数、失败次数）
            "picker.live.stats" => ok_json(&self.live.engine.metrics_json()),
            "picker.live.reset" => {
                self.live.engine.reset_metrics();
                Ok(json!({ "ok": true }))
            }
            "picker.live.active" => ok_json(&json!({ "ok": true, "active": self.live.engine.active() })),
            // ---- history（最近取色记录，最多 10 条）----
            "history.list" => self.history_list(params),
            "history.add" => self.history_add(params),
            "history.delete" => {
                let p: IdParams = parse_params(params)?;
                let removed = self.store().delete_history(p.id).map_err(RpcError::internal)?;
                Ok(json!({ "ok": true, "removed": removed }))
            }
            "history.clear" => {
                let n = self.store().clear_history().map_err(RpcError::internal)?;
                Ok(json!({ "ok": true, "removed": n }))
            }
            // ---- legacy data APIs (kept for old data compatibility / backups) ----
            "favorite.toggle" => self.favorite_toggle(params),
            "favorites.list" => self.favorites_list(params),
            "favorites.add" => self.favorites_add(params),
            "favorites.update" => {
                let p: UpdateFavoriteParams = parse_params(params)?;
                let updated = self.store().update_favorite(p.id, p.patch).map_err(RpcError::invalid_params)?;
                ok_json(&updated)
            }
            "folders.list" => {
                let folders = self.store().list_folders().map_err(RpcError::internal)?;
                ok_json(&folders)
            }
            "folders.create" => {
                let p: NameParams = parse_params(params)?;
                let folder = self.store().create_folder(&p.name).map_err(RpcError::invalid_params)?;
                ok_json(&folder)
            }
            "folders.rename" => {
                let p: RenameParams = parse_params(params)?;
                let folder = self.store().rename_folder(p.id, &p.name).map_err(RpcError::invalid_params)?;
                ok_json(&folder)
            }
            "folders.delete" => {
                let p: IdParams = parse_params(params)?;
                self.store().delete_folder(p.id).map_err(RpcError::invalid_params)?;
                Ok(json!({ "ok": true }))
            }
            "favcolors.list" => {
                let p: FolderIdParams = parse_color(params)?;
                let colors = self.store().list_favorite_colors(p.folder_id).map_err(RpcError::internal)?;
                ok_json(&colors)
            }
            "favcolors.add" => {
                let p: AddFavoriteParams = parse_params(params)?;
                let (r, g, b, a) = parse_hex_or_err(&p.hex)?;
                let hex = format!("#{:02X}{:02X}{:02X}", r, g, b);
                let fid = match p.folder_id {
                    Some(f) => f,
                    None => self.store().default_folder_id().map_err(RpcError::internal)?,
                };
                let color = self.store().add_favorite_color(fid, r, g, b, a, &hex).map_err(RpcError::invalid_params)?;
                if !(p.name.is_empty() && p.note.is_empty() && p.category.is_empty() && p.tags.is_empty()) {
                    let updated = self
                        .store()
                        .update_favorite(
                            color.id,
                            FavoritePatch {
                                hex: None,
                                name: Some(p.name),
                                note: Some(p.note),
                                category: Some(p.category),
                                tags: Some(p.tags),
                            },
                        )
                        .map_err(RpcError::internal)?;
                    return ok_json(&updated);
                }
                ok_json(&color)
            }
            "favcolors.remove" => {
                let p: IdParams = parse_params(params)?;
                let removed = self.store().remove_favorite_color(p.id).map_err(RpcError::internal)?;
                Ok(json!({ "ok": true, "removed": removed }))
            }
            "favorites.reorder" => {
                let ids: Vec<i64> = params.get("ids").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default();
                let items = self.store().favorites_reorder(&ids).map_err(RpcError::invalid_params)?;
                ok_json(&items)
            }
            // ---- color injection (retained adapters) ----
            "inject.targets" => ok_json(&self.injector.detect()),
            "inject.settings.get" => ok_json(&self.injector.settings()),
            "inject.settings.set" => {
                let incoming = params.get("settings").cloned().unwrap_or(params);
                let saved = self.injector.update_settings(incoming).map_err(RpcError::invalid_params)?;
                ok_json(&saved)
            }
            "inject.test" => {
                let tid = params.get("targetId").and_then(|v| v.as_str()).unwrap_or("");
                ok_json(&self.injector.test(tid))
            }
            "inject.log" => ok_json(&self.injector.log()),
            "inject.apply" => self.inject_apply(params, emit),
            // ---- software links (deep colour sync with drawing apps; UI 只保留最简状态与发送) ----
            "software.safety.status" => ok_json(&crate::safety::global().status_json()),
            "software.safety.reset" => {
                let adapter = params.get("adapter").and_then(|v| v.as_str());
                ok_json(&crate::safety::global().reset(adapter))
            }
            "software.status" => ok_json(&self.link().statuses()),
            "software.poll" => self.software_poll(emit),
            "software.settings" => ok_json(&self.link().settings_json()),
            "software.settings.set" => self.software_result(|m| m.update_settings(&params)),
            "software.connect" => self.software_result(|m| {
                let id = params.get("adapter").and_then(|v| v.as_str()).unwrap_or("");
                m.connect(id, &params)
            }),
            "software.disconnect" => self.software_result(|m| {
                let id = params.get("adapter").and_then(|v| v.as_str()).unwrap_or("");
                m.disconnect(id)
            }),
            "software.read" => {
                let id = params.get("adapter").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let res = self.link().read(&id);
                match res {
                    Ok((snap, snap_json)) => {
                        // 只读查询，不广播 link.color：外部改色统一由 poll / fast-watch 检测并去重，
                        // 否则诊断性读取会把软件当前色（包括 ArtKit 自己刚写入的颜色）当作外部变更回写面板。
                        ok_json(&json!({ "ok": true, "adapter": id, "snapshot": snap_json, "hex": snap.hex() }))
                    }
                    Err(e) => Err(RpcError::not_ready(e)),
                }
            }
            "software.write" => self.software_write(params, emit),
            "software.diagnostics" => ok_json(&self.link().diagnostics()),
            "software.command" => {
                let adapter = params.get("adapter").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let action = params.get("action").and_then(|v| v.as_str()).unwrap_or("status").to_string();
                self.software_result(|m| m.command(&adapter, &action, &params))
            }
            "software.detect" => ok_json(&json!({ "ok": true, "processes": self.link().detect_processes() })),
            "software.health" => {
                let adapter = params.get("adapter").and_then(|v| v.as_str()).unwrap_or("").to_string();
                self.software_result(|m| m.command(&adapter, "health", &params))
            }
            "software.diagnostics.report" => ok_json(&json!({ "ok": true, "report": self.link().diagnostics_report() })),
            "software.diagnostics.export" => {
                let report = self.link().diagnostics_report();
                let Some(path) = params.get("path").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) else {
                    return ok_json(&json!({ "ok": false, "error": "缺少导出路径" }));
                };
                match std::fs::write(path, report.as_bytes()) {
                    Ok(_) => ok_json(&json!({ "ok": true, "path": path, "bytes": report.len() })),
                    Err(e) => ok_json(&json!({ "ok": false, "error": format!("写入失败: {e}") })),
                }
            }
            "software.diagnostics.clear" => {
                self.link().clear_diagnostics();
                ok_json(&json!({ "ok": true }))
            }
            "software.history" => {
                let diag = self.link().diagnostics();
                ok_json(&json!({ "ok": true, "stats": diag.get("stats").cloned().unwrap_or(Value::Null) }))
            }
            "software.ps.install" => self.software_result(|m| m.ps_install()),
            "software.ps.uninstall" => self.software_result(|m| m.ps_uninstall()),
            "software.ps.focus" => {
                let pid = params.get("pid").and_then(|v| v.as_u64()).map(|n| n as u32);
                ok_json(&self.link().ps_focus(pid))
            }
            "software.csp.scan" => self.software_result(|m| m.csp_scan_only()),
            "software.csp.pairUrl" => self.software_result(|m| {
                let url = params.get("url").and_then(|v| v.as_str()).unwrap_or("");
                m.csp_pair_url(url)
            }),
            "software.csp.unpair" => {
                ok_json(&self.link().csp_unpair())
            }
            "software.sai2.record" => self.software_result(|m| m.sai2_record(&params)),
            "software.krita.install" => self.software_result(|m| m.krita_install()),
            "prefs.get" => ok_json(&self.prefs.get()),
            "prefs.set" => ok_json(&self.prefs.update(params.get("patch").unwrap_or(&params))),
            "link.status" => {
                let last = self.last_received.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let comm = self.last_comm.lock().unwrap_or_else(|e| e.into_inner()).clone();
                ok_json(&json!({ "lastReceived": last, "lastComm": comm, "prefs": self.prefs.get() }))
            }
            // ---- stats / data compatibility ----
            "stats.overview" => {
                let stats = self.store().stats().map_err(RpcError::internal)?;
                ok_json(&stats)
            }
            "data.export" => self.data_export(params),
            "data.import" => self.data_import(params),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn on_activate(&self) -> Result<Value, RpcError> {
        let stats = self.store().stats().map_err(RpcError::internal)?;
        Ok(json!({
            "ok": true,
            "plugin": "com.artkit.color-picker",
            "version": self.version,
            "apiVersion": artkit_plugin_api::SUPPORTED_API_VERSION,
            "historyCount": stats.history_count,
            "historyLimit": self.history_limit(),
        }))
    }

    fn on_configure(&self, params: Value) -> Result<Value, RpcError> {
        let p: ConfigureParams = parse_color(params)?;
        let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(limit) = p.history_limit {
            // 极简版固定只保留最近 10 条。
            s.history_limit = limit.clamp(1, MAX_RECENT);
            self.store().trim_history(s.history_limit).map_err(RpcError::internal)?;
        }
        if let Some(auto) = p.auto_save_history {
            s.auto_save_history = auto;
        }
        Ok(json!({ "ok": true, "historyLimit": s.history_limit, "autoSaveHistory": s.auto_save_history }))
    }

    /// 同步停止实时同步：先让引擎丢弃未发送颜色并等待各适配器线程退出，
    /// 再恢复 LinkManager 的临时路由，保证后续最终确认写入不与旧实时写入竞争。
    /// `restore` 为 true 时（用户取消取色）额外把绘画软件前景色恢复为取色前的原色。
    fn live_stop_with(&self, restore: bool) {
        self.live.current.store(0, Ordering::SeqCst);
        self.live.engine.stop();
        // Read AFTER stop() joins workers: an in-flight write that was running when cancel
        // arrived may have completed and changed the software colour, so it still needs restore.
        let wrote = self.live.engine.wrote_any();
        let mut g = self.link.lock().unwrap_or_else(|e| e.into_inner());
        if restore && wrote {
            let out = g.live_cancel();
            let restored = out.get("restored").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let failures: Vec<String> = restored
                .iter()
                .filter(|r| r.get("verified").and_then(|v| v.as_bool()).unwrap_or(false) != true)
                .map(|r| format!("{}:{}", r.get("id").and_then(|v| v.as_str()).unwrap_or("?"), r.get("status").and_then(|v| v.as_str()).unwrap_or("failed")))
                .collect();
            if !failures.is_empty() {
                eprintln!("[color-picker] live cancel restore incomplete: {}", failures.join(", "));
            }
        } else {
            let _ = g.live_end();
        }
    }

    fn live_stop(&self) {
        self.live_stop_with(false);
    }

    fn picker_preview_begin(&self, params: Value) -> Result<Value, RpcError> {
        let p: PreviewBeginParams = parse_color(params)?;
        self.live_stop();
        let setting_on = self.link.lock().unwrap_or_else(|e| e.into_inner()).settings.auto_push_on_pick;
        let enabled = setting_on && p.auto_apply.unwrap_or(true);
        let token = self.live.next_token.fetch_add(1, Ordering::SeqCst) + 1;
        if !enabled {
            return Ok(json!({ "ok": true, "token": token, "enabled": false, "live": false, "targets": [], "names": [], "reason": "disabled" }));
        }
        let out = {
            let mut g = self.link.lock().unwrap_or_else(|e| e.into_inner());
            g.live_begin(p.foreground_pid, true)
        };
        let mut targets: Vec<(String, Option<u32>)> = Vec::new();
        if out.get("live").and_then(|v| v.as_bool()).unwrap_or(false) {
            if let Some(entries) = out.get("targetEntries").and_then(|v| v.as_array()) {
                for entry in entries {
                    if let Some(arr) = entry.as_array() {
                        let id = arr.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let pid = arr.get(1).and_then(|v| v.as_u64()).map(|n| n as u32);
                        if !id.is_empty() {
                            targets.push((id, pid));
                        }
                    }
                }
            }
        }
        let live = !targets.is_empty();
        self.live.current.store(if live { token } else { 0 }, Ordering::SeqCst);
        self.live.engine.start(token, targets);
        let mut out = out;
        if let Some(o) = out.as_object_mut() {
            o.insert("token".into(), json!(token));
            o.insert("enabled".into(), json!(enabled));
            o.insert("live".into(), json!(live));
        }
        Ok(out)
    }

    /// 兼容旧调用：单独采样并把颜色投递到单槽最新值队列（不再触发第二次采样/RPC）。
    fn picker_preview(&self, params: Value) -> Result<Value, RpcError> {
        let p: ProbeParams = parse_params(params)?;
        let t0 = Instant::now();
        let entry_epoch = crate::live::epoch_ms_f64();
        let live = p.live_capture.unwrap_or(false);
        let live_px = if live {
            capture_region(p.x, p.y, 1, 1).ok().and_then(|r| r.pixel(p.x, p.y))
        } else {
            None
        };
        let px = match live_px {
            Some(px) => px,
            None => {
                let guard = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                let Some(snapshot) = guard.as_ref() else {
                    return Err(RpcError::not_ready("取色会话尚未开始"));
                };
                snapshot.pixel(p.x, p.y).ok_or_else(|| RpcError::invalid_params("采样坐标超出屏幕范围"))?
            }
        };
        let rgb = Rgb { r: px[0], g: px[1], b: px[2] };
        let hex = format!("#{:02X}{:02X}{:02X}", px[0], px[1], px[2]);
        let token = self.live.current.load(Ordering::SeqCst);
        let queued = token != 0 && self.live.engine.submit(token, rgb, p.event_ms.unwrap_or(0.0), t0, entry_epoch);
        Ok(json!({ "ok": true, "hex": hex, "rgb": [px[0], px[1], px[2]], "queued": queued }))
    }
    fn picker_begin(&self) -> Result<Value, RpcError> {
        self.live_stop();
        let snapshot = capture_virtual_screen().map_err(|e| RpcError::internal(e.to_string()))?;
        let (x, y, width, height) = snapshot.bounds();
        let monitors: Vec<MonitorInfo> = list_monitors().unwrap_or_else(|_| {
            vec![MonitorInfo {
                device: "\\\\.\\VIRTUAL".into(),
                name: "DISPLAY".into(),
                x,
                y,
                width,
                height,
                work_x: x,
                work_y: y,
                work_width: width,
                work_height: height,
                dpi: 96,
                scale_factor: 1.0,
                is_primary: true,
            }]
        });
        *self.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = Some(snapshot);
        Ok(json!({
            "virtual": { "x": x, "y": y, "width": width, "height": height },
            "monitors": monitors,
            "patchRadius": PATCH_RADIUS,
        }))
    }

    /// 一次采样同时返回放大镜像素块并投递实时预览（合并旧的 probe + preview 两次 RPC）。
    fn picker_probe(&self, params: Value) -> Result<Value, RpcError> {
        let p: ProbeParams = parse_params(params)?;
        let t0 = Instant::now();
        let entry_epoch = crate::live::epoch_ms_f64();
        let live = p.live_capture.unwrap_or(false);
        let live_sample = if live {
            let side = (PATCH_RADIUS * 2 + 1) as u32;
            capture_region(p.x - PATCH_RADIUS, p.y - PATCH_RADIUS, side, side).ok().and_then(|region| {
                let px = region.pixel(p.x, p.y)?;
                let patch = region.patch(p.x, p.y, PATCH_RADIUS);
                let rgb = Rgb { r: px[0], g: px[1], b: px[2] };
                let hex = format!("#{:02X}{:02X}{:02X}", px[0], px[1], px[2]);
                Some((px, patch, rgb, hex))
            })
        } else {
            None
        };
        let (px, patch, rgb, hex) = match live_sample {
            Some(sample) => sample,
            None => {
                let guard = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                let Some(snapshot) = guard.as_ref() else {
                    return Err(RpcError::not_ready("取色会话尚未开始"));
                };
                let px = snapshot.pixel(p.x, p.y).ok_or_else(|| RpcError::invalid_params("采样坐标超出屏幕范围"))?;
                let patch = snapshot.patch(p.x, p.y, PATCH_RADIUS);
                let rgb = Rgb { r: px[0], g: px[1], b: px[2] };
                let hex = format!("#{:02X}{:02X}{:02X}", px[0], px[1], px[2]);
                (px, patch, rgb, hex)
            }
        };
        let sample_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let t_enqueue = Instant::now();
        let token = self.live.current.load(Ordering::SeqCst);
        let want_preview = p.preview.unwrap_or(true);
        let event_ms = p.event_ms.unwrap_or(0.0);
        let rpc_sent_ms = p.rpc_sent_ms.unwrap_or(event_ms);
        let queued = want_preview && token != 0 && self.live.engine.submit(token, rgb, event_ms, t0, entry_epoch);
        let enqueue_ms = t_enqueue.elapsed().as_secs_f64() * 1000.0;
        self.live.engine.record_probe(sample_ms, enqueue_ms);
        let mouse_to_rpc = if event_ms > 0.0 { (rpc_sent_ms - event_ms).max(0.0) } else { 0.0 };
        let rpc_transit = if rpc_sent_ms > 0.0 { (entry_epoch - rpc_sent_ms).max(0.0) } else { 0.0 };
        let mouse_to_sample_start = if event_ms > 0.0 { (entry_epoch - event_ms).max(0.0) } else { 0.0 };
        let rpc_return_ms = t0.elapsed().as_secs_f64() * 1000.0;
        Ok(json!({
            "x": p.x,
            "y": p.y,
            "rgba": [px[0], px[1], px[2], px[3]],
            "hex": hex,
            "grid": patch,
            "sampleRadius": 0,
            "sampleSize": 1,
            "queued": queued,
            "probeStages": {
                "eventMs": (event_ms * 1000.0).round() / 1000.0,
                "mouseToRpcMs": (mouse_to_rpc * 1000.0).round() / 1000.0,
                "rpcTransitMs": (rpc_transit * 1000.0).round() / 1000.0,
                "mouseToSampleStartMs": (mouse_to_sample_start * 1000.0).round() / 1000.0,
                "sampleMs": (sample_ms * 1000.0).round() / 1000.0,
                "enqueueMs": (enqueue_ms * 1000.0).round() / 1000.0,
                "rpcReturnMs": (rpc_return_ms * 1000.0).round() / 1000.0
            },
        }))
    }

    /// `picker.commit` + auto-apply: the freshly picked colour is written to the foreground
    /// colour of the current drawing application (the window that was foreground before the
    /// picker opened, `foregroundPid`), falling back to the connected drawing application
    /// when picking started from ArtKit itself. The structured outcome is returned as
    /// `autoApply` (`applied` / `not_running` /
    /// `not_connected` / `failed` / `clipboard_only`); a clipboard copy is never reported as an applied colour.
    /// `clipboard_only`); a clipboard copy is never reported as an applied colour.
    fn picker_commit_and_maybe_push(&self, params: Value) -> Result<Value, RpcError> {
        let t_commit = Instant::now();
        // 先同步停止实时同步（等待各适配器线程退出），最终写入不会与旧实时颜色竞争/被覆盖。
        self.live_stop();
        let fg_pid = params.get("foregroundPid").and_then(|v| v.as_u64()).map(|n| n as u32);
        let auto_opt = params.get("autoApply").and_then(|v| v.as_bool());
        let event_ms = params.get("eventMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let mut out = self.picker_commit(params)?;
        let hex = out.get("color").and_then(|c| c.get("hex")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let setting_on = self.link().settings.auto_push_on_pick;
        let enabled = setting_on && auto_opt.unwrap_or(true);
        let t_apply = Instant::now();
        let apply = {
            let mut g = self.link();
            g.auto_apply_fg(&hex, fg_pid, enabled)
        };
        let apply_ms = t_apply.elapsed().as_secs_f64() * 1000.0;
        // 最终确认分阶段统计：写入耗时、回读耗时（适配器结果中的 readbackMs）、鼠标→确认总耗时。
        if let Some(results) = apply.get("results").and_then(|v| v.as_array()) {
            let total_ms = if event_ms > 0.0 { (crate::live::epoch_ms_f64() - event_ms).max(0.0) } else { apply_ms };
            for r in results {
                let id = r.get("adapterId").or_else(|| r.get("id")).and_then(|v| v.as_str()).unwrap_or("");
                if id.is_empty() {
                    continue;
                }
                let verified = r.get("verified").and_then(|v| v.as_bool()).unwrap_or(false);
                let write_ms = r.get("writeMs").and_then(|v| v.as_f64()).unwrap_or(apply_ms);
                let readback_ms = r.get("readbackMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
                self.live.engine.record_final(id, write_ms, readback_ms, total_ms, verified);
            }
        }
        let commit_ms = t_commit.elapsed().as_secs_f64() * 1000.0;
        if let Some(o) = out.as_object_mut() {
            o.insert("autoApply".into(), apply);
            // commitMs 覆盖整个 picker.commit（停实时线程 + 消费快照 + 写历史/复制 + 应用）；
            // applyMs 仅覆盖适配器最终写入/回读阶段。
            o.insert("commitMs".into(), json!((commit_ms * 1000.0).round() / 1000.0));
            o.insert("applyMs".into(), json!((apply_ms * 1000.0).round() / 1000.0));
        }
        Ok(out)
    }
    fn picker_commit(&self, params: Value) -> Result<Value, RpcError> {
        let p: CommitParams = parse_params(params)?;
        // Consume the snapshot in every path so a finished session never leaks.
        let snapshot = self.snapshot.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some(snapshot) = snapshot else {
            return Err(RpcError::not_ready("取色会话尚未开始"));
        };
        let live_px = if p.live_capture {
            capture_region(p.x, p.y, 1, 1).ok().and_then(|r| r.pixel(p.x, p.y))
        } else {
            None
        };
        let px = match live_px {
            Some(px) => px,
            None => snapshot.pixel(p.x, p.y).ok_or_else(|| RpcError::invalid_params("采样坐标超出屏幕范围"))?,
        };
        let color = ColorInfo::from_rgba(px[0], px[1], px[2], 255);
        let format = p.format.as_deref().map(parse_copy_format).unwrap_or_default();
        let formatted = color.format(format);

        let (limit, auto_save) = {
            let s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            (s.history_limit, s.auto_save_history)
        };
        let mut entry = None;
        if p.save_history && auto_save {
            let created_at = now_millis();
            let saved = self
                .store()
                .add_history_full(color.r, color.g, color.b, color.a, &color.hex, created_at, limit.min(MAX_RECENT), "screen", "", "")
                .map_err(RpcError::internal)?;
            entry = Some(saved);
        }
        let favorite = self.store().is_favorite(&color.hex).unwrap_or(false);
        let color_data = ColorData::from_info(&color, "screen", "", "");
        ok_json(&json!({
            "color": color,
            "colorData": color_data,
            "formatted": formatted,
            "entry": entry,
            "saved": p.save_history && auto_save,
            "favorite": favorite,
        }))
    }

    fn history_list(&self, params: Value) -> Result<Value, RpcError> {
        let p: HistoryListParams = parse_color(params)?;
        let query = p.query.trim().trim_start_matches('#').to_uppercase();
        let limit = if p.limit == 0 { MAX_RECENT } else { p.limit.min(1000) };
        let (entries, total) = self.store().list_history(&query, p.only_favorite, limit, p.offset).map_err(RpcError::internal)?;
        ok_json(&json!({ "entries": entries, "total": total, "limit": limit, "offset": p.offset }))
    }

    /// `history.add`：把调色面板当前颜色（或外部传入颜色）写入最近记录。
    /// params: `{ color?: "#RRGGBB" | {r,g,b}, hex?: "#RRGGBB", source?: string }`
    fn history_add(&self, params: Value) -> Result<Value, RpcError> {
        let color_val = params
            .get("color")
            .filter(|v| !v.is_null())
            .or_else(|| params.get("hex").filter(|v| !v.is_null()))
            .ok_or_else(|| RpcError::invalid_params("缺少颜色参数 color / hex"))?;
        let color = color_from_param(color_val)?;
        let limit = self.history_limit().min(MAX_RECENT);
        let source = params.get("source").and_then(|v| v.as_str()).unwrap_or("palette");
        let entry = self
            .store()
            .add_history_full(color.r, color.g, color.b, color.a, &color.hex, now_millis(), limit, source, "", "")
            .map_err(RpcError::internal)?;
        ok_json(&json!({ "entry": entry, "color": color, "hex": color.hex }))
    }

    fn favorite_toggle(&self, params: Value) -> Result<Value, RpcError> {
        let p: ToggleFavoriteParams = parse_params(params)?;
        let (r, g, b, a) = parse_hex_or_err(&p.hex)?;
        let hex = format!("#{:02X}{:02X}{:02X}", r, g, b);
        let (favorited, folder_id) = self
            .store()
            .toggle_favorite(&hex, r, g, b, a, p.folder_id)
            .map_err(RpcError::invalid_params)?;
        Ok(json!({ "favorited": favorited, "hex": hex, "folderId": folder_id }))
    }

    fn favorites_list(&self, params: Value) -> Result<Value, RpcError> {
        let p: FavoritesListParams = parse_color(params)?;
        let items = self
            .store()
            .list_favorite_colors_filtered(p.folder_id, &p.query, &p.category, &p.tag)
            .map_err(RpcError::internal)?;
        let categories = self.store().favorite_categories().map_err(RpcError::internal)?;
        ok_json(&json!({ "items": items, "total": items.len(), "categories": categories }))
    }

    fn favorites_add(&self, params: Value) -> Result<Value, RpcError> {
        let p: AddFavoriteParams = parse_params(params)?;
        let (r, g, b, a) = parse_hex_or_err(&p.hex)?;
        let hex = format!("#{:02X}{:02X}{:02X}", r, g, b);
        let fid = match p.folder_id {
            Some(f) => f,
            None => self.store().default_folder_id().map_err(RpcError::internal)?,
        };
        let color = self.store().add_favorite_color(fid, r, g, b, a, &hex).map_err(RpcError::invalid_params)?;
        let updated = self
            .store()
            .update_favorite(
                color.id,
                FavoritePatch {
                    hex: None,
                    name: Some(p.name),
                    note: Some(p.note),
                    category: Some(p.category),
                    tags: Some(p.tags),
                },
            )
            .map_err(RpcError::internal)?;
        ok_json(&updated)
    }

    fn link(&self) -> std::sync::MutexGuard<'_, LinkManager> {
        self.link.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn software_result<F: FnOnce(&mut LinkManager) -> Result<Value, String>>(&self, f: F) -> Result<Value, RpcError> {
        let mut guard = self.link();
        match f(&mut guard) { Ok(v) => ok_json(&v), Err(e) => Err(RpcError::not_ready(e)) }
    }

    fn software_poll(&self, emit: &Emit<'_>) -> Result<Value, RpcError> {
        // 先刷新一次适配器 PID（statuses_fast 会更新 stats.pid），poll 才能按当前前台进程
        // 选中对应绘画软件的实时快照作为 current 返回。
        let statuses = self.link().statuses_fast();
        let out = self.link().poll();
        if let Some(changes) = out.get("changes").and_then(|v| v.as_array()) {
            for ch in changes {
                let _ = emit("link.color", ch.clone());
            }
        }
        ok_json(&json!({
            "ok": true,
            "changes": out.get("changes").cloned().unwrap_or(json!([])),
            "current": out.get("current").cloned().unwrap_or(Value::Null),
            "adapters": statuses.get("adapters").cloned().unwrap_or(json!([])),
            "settings": statuses.get("settings").cloned().unwrap_or(Value::Null),
            "processes": statuses.get("processes").cloned().unwrap_or(json!([])),
            "stats": statuses.get("stats").cloned().unwrap_or(Value::Null),
        }))
    }

    /// `software.write` params: `{ targets?: [id], color: "#RRGGBB" | {r,g,b}, slot: "fg"|"bg"|"both"|"swap", bg?: color, transparent?: bool }`
    pub fn link_handle(&self) -> Arc<Mutex<LinkManager>> {
        Arc::clone(&self.link)
    }

    fn software_write(&self, params: Value, emit: &Emit<'_>) -> Result<Value, RpcError> {
        let preview = params.get("preview").and_then(|v| v.as_bool()).unwrap_or(false);
        let out = self.color_lane.write_rpc(&params).map_err(RpcError::invalid_params)?;
        if !preview {
            let op = params.get("slot").and_then(|v| v.as_str()).unwrap_or("fg").to_string();
            let color_str = out.get("results").and_then(|r| r.get(0)).and_then(|r| r.get("color")).and_then(|c| c.as_str()).map(|s| s.to_string()).unwrap_or_else(|| {
                params.get("color").map(|c| c.to_string()).unwrap_or_default()
            });
            let _ = emit(
                "link.write",
                json!({
                    "operationId": out.get("operationId"),
                    "slot": op,
                    "color": color_str,
                    "ok": out.get("ok"),
                    "allSucceeded": out.get("allSucceeded"),
                    "partialSuccess": out.get("partialSuccess"),
                    "successfulAdapters": out.get("successfulAdapters"),
                    "failedAdapters": out.get("failedAdapters"),
                }),
            );
        }
        Ok(out)
    }

    fn dispatch_injection_events(&self, result: &InjectionResult, color: &ColorInfo, emit: &Emit<'_>) {
        let data = ColorData::from_info(color, "color-picker", "", "");
        if result.status == "copied" {
            let _ = emit(
                "comm.request",
                json!({
                    "action": "COLOR_COPIED",
                    "payload": {
                        "color": data,
                        "copied": true,
                        "applied": false,
                        "verified": false,
                        "status": result.status,
                        "mode": result.mode,
                        "targetId": result.target_id,
                        "targetName": result.target_name,
                        "operationId": result.operation_id,
                    }
                }),
            );
        }
    }

    fn inject_apply(&self, params: Value, emit: &Emit<'_>) -> Result<Value, RpcError> {
        let color_val = params.get("color").cloned().unwrap_or(Value::Null);
        let color = color_from_param(&color_val)?;
        let target_id = params.get("targetId").and_then(|v| v.as_str());
        let mode = params.get("mode").and_then(|v| v.as_str());
        let result = self.injector.apply(&color, target_id, mode);
        let value = serde_json::to_value(&result).unwrap_or(Value::Null);
        let _ = emit("color.injection", value.clone());
        self.dispatch_injection_events(&result, &color, emit);
        Ok(value)
    }

    fn data_export(&self, params: Value) -> Result<Value, RpcError> {
        let mut p: ExportParams = parse_params(params)?;
        if p.scope.is_empty() {
            p.scope = "all".into();
        }
        if p.scope != "all" && p.scope != "history" && p.scope != "favorites" {
            return Err(RpcError::invalid_params("scope 只能是 all / history / favorites"));
        }
        let backup = self.store().export_data(&p.scope).map_err(RpcError::internal)?;
        let path = PathBuf::from(&p.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| RpcError::internal(format!("无法创建导出目录：{e}")))?;
        }
        let text = serde_json::to_string_pretty(&backup).map_err(|e| RpcError::internal(e.to_string()))?;
        std::fs::write(&path, text).map_err(|e| RpcError::internal(format!("写入导出文件失败：{e}")))?;
        Ok(json!({
            "ok": true,
            "path": path.to_string_lossy(),
            "historyCount": backup.history.len(),
            "folderCount": backup.favorites.as_ref().map(|f| f.folders.len()).unwrap_or(0),
        }))
    }

    fn data_import(&self, params: Value) -> Result<Value, RpcError> {
        let p: ImportParams = parse_params(params)?;
        let text = std::fs::read_to_string(&p.path).map_err(|e| RpcError::invalid_params(format!("无法读取导入文件：{e}")))?;
        let backup: BackupFile = serde_json::from_str(&text)
            .map_err(|e| RpcError::invalid_params(format!("导入文件不是有效的 ArtKit 取色备份：{e}")))?;
        if backup.app != crate::store::BACKUP_APP {
            return Err(RpcError::invalid_params(format!("不支持的文件类型（app = “{}”）", backup.app)));
        }
        if backup.version > crate::store::BACKUP_VERSION {
            return Err(RpcError::invalid_params(format!("备份版本 {} 高于当前支持的版本", backup.version)));
        }
        let limit = self.history_limit();
        let result = self
            .store()
            .import_data(&backup, p.replace, limit, parse_hex)
            .map_err(RpcError::internal)?;
        ok_json(&result)
    }

    // ---------- host-pushed bus messages ----------

    pub fn on_event(&self, event: &str, data: Value, emit: &Emit<'_>) {
        if event != EVENT_COMM_MESSAGE {
            return;
        }
        let action = data.get("action").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let payload = data.get("payload").cloned().unwrap_or(Value::Null);
        let from = data.get("from").and_then(|v| v.as_str()).unwrap_or("").to_string();
        *self.last_comm.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(json!({ "action": action, "from": from, "at": now_millis() }));
        match action.as_str() {
            "COLOR_PICKED" | "COLOR_UPDATED" => {
                let Some(cd) = ColorData::parse(&payload) else {
                    eprintln!("[color-picker] 收到无法解析的 {action} 载荷");
                    return;
                };
                if !self.prefs.get().accept_plugin_colors {
                    let _ = emit("color.received", json!({ "skipped": true, "reason": "disabled", "color": cd }));
                    return;
                }
                let limit = self.history_limit();
                let source = if cd.source.is_empty() || cd.source == "unknown" { from.as_str() } else { cd.source.as_str() };
                let entry = match self.store().add_history_full(cd.r, cd.g, cd.b, cd.a, &cd.hex, now_millis(), limit, source, &cd.source_image, &cd.name) {
                    Ok(e) => e,
                    Err(e) => {
                        eprintln!("[color-picker] 保存接收颜色失败：{e}");
                        return;
                    }
                };
                *self.last_received.lock().unwrap_or_else(|e| e.into_inner()) = Some(ColorData {
                    source: source.to_string(),
                    ..cd.clone()
                });
                let _ = emit(
                    "color.received",
                    json!({ "action": action, "from": from, "color": cd, "entry": entry, "slot": payload.get("slot") }),
                );
            }
            "COLOR_INJECTION_REQUESTED" => {
                let color = match ColorData::parse(&payload) {
                    Some(cd) => ColorInfo::from_rgba(cd.r, cd.g, cd.b, cd.a),
                    None => {
                        eprintln!("[color-picker] COLOR_INJECTION_REQUESTED 缺少颜色");
                        return;
                    }
                };
                let target_id = payload.get("targetId").and_then(|v| v.as_str());
                let mode = payload.get("mode").and_then(|v| v.as_str());
                let result = self.injector.apply(&color, target_id, mode);
                let value = serde_json::to_value(&result).unwrap_or(Value::Null);
                let _ = emit("color.injection", value.clone());
                self.dispatch_injection_events(&result, &color, emit);
            }
            "COLOR_COPIED" => {
                let _ = emit("color.copied", json!({ "from": from, "payload": payload }));
            }
            // 极简版已移除色板 / 图片提色模块；旧版其他插件发来的消息直接忽略，不影响总线。
            other => eprintln!("[color-picker] 极简版忽略消息动作：{other}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("artkit-cp3-test-{}-{}-{}", tag, std::process::id(), now_millis()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn plugin_starts_with_ten_record_limit() {
        let dir = temp_dir("limit");
        let plugin = PickerPlugin::new(&dir).expect("init");
        assert_eq!(plugin.history_limit(), MAX_RECENT);
        // 极简版拒绝已移除的重工作台 RPC，而不是假装成功。
        let noop = |_: &str, _: Value| {};
        for removed in ["color.harmony", "color.formats", "gradient.create", "tokens.list", "image.extract", "batch.run", "quality.audit", "palettes.list", "picker.sample"] {
            assert!(plugin.handle(removed, json!({}), &noop).is_err(), "{removed} 应返回方法不存在");
        }
        assert!(plugin.handle("picker.probe", json!({"x": 1, "y": 2}), &noop).is_err(), "无会话时 probe 应报错");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_and_commit_use_exact_pixel() {
        let mut pixels = Vec::new();
        for i in 0..9u8 {
            pixels.extend_from_slice(&[i * 10, i * 20, i * 30, 255]);
        }
        let snap = Snapshot { origin_x: 100, origin_y: 200, width: 3, height: 3, pixels };
        // 物理/虚拟屏幕坐标 (101, 201) → 快照本地 (1, 1) = 第 5 个像素 (40, 80, 120)
        assert_eq!(snap.pixel(101, 201), Some([40, 80, 120, 255]));
        assert_eq!(snap.pixel(999, 999), None);
    }

    #[test]
    fn history_is_trimmed_to_ten_recent_entries() {
        let dir = temp_dir("trim");
        let plugin = PickerPlugin::new(&dir).expect("init");
        for i in 0..14u32 {
            let hex = format!("#{:02X}0000", i + 1);
            plugin.store().add_history(i as u8 + 1, 0, 0, 255, &hex, now_millis() + i as i64, 100).unwrap();
        }
        plugin.store().trim_history(MAX_RECENT).unwrap();
        let (entries, total) = plugin.store().list_history("", false, 100, 0).unwrap();
        assert_eq!(total, 10);
        assert_eq!(entries.len(), 10);
        assert_eq!(entries[0].hex, "#0E0000");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
