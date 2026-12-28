//! RPC surface of the Drawing Assistant plugin.
//!
//! Owns its boards, imported reference images (copies stored inside its own
//! private data directory — never reading another plugin's directory), the
//! saved layout of every board, single-image floating windows (`float.*`) and
//! the guide-overlay settings (`guides.*`). Receives `comm.message` events from
//! the host message bus (e.g. `OPEN_REFERENCE_IMAGE` sent by Reference Finder).
//!
//! `OPEN_REFERENCE_IMAGE` payload:
//!   { "mode": "board" | "float", "boardId"?: string, "images": [{title, author, pageUrl, dataUrl}] }
//! - `board` (default): images are added to the reference board (multi-image mode).
//! - `float`: every image becomes an independent single-image floating window.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use artkit_plugin_api::guest::{ok_json, parse_params};
use artkit_plugin_api::protocol::RpcError;
use artkit_plugin_api::EVENT_COMM_MESSAGE;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::store::{now_ms, BoardItem, FloatItem, FloatPatch, Store};

pub const PLUGIN_ID: &str = "com.artkit.drawing-assistant";

pub struct DrawingPlugin {
    root: PathBuf,
    store: Mutex<Store>,
    /// Last message accepted from the bus (diagnostics / UI hint).
    last_comm: Mutex<Option<Value>>,
    /// 辅助标记颜色：来自取色器的 COLOR_MARKER_SET / COLOR_INJECTION_COMPLETED，
    /// 持久化到插件私有目录的 marker.json，供悬浮画板显示与参考图取色对比。
    marker: Mutex<Option<Value>>,
    /// Floating window ids created by a bus message that the host still has to open.
    pending_open: Mutex<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncomingImage {
    #[serde(default)]
    title: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    page_url: String,
    data_url: String,
}

impl DrawingPlugin {
    pub fn new(data_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir.join("assets")).map_err(|e| format!("无法创建素材目录：{e}"))?;
        let store = Store::open(&data_dir.join("drawing.db"))?;
        let marker = std::fs::read_to_string(data_dir.join("marker.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(|v| v.get("hex").and_then(|h| h.as_str()).is_some());
        Ok(Self {
            root: data_dir.to_path_buf(),
            store: Mutex::new(store),
            last_comm: Mutex::new(None),
            marker: Mutex::new(marker),
            pending_open: Mutex::new(Vec::new()),
        })
    }

    fn assets_dir(&self) -> PathBuf {
        self.root.join("assets")
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn handle(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            "lifecycle.activate" => Ok(json!({ "ok": true, "plugin": PLUGIN_ID, "version": env!("CARGO_PKG_VERSION") })),
            "lifecycle.configure" => Ok(json!({ "ok": true })),
            "lifecycle.deactivate" => Ok(json!({ "ok": true })),
            "lifecycle.health" => {
                let s = self.lock();
                Ok(json!({ "ok": true, "boards": s.count("SELECT COUNT(*) FROM boards"), "items": s.count("SELECT COUNT(*) FROM items") }))
            }
            "stats.overview" => {
                let s = self.lock();
                let guides = self.get_guides_inner(&s);
                Ok(json!({
                    "boards": s.count("SELECT COUNT(*) FROM boards"),
                    "items": s.count("SELECT COUNT(*) FROM items"),
                    "floatsActive": s.count("SELECT COUNT(*) FROM floats WHERE closed_at IS NULL"),
                    "floatsClosed": s.count("SELECT COUNT(*) FROM floats WHERE closed_at IS NOT NULL"),
                    "lastBoardId": s.last_board_id(),
                    "lastComm": self.last_comm.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                    "markerColor": self.marker.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                    "guidesVisible": guides.get("visible").and_then(|v| v.as_bool()).unwrap_or(false),
                }))
            }
            // ---- 多图参考画板 ----
            "board.list" => {
                let list = self.lock().list_boards().map_err(RpcError::internal)?;
                ok_json(&json!({ "boards": list }))
            }
            "board.create" => {
                let name = params.get("name").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                let board = self.create_board(name.as_deref()).map_err(RpcError::internal)?;
                ok_json(&board)
            }
            "board.get" => {
                let id = required_str(&params, "id")?;
                let (board, mut items) = {
                    let s = self.lock();
                    let board = s.get_board(&id).map_err(RpcError::internal)?.ok_or_else(|| RpcError::invalid_params("画板不存在"))?;
                    (board, s.list_items(&id).map_err(RpcError::internal)?)
                };
                for it in &mut items {
                    it.data_url = asset_data_url(Path::new(&it.asset_path));
                }
                ok_json(&json!({ "board": board, "items": items }))
            }
            "board.update" => {
                let id = required_str(&params, "id")?;
                let patch = params.get("patch").cloned().unwrap_or(Value::Null);
                let board = self
                    .lock()
                    .update_board(
                        &id,
                        patch.get("name").and_then(|v| v.as_str()),
                        patch.get("gridMode").and_then(|v| v.as_str()),
                        patch.get("gridSize").and_then(|v| v.as_i64()),
                        patch.get("guides").and_then(|v| v.as_bool()),
                        patch.get("bgOpacity").and_then(|v| v.as_f64()),
                        patch.get("canvasW").and_then(|v| v.as_i64()),
                        patch.get("canvasH").and_then(|v| v.as_i64()),
                    )
                    .map_err(RpcError::internal)?;
                ok_json(&board)
            }
            "board.delete" => {
                let id = required_str(&params, "id")?;
                let removed = self.lock().delete_board(&id).map_err(RpcError::internal)?;
                self.drop_unused_assets(removed.iter().map(|it| it.asset_path.clone()));
                Ok(json!({ "ok": true }))
            }
            "board.addImages" => {
                let board_id = params.get("boardId").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
                let images: Vec<IncomingImage> = parse_params(
                    params.get("images").cloned().ok_or_else(|| RpcError::invalid_params("缺少 images 参数"))?,
                )?;
                let (board_id, items) = self.add_images(board_id.as_deref(), &images).map_err(RpcError::internal)?;
                ok_json(&json!({ "boardId": board_id, "items": items }))
            }
            "board.updateItem" => {
                let board_id = required_str(&params, "boardId")?;
                let item_id = required_str(&params, "itemId")?;
                let p = params.get("patch").cloned().unwrap_or(Value::Null);
                let item = self
                    .lock()
                    .update_item(
                        &board_id,
                        &item_id,
                        p.get("x").and_then(|v| v.as_f64()),
                        p.get("y").and_then(|v| v.as_f64()),
                        p.get("scale").and_then(|v| v.as_f64()),
                        p.get("rotation").and_then(|v| v.as_f64()),
                        p.get("flipH").and_then(|v| v.as_bool()),
                        p.get("flipV").and_then(|v| v.as_bool()),
                        p.get("opacity").and_then(|v| v.as_f64()),
                        p.get("z").and_then(|v| v.as_i64()),
                    )
                    .map_err(RpcError::internal)?
                    .ok_or_else(|| RpcError::invalid_params("参考图不存在"))?;
                ok_json(&item)
            }
            "board.removeItem" => {
                let board_id = required_str(&params, "boardId")?;
                let item_id = required_str(&params, "itemId")?;
                if let Some(it) = self.lock().remove_item(&board_id, &item_id).map_err(RpcError::internal)? {
                    self.drop_unused_assets([it.asset_path]);
                }
                Ok(json!({ "ok": true }))
            }
            "board.saveLayout" => {
                let id = required_str(&params, "id")?;
                let board = self.lock().update_board(&id, None, None, None, None, None, None, None).map_err(RpcError::internal)?;
                Ok(json!({ "ok": true, "savedAt": now_ms(), "board": board }))
            }
            // ---- 单图悬浮窗口 ----
            "float.open" => {
                let images: Vec<IncomingImage> = parse_params(
                    params.get("images").cloned().ok_or_else(|| RpcError::invalid_params("缺少 images 参数"))?,
                )?;
                let floats = self.add_floats(&images, true).map_err(RpcError::internal)?;
                ok_json(&json!({ "floats": floats }))
            }
            "float.list" => {
                let include_closed = params.get("includeClosed").and_then(|v| v.as_bool()).unwrap_or(false);
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(80) as u32;
                let list = self.lock().list_floats(include_closed, limit).map_err(RpcError::internal)?;
                ok_json(&json!({ "floats": list }))
            }
            "float.get" => {
                let id = required_str(&params, "id")?;
                let mut f = self
                    .lock()
                    .get_float(&id)
                    .map_err(RpcError::internal)?
                    .ok_or_else(|| RpcError::invalid_params("悬浮参考图不存在"))?;
                if !Path::new(&f.asset_path).exists() {
                    return Err(RpcError::invalid_params("悬浮参考图的图片文件已丢失，请重新添加"));
                }
                f.data_url = asset_data_url(Path::new(&f.asset_path));
                ok_json(&json!({ "float": f }))
            }
            "float.update" => {
                let id = required_str(&params, "id")?;
                let p = params.get("patch").cloned().unwrap_or(Value::Null);
                let patch = FloatPatch {
                    title: p.get("title").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                    opacity: p.get("opacity").and_then(|v| v.as_f64()),
                    scale: p.get("scale").and_then(|v| v.as_f64()),
                    rotation: p.get("rotation").and_then(|v| v.as_f64()),
                    flip_h: p.get("flipH").and_then(|v| v.as_bool()),
                    flip_v: p.get("flipV").and_then(|v| v.as_bool()),
                    locked: p.get("locked").and_then(|v| v.as_bool()),
                    always_on_top: p.get("alwaysOnTop").and_then(|v| v.as_bool()),
                    click_through: p.get("clickThrough").and_then(|v| v.as_bool()),
                    win_x: p.get("winX").and_then(|v| v.as_f64()),
                    win_y: p.get("winY").and_then(|v| v.as_f64()),
                    win_w: p.get("winW").and_then(|v| v.as_f64()),
                    win_h: p.get("winH").and_then(|v| v.as_f64()),
                };
                let f = self
                    .lock()
                    .update_float(&id, &patch)
                    .map_err(RpcError::internal)?
                    .ok_or_else(|| RpcError::invalid_params("悬浮参考图不存在"))?;
                ok_json(&f)
            }
            "float.close" => {
                let id = required_str(&params, "id")?;
                let f = self.lock().close_float(&id).map_err(RpcError::internal)?;
                self.pending_open.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| x != &id);
                ok_json(&json!({ "ok": true, "float": f }))
            }
            "float.restore" => {
                let id = required_str(&params, "id")?;
                let f = self
                    .lock()
                    .reopen_float(&id)
                    .map_err(RpcError::internal)?
                    .ok_or_else(|| RpcError::invalid_params("悬浮记录不存在"))?;
                if !Path::new(&f.asset_path).exists() {
                    return Err(RpcError::invalid_params("这张参考图的图片文件已丢失，无法恢复"));
                }
                self.pending_open.lock().unwrap_or_else(|e| e.into_inner()).push(id);
                ok_json(&f)
            }
            "float.delete" => {
                let id = required_str(&params, "id")?;
                let cur = self.lock().delete_float(&id).map_err(RpcError::internal)?;
                if let Some(f) = cur {
                    self.drop_unused_assets([f.asset_path]);
                }
                ans_ok()
            }
            "float.takePending" => {
                let ids: Vec<String> = {
                    let mut q = self.pending_open.lock().unwrap_or_else(|e| e.into_inner());
                    std::mem::take(&mut *q)
                };
                // Only report ids that are actually open records.
                let s = self.lock();
                let ids: Vec<String> = ids
                    .into_iter()
                    .filter(|id| matches!(s.get_float(id), Ok(Some(f)) if f.closed_at.is_none()))
                    .collect();
                ok_json(&json!({ "ids": ids }))
            }
            // ---- 绘画辅助线设置 ----
            "guides.get" => {
                let s = self.lock();
                let g = self.get_guides_inner(&s);
                ok_json(&json!({ "guides": g }))
            }
            "guides.set" => {
                let patch = params.get("patch").cloned().unwrap_or(params.clone());
                if !patch.is_object() {
                    return Err(RpcError::invalid_params("patch 必须是对象"));
                }
                let s = self.lock();
                let mut cur = self.get_guides_inner(&s);
                deep_merge(&mut cur, &patch);
                let text = serde_json::to_string(&cur).map_err(|e| RpcError::internal(e.to_string()))?;
                s.set_setting("guides", &text).map_err(RpcError::internal)?;
                ok_json(&json!({ "guides": cur }))
            }
            "guides.reset" => {
                let s = self.lock();
                let cur = default_guides();
                let text = serde_json::to_string(&cur).map_err(|e| RpcError::internal(e.to_string()))?;
                s.set_setting("guides", &text).map_err(RpcError::internal)?;
                ok_json(&json!({ "guides": cur }))
            }
            // ---- 辅助标记颜色（与取色器联动）----
            "marker.get" => {
                let m = self.marker.lock().unwrap_or_else(|e| e.into_inner()).clone();
                ok_json(&json!({ "color": m }))
            }
            "marker.set" => {
                let raw = params.get("color").cloned().unwrap_or_else(|| params.clone());
                let hex = raw
                    .as_str()
                    .map(|s| s.to_string())
                    .or_else(|| raw.get("hex").and_then(|v| v.as_str()).map(|s| s.to_string()))
                    .ok_or_else(|| RpcError::invalid_params("缺少颜色（hex）"))?;
                let hex = normalize_hex(&hex).ok_or_else(|| RpcError::invalid_params("颜色格式无效，应为 #RRGGBB"))?;
                let entry = json!({
                    "hex": hex,
                    "name": raw.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    "source": raw.get("source").and_then(|v| v.as_str()).unwrap_or("drawing-assistant"),
                    "at": now_ms(),
                });
                self.store_marker(Some(entry.clone()));
                ok_json(&json!({ "ok": true, "color": entry }))
            }
            "marker.clear" => {
                self.store_marker(None);
                Ok(json!({ "ok": true }))
            }
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn get_guides_inner(&self, s: &Store) -> Value {
        match s.get_setting("guides") {
            Ok(Some(text)) => {
                let mut base = default_guides();
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    if v.is_object() {
                        deep_merge(&mut base, &v);
                    }
                }
                base
            }
            _ => default_guides(),
        }
    }

    fn store_marker(&self, entry: Option<Value>) {
        *self.marker.lock().unwrap_or_else(|e| e.into_inner()) = entry.clone();
        let path = self.root.join("marker.json");
        match entry {
            Some(v) => {
                if let Ok(text) = serde_json::to_string_pretty(&v) {
                    let _ = std::fs::write(path, text);
                }
            }
            None => {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// Handles host-pushed events on stdin (see `run_stdio_plugin_with_events`).
    pub fn on_event(&self, event: &str, data: Value) {
        if event != EVENT_COMM_MESSAGE {
            return;
        }
        let action = data.get("action").and_then(|v| v.as_str()).unwrap_or("");
        let payload = data.get("payload").cloned().unwrap_or(Value::Null);
        let from = data.get("from").cloned().unwrap_or(Value::Null);
        if action == "COLOR_MARKER_SET" || action == "COLOR_INJECTION_COMPLETED" {
            // 取色器通过总线送来的颜色 → 持久化为辅助标记色（重启后仍保留）
            let raw_hex = payload
                .get("hex")
                .and_then(|v| v.as_str())
                .or_else(|| payload.get("color").and_then(|c| c.get("hex")).and_then(|v| v.as_str()))
                .or_else(|| payload.get("color").and_then(|c| c.as_str()))
                .map(|s| s.to_string());
            let Some(hex) = raw_hex.and_then(|h| normalize_hex(&h)) else {
                eprintln!("[drawing-assistant] {action} 缺少有效颜色");
                return;
            };
            let name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| payload.get("color").and_then(|c| c.get("name")).and_then(|v| v.as_str()))
                .unwrap_or("")
                .to_string();
            let source = from.as_str().filter(|s| !s.is_empty()).unwrap_or("color-picker").to_string();
            let entry = json!({
                "hex": hex,
                "name": name,
                "source": source,
                "action": action,
                "at": now_ms(),
            });
            self.store_marker(Some(entry.clone()));
            *self.last_comm.lock().unwrap_or_else(|e| e.into_inner()) = Some(json!({
                "action": action, "hex": hex, "at": now_ms(), "from": from,
            }));
            eprintln!("[drawing-assistant] 收到 {action}（来自 {}）：标记色 {hex}", source);
            return;
        }
        // v2.0 message names from Reference Finder (reference.image.send / reference.images.send /
        // reference.board.send / reference.group.send) are equivalent to the legacy OPEN_REFERENCE_IMAGE.
        let is_reference_send = matches!(
            action,
            "OPEN_REFERENCE_IMAGE" | "reference.image.send" | "reference.images.send" | "reference.board.send" | "reference.group.send"
        );
        if !is_reference_send {
            eprintln!("[drawing-assistant] 忽略未知消息动作：{action}");
            return;
        }
        let default_mode = if action == "reference.image.send" || action == "reference.images.send" { "float" } else { "board" };
        let mode = payload.get("mode").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or(default_mode);
        let images: Vec<IncomingImage> = match serde_json::from_value(payload.get("images").cloned().unwrap_or(json!([]))) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[drawing-assistant] OPEN_REFERENCE_IMAGE 参数无效：{e}");
                return;
            }
        };
        if mode == "float" {
            match self.add_floats(&images, true) {
                Ok(floats) => {
                    eprintln!(
                        "[drawing-assistant] 收到 OPEN_REFERENCE_IMAGE[float]（来自 {}）：{} 张悬浮参考图",
                        from.as_str().unwrap_or("?"),
                        floats.len()
                    );
                    *self.last_comm.lock().unwrap_or_else(|e| e.into_inner()) = Some(json!({
                        "action": action, "mode": "float", "count": floats.len(), "at": now_ms(), "from": from,
                        "ids": floats.iter().map(|f| f.id.clone()).collect::<Vec<_>>(),
                    }));
                }
                Err(e) => eprintln!("[drawing-assistant] 处理 OPEN_REFERENCE_IMAGE[float] 失败：{e}"),
            }
            return;
        }
        let board_id = payload.get("boardId").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
        match self.add_images(board_id.as_deref(), &images) {
            Ok((bid, items)) => {
                eprintln!(
                    "[drawing-assistant] 收到 OPEN_REFERENCE_IMAGE（来自 {}）：{} 张参考图 → 画板 {bid}",
                    from.as_str().unwrap_or("?"),
                    items.len()
                );
                *self.last_comm.lock().unwrap_or_else(|e| e.into_inner()) = Some(json!({
                    "action": action, "mode": "board", "boardId": bid, "count": items.len(), "at": now_ms(), "from": from,
                }));
            }
            Err(e) => eprintln!("[drawing-assistant] 处理 OPEN_REFERENCE_IMAGE 失败：{e}"),
        }
    }

    fn create_board(&self, name: Option<&str>) -> Result<crate::store::Board, String> {
        let s = self.lock();
        let n = s.count("SELECT COUNT(*) FROM boards") + 1;
        let id = format!("board-{}", now_ms());
        let name = name.map(|s| s.to_string()).unwrap_or_else(|| format!("参考画板 {n}"));
        s.create_board(&id, &name)
    }

    /// Stores image bytes under a content-addressed file name (dedupe on disk).
    fn store_asset(&self, bytes: &[u8], ext: &str) -> Result<String, String> {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(bytes);
        let digest = hex::encode(h.finalize())[..16].to_string();
        let path = self.assets_dir().join(format!("{digest}.{ext}"));
        if !path.exists() {
            std::fs::write(&path, bytes).map_err(|e| format!("保存参考图失败：{e}"))?;
        }
        Ok(path.to_string_lossy().to_string())
    }

    fn drop_unused_assets(&self, paths: impl IntoIterator<Item = String>) {
        let s = self.lock();
        let mut seen = std::collections::HashSet::new();
        for p in paths {
            if !seen.insert(p.clone()) {
                continue;
            }
            if !s.asset_in_use(&p) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    fn add_images(&self, board_id: Option<&str>, images: &[IncomingImage]) -> Result<(String, Vec<BoardItem>), String> {
        let valid: Vec<&IncomingImage> = images.iter().filter(|i| !i.data_url.trim().is_empty()).collect();
        if valid.is_empty() {
            return Err("没有可用的参考图数据".into());
        }
        // Resolve or create the target board first.
        let board_id = {
            let s = self.lock();
            match board_id {
                Some(id) if s.get_board(id)?.is_some() => id.to_string(),
                _ => {
                    if let Some(last) = s.last_board_id() {
                        last
                    } else {
                        let id = format!("board-{}", now_ms());
                        s.create_board(&id, "参考画板 1")?;
                        id
                    }
                }
            }
        };
        let mut added = Vec::new();
        for img in valid {
            let (bytes, ext) = decode_data_url(&img.data_url).map_err(|e| format!("参考图数据无效：{e}"))?;
            let asset_path = self.store_asset(&bytes, &ext)?;
            let (w, h) = image_size_from_bytes(&bytes, &ext);
            // 同一画板内按内容去重：相同图片不会重复添加。
            let (existing, x, y, z) = {
                let s = self.lock();
                let items = s.list_items(&board_id)?;
                if let Some(dup) = items.iter().find(|i| i.asset_path == asset_path) {
                    let mut dup = dup.clone();
                    dup.data_url = Some(img.data_url.clone());
                    added.push(dup);
                    continue;
                }
                let n = items.len() as f64;
                let z = items.iter().map(|i| i.z).max().unwrap_or(0) + 1;
                (false, 48.0 + (n % 6.0) * 36.0, 48.0 + (n % 6.0) * 28.0, z)
            };
            let _ = existing;
            let item = BoardItem {
                id: format!("img-{}", hash_id(&format!("{}:{}:{}", board_id, asset_path, now_ms()))),
                board_id: board_id.clone(),
                title: clean_title(&img.title),
                author: img.author.clone(),
                page_url: img.page_url.clone(),
                asset_path,
                width: w,
                height: h,
                x,
                y,
                scale: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
                opacity: 1.0,
                z,
                created_at: now_ms(),
                data_url: Some(img.data_url.clone()),
            };
            self.lock().insert_item(&item)?;
            added.push(item);
        }
        self.lock().touch_board(&board_id)?;
        Ok((board_id, added))
    }

    /// Creates (or reuses an already open) single-image floating record per image.
    fn add_floats(&self, images: &[IncomingImage], queue_open: bool) -> Result<Vec<FloatItem>, String> {
        let valid: Vec<&IncomingImage> = images.iter().filter(|i| !i.data_url.trim().is_empty()).collect();
        if valid.is_empty() {
            return Err("没有可用的参考图数据".into());
        }
        let mut out = Vec::new();
        for img in valid {
            let (bytes, ext) = decode_data_url(&img.data_url).map_err(|e| format!("参考图数据无效：{e}"))?;
            let asset_path = self.store_asset(&bytes, &ext)?;
            // 内容去重：同一张图已悬浮时直接复用其窗口。
            // 注意：先取出 Option 再进入 if let，避免 MutexGuard 临时值在整个分支内保持存活而自锁。
            let existing = self.lock().find_open_float_by_asset(&asset_path)?;
            if let Some(mut dup) = existing {
                let _ = self.lock().touch_float(&dup.id);
                dup.data_url = Some(img.data_url.clone());
                if queue_open {
                    let mut q = self.pending_open.lock().unwrap_or_else(|e| e.into_inner());
                    if !q.contains(&dup.id) {
                        q.push(dup.id.clone());
                    }
                }
                out.push(dup);
                continue;
            }
            let (w, h) = image_size_from_bytes(&bytes, &ext);
            let n = self.lock().count("SELECT COUNT(*) FROM floats WHERE closed_at IS NULL");
            let win_x = 160.0 + ((n % 8) as f64) * 42.0;
            let win_y = 140.0 + ((n % 8) as f64) * 34.0;
            let f = FloatItem {
                id: format!("f-{}", hash_id(&format!("{}:{}:{}", asset_path, now_ms(), n))),
                title: clean_title(&img.title),
                author: img.author.clone(),
                page_url: img.page_url.clone(),
                asset_path,
                width: w,
                height: h,
                opacity: 1.0,
                scale: 1.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
                locked: false,
                always_on_top: true,
                click_through: false,
                win_x: Some(win_x),
                win_y: Some(win_y),
                win_w: Some(480.0),
                win_h: Some(420.0),
                created_at: now_ms(),
                updated_at: now_ms(),
                closed_at: None,
                data_url: Some(img.data_url.clone()),
            };
            self.lock().insert_float(&f)?;
            if queue_open {
                self.pending_open.lock().unwrap_or_else(|e| e.into_inner()).push(f.id.clone());
            }
            out.push(f);
        }
        Ok(out)
    }
}

fn clean_title(t: &str) -> String {
    if t.trim().is_empty() {
        "参考图".into()
    } else {
        t.trim().chars().take(120).collect()
    }
}

fn ans_ok() -> Result<Value, RpcError> {
    Ok(json!({ "ok": true }))
}

/// Default guide-overlay configuration.
fn default_guides() -> Value {
    json!({
        "visible": false,
        "color": "#FFD666",
        "opacity": 0.55,
        "thickness": 1,
        "locked": false,
        "display": "all",
        "grid": { "enabled": false, "size": 80 },
        "thirds": { "enabled": false },
        "center": { "enabled": false },
        "diagonal": { "enabled": false },
        "golden": { "enabled": false },
        "horizontal": { "enabled": false, "pos": 0.5 },
        "vertical": { "enabled": false, "pos": 0.5 },
        "symmetry": { "enabled": false, "axis": "v" },
        "parallel": { "enabled": false, "count": 4, "angle": 0, "spacing": 120, "offset": 0 },
        "custom": { "enabled": false, "angle": 30, "offset": 0 },
        "ruler": { "enabled": false, "edges": "top" }
    })
}

/// Recursively merges `patch` into `base`; arrays and scalars replace.
fn deep_merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(slot) if slot.is_object() && v.is_object() => deep_merge(slot, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// Normalizes `#RGB` / `#RRGGBB` / `RRGGBB` into uppercase `#RRGGBB`.
fn normalize_hex(input: &str) -> Option<String> {
    let mut s = input.trim().trim_start_matches('#').to_string();
    if s.len() == 3 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        s = s.chars().flat_map(|c| [c, c]).collect();
    }
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", s.to_ascii_uppercase()))
}

fn required_str(params: &Value, key: &str) -> Result<String, RpcError> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| RpcError::invalid_params(format!("缺少 {key} 参数")))
}

fn asset_data_url(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        _ => "image/jpeg",
    };
    Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// Decodes `data:image/...;base64,....` into (bytes, extension).
fn decode_data_url(data_url: &str) -> Result<(Vec<u8>, String), String> {
    let trimmed = data_url.trim();
    let (head, b64) = trimmed.split_once(',').ok_or_else(|| "不是有效的 data URL".to_string())?;
    let ext = if head.contains("png") {
        "png"
    } else if head.contains("webp") {
        "webp"
    } else if head.contains("gif") {
        "gif"
    } else if head.contains("bmp") {
        "bmp"
    } else if head.contains("tiff") {
        "tiff"
    } else {
        "jpg"
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| format!("base64 解码失败：{e}"))?;
    Ok((bytes, ext.to_string()))
}

/// Reads image dimensions from PNG / JPEG / GIF / BMP / WebP / TIFF headers
/// (no image decoding dependency).
pub(crate) fn image_size_from_bytes(bytes: &[u8], ext: &str) -> (u32, u32) {
    if ext == "png" && bytes.len() > 24 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w, h);
    }
    if ext == "gif" && bytes.len() > 10 && &bytes[..3] == b"GIF" {
        return (u16::from_le_bytes([bytes[6], bytes[7]]) as u32, u16::from_le_bytes([bytes[8], bytes[9]]) as u32);
    }
    if ext == "bmp" && bytes.len() > 26 && &bytes[..2] == b"BM" {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        return (w, h);
    }
    if ext == "webp" && bytes.len() > 30 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        match &bytes[12..16] {
            b"VP8X" => {
                let w = 1 + (bytes[24] as u32 | (bytes[25] as u32) << 8 | (bytes[26] as u32) << 16);
                let h = 1 + (bytes[27] as u32 | (bytes[28] as u32) << 8 | (bytes[29] as u32) << 16);
                return (w, h);
            }
            b"VP8L" => {
                if bytes.len() > 25 && bytes[20] == 0x2f {
                    let b0 = bytes[21] as u32;
                    let b1 = bytes[22] as u32;
                    let b2 = bytes[23] as u32;
                    let b3 = bytes[24] as u32;
                    let w = 1 + (b0 | ((b1 & 0x3f) << 8));
                    let h = 1 + (((b1 >> 6) & 0x03) | (b2 << 2) | ((b3 & 0x0f) << 10));
                    return (w, h);
                }
            }
            b"VP8 " => {
                if bytes.len() > 30 {
                    let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff) as u32;
                    let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff) as u32;
                    return (w, h);
                }
            }
            _ => {}
        }
    }
    if ext == "tif" || ext == "tiff" {
        if let Some((w, h)) = tiff_dimensions(bytes) {
            return (w, h);
        }
    }
    if bytes.len() > 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut i = 2usize;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if matches!(marker, 0xC0..=0xCF) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                return (w, h);
            }
            i += 2 + len.max(2);
        }
    }
    (0, 0)
}

/// Minimal TIFF IFD reader for ImageWidth (256) / ImageLength (257).
fn tiff_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 8 {
        return None;
    }
    let le = match &bytes[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u32> {
        let s = bytes.get(o..o + 2)?;
        Some(if le { u16::from_le_bytes([s[0], s[1]]) } else { u16::from_be_bytes([s[0], s[1]]) } as u32)
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd_off = if le {
        u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize
    } else {
        u32::from_be_bytes(bytes.get(4..8)?.try_into().ok()?) as usize
    };
    let count = u16_at(ifd_off)? as usize;
    let mut w = None;
    let mut h = None;
    for i in 0..count {
        let e = ifd_off + 2 + i * 12;
        let tag = u16_at(e)?;
        if tag != 256 && tag != 257 {
            continue;
        }
        let ty = u16_at(e + 2)?;
        let val = match ty {
            3 => u16_at(e + 8)?,
            _ => {
                let s = bytes.get(e + 8..e + 12)?;
                if le {
                    u32::from_le_bytes([s[0], s[1], s[2], s[3]])
                } else {
                    u32::from_be_bytes([s[0], s[1], s[2], s[3]])
                }
            }
        };
        if tag == 256 {
            w = Some(val);
        } else {
            h = Some(val);
        }
    }
    Some((w?, h?))
}

fn hash_id(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(input.as_bytes());
    hex::encode(h.finalize())[..12].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_merge_merges_nested_objects() {
        let mut base = default_guides();
        deep_merge(&mut base, &json!({ "visible": true, "grid": { "enabled": true } }));
        assert_eq!(base["visible"], true);
        assert_eq!(base["grid"]["enabled"], true);
        // untouched nested default survives
        assert_eq!(base["grid"]["size"], 80);
    }

    #[test]
    fn parses_sizes_for_common_formats() {
        // GIF 320x200
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&200u16.to_le_bytes());
        gif.extend_from_slice(&[0u8; 8]);
        assert_eq!(image_size_from_bytes(&gif, "gif"), (320, 200));
        // BMP 64x48
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&[0u8; 16]);
        bmp.extend_from_slice(&64i32.to_le_bytes());
        bmp.extend_from_slice(&(-48i32).to_le_bytes());
        bmp.extend_from_slice(&[0u8; 8]);
        assert_eq!(image_size_from_bytes(&bmp, "bmp"), (64, 48));
    }
}