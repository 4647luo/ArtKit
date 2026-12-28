//! 参考画布插件后端：多画布 / 图片 / 布局 / 窗口状态持久化与在线原图下载。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use artkit_plugin_api::guest::{ok_json, parse_params, Emit};
use artkit_plugin_api::protocol::RpcError;
use artkit_plugin_api::EVENT_COMM_MESSAGE;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::board::{Board, ItemMeta, SaveLayoutResult};

pub const PLUGIN_ID: &str = "com.artkit.reference-board";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

/// 第十轮把「参考画布」从找参考功能拆成独立功能，数据目录从
/// `plugin-data/com.artkit.reference-finder/board` 变为 `plugin-data/com.artkit.reference-board/board`。
/// 首次启动时如果新目录还没有画布数据，就把旧目录的 `board` 整目录复制过来，
/// 保留用户此前的多画布、图片与布局；旧目录不删除，复制失败则清掉半成品后以空画布启动。
fn migrate_from_reference_finder(data_dir: &Path) {
    let new_board = data_dir.join("board");
    let has_new = new_board.join("index.json").is_file()
        || new_board.join("board.json").is_file()
        || new_board.join("boards").is_dir();
    if has_new {
        return;
    }
    let Some(parent) = data_dir.parent() else { return };
    let legacy = parent.join("com.artkit.reference-finder").join("board");
    if !legacy.is_dir() {
        return;
    }
    if copy_dir_all(&legacy, &new_board).is_err() {
        let _ = std::fs::remove_dir_all(&new_board);
    }
}

pub struct Plugin {
    board: Mutex<Board>,
    data_dir: PathBuf,
    started_at: Instant,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddImageParams {
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddImageDataParams {
    data_url: String,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct IdParams {
    id: String,
}

#[derive(Debug, Deserialize)]
struct BoardNameParams {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct BoardRenameParams {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddRemoteParams {
    source: String,
    url: String,
    #[serde(default)]
    fallback_url: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    author_url: String,
    #[serde(default)]
    page_url: String,
    #[serde(default)]
    license: String,
}

impl Plugin {
    pub fn new(data_dir: PathBuf) -> Result<Self, String> {
        migrate_from_reference_finder(&data_dir);
        let board = Board::open(&data_dir)?;
        Ok(Self { board: Mutex::new(board), data_dir, started_at: Instant::now() })
    }

    fn board(&self) -> std::sync::MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn handle(&self, method: &str, params: Value, emit: &Emit<'_>) -> Result<Value, RpcError> {
        match method {
            "lifecycle.activate" => Ok(json!({
                "ok": true,
                "plugin": PLUGIN_ID,
                "version": VERSION,
                "apiVersion": artkit_plugin_api::SUPPORTED_API_VERSION,
            })),
            "lifecycle.configure" => Ok(json!({ "ok": true })),
            "lifecycle.deactivate" => Ok(json!({ "ok": true })),
            "lifecycle.health" => {
                let snap = self.board().snapshot_meta();
                ok_json(&json!({
                    "ok": true,
                    "plugin": PLUGIN_ID,
                    "version": VERSION,
                    "uptimeMs": self.started_at.elapsed().as_millis() as u64,
                    "dataDir": self.data_dir.to_string_lossy(),
                    "imageCount": snap["items"].as_array().map(|a| a.len()).unwrap_or(0),
                }))
            }
            "board.get" => ok_json(&self.board().snapshot()),
            "board.getMeta" => ok_json(&self.board().snapshot_meta()),
            "board.getImage" => {
                let p: IdParams = parse_params(params)?;
                match self.board().image_data_url(&p.id) {
                    Some(data_url) => ok_json(&json!({ "dataUrl": data_url })),
                    None => Err(RpcError::invalid_params("图片不存在或文件已丢失")),
                }
            }
            "board.list" => ok_json(&self.board().list_boards()),
            "board.create" => {
                let p: BoardNameParams = parse_params(params)?;
                let snap = self.board().create_board(&p.name).map_err(RpcError::invalid_params)?;
                let _ = emit("reference.board.changed", json!({ "action": "create", "boardId": snap["boardId"] }));
                ok_json(&snap)
            }
            "board.open" => {
                let p: IdParams = parse_params(params)?;
                let snap = self.board().open_board(&p.id).map_err(RpcError::invalid_params)?;
                let _ = emit("reference.board.changed", json!({ "action": "open", "boardId": snap["boardId"] }));
                ok_json(&snap)
            }
            "board.rename" => {
                let p: BoardRenameParams = parse_params(params)?;
                let snap = self
                    .board()
                    .rename_board(p.id.as_deref(), &p.name)
                    .map_err(RpcError::invalid_params)?;
                let _ = emit("reference.board.changed", json!({ "action": "rename", "boardId": snap["boardId"] }));
                ok_json(&snap)
            }
            "board.delete" => {
                let p: IdParams = parse_params(params)?;
                let snap = self.board().delete_board(&p.id).map_err(RpcError::invalid_params)?;
                let _ = emit("reference.board.changed", json!({ "action": "delete", "boardId": snap["boardId"] }));
                ok_json(&snap)
            }
            "board.addImage" => {
                let p: AddImageParams = parse_params(params)?;
                let item = self.board().add_path(&p.path).map_err(RpcError::invalid_params)?;
                let rev = self.board().rev();
                ok_json(&json!({ "item": item, "rev": rev }))
            }
            "board.addImageData" => {
                let p: AddImageDataParams = parse_params(params)?;
                let item = self.board().add_data_url(&p.data_url, &p.name).map_err(RpcError::invalid_params)?;
                let rev = self.board().rev();
                ok_json(&json!({ "item": item, "rev": rev }))
            }
            "board.addRemoteImage" => {
                let p: AddRemoteParams = parse_params(params)?;
                if !(p.url.starts_with("https://") || p.url.starts_with("http://")) {
                    return Err(RpcError::invalid_params("只允许添加 http / https 图片地址"));
                }
                let bytes = match crate::net::fetch_image_bytes(&p.source, &p.url) {
                    Ok(b) => b,
                    Err(primary) => {
                        if p.fallback_url.starts_with("https://") || p.fallback_url.starts_with("http://") {
                            crate::net::fetch_image_bytes(&p.source, &p.fallback_url).map_err(|fallback| {
                                RpcError::invalid_params(format!("下载图片失败：{primary}；备用地址也失败：{fallback}"))
                            })?
                        } else {
                            return Err(RpcError::invalid_params(format!("下载图片失败：{primary}")));
                        }
                    }
                };
                let name = if p.name.trim().is_empty() { "在线参考图".to_string() } else { p.name.clone() };
                let meta = ItemMeta {
                    source: p.source.clone(),
                    author: p.author.clone(),
                    author_url: p.author_url.clone(),
                    page_url: p.page_url.clone(),
                    license: p.license.clone(),
                };
                let item = self.board().add_remote_bytes(bytes, &name, meta).map_err(RpcError::invalid_params)?;
                let rev = self.board().rev();
                ok_json(&json!({ "item": item, "rev": rev }))
            }
            "board.removeImage" => {
                let p: IdParams = parse_params(params)?;
                let (removed, rev) = {
                    let mut board = self.board();
                    let removed = board.remove(&p.id).map_err(RpcError::invalid_params)?;
                    (removed, board.rev())
                };
                ok_json(&json!({ "ok": true, "removed": removed, "rev": rev }))
            }
            "board.saveLayout" => {
                match self.board().save_layout_versioned(&params).map_err(RpcError::invalid_params)? {
                    SaveLayoutResult::Saved { count, rev } => ok_json(&json!({ "ok": true, "saved": count, "rev": rev })),
                    SaveLayoutResult::Conflict { rev } => ok_json(&json!({ "ok": false, "conflict": true, "rev": rev })),
                }
            }
            "board.setWindow" => {
                self.board().set_window(&params).map_err(RpcError::invalid_params)?;
                ok_json(&json!({ "ok": true }))
            }
            other => Err(RpcError::method_not_found(other)),
        }
    }

    /// 接收宿主消息总线事件：素材库 → 参考画布（ASSET_ADD_TO_REFERENCE_BOARD）。
    /// 图片以原始字节存入画布并保留作者 / 来源 / 作品页信息，随后由画布前端刷新显示。
    pub fn on_event(&self, event: &str, data: Value, emit: &Emit<'_>) {
        if event != EVENT_COMM_MESSAGE {
            return;
        }
        let action = data.get("action").and_then(|v| v.as_str()).unwrap_or("");
        if action != "ASSET_ADD_TO_REFERENCE_BOARD" {
            return;
        }
        let payload = data.get("payload").cloned().unwrap_or(Value::Null);
        let data_url = payload.get("dataUrl").and_then(|v| v.as_str()).unwrap_or("");
        let name = payload.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let meta = ItemMeta {
            source: payload.get("source").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            author: payload.get("author").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            author_url: payload.get("authorUrl").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            page_url: payload.get("pageUrl").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            license: payload.get("license").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        };
        match self.board().add_data_url_with_meta(data_url, name, meta) {
            Ok(item) => {
                let _ = emit("reference.board.itemAdded", json!({ "ok": true, "id": item.id, "name": item.name }));
            }
            Err(e) => {
                let _ = emit("reference.board.addFailed", json!({ "ok": false, "error": e }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("artkit-board-migrate-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn migrates_board_data_from_reference_finder_once() {
        let root = temp_root("legacy");
        let legacy = root.join("com.artkit.reference-finder").join("board");
        std::fs::create_dir_all(legacy.join("boards").join("board-1").join("images")).unwrap();
        std::fs::write(legacy.join("index.json"), "{\"activeId\":\"board-1\"}").unwrap();
        std::fs::write(legacy.join("boards").join("board-1").join("board.json"), "{\"items\":[]}").unwrap();
        std::fs::write(legacy.join("boards").join("board-1").join("images").join("a.png"), [1u8, 2, 3]).unwrap();

        let new_dir = root.join("com.artkit.reference-board");
        migrate_from_reference_finder(&new_dir);
        assert_eq!(
            std::fs::read(new_dir.join("board").join("boards").join("board-1").join("images").join("a.png")).unwrap(),
            vec![1u8, 2, 3]
        );
        assert!(new_dir.join("board").join("index.json").is_file());
        // 旧目录保持原样，不做删除
        assert!(legacy.join("index.json").is_file());

        // 新目录已经有自己的数据时，不被旧目录覆盖
        std::fs::write(new_dir.join("board").join("index.json"), "{\"activeId\":\"mine\"}").unwrap();
        migrate_from_reference_finder(&new_dir);
        assert_eq!(
            std::fs::read_to_string(new_dir.join("board").join("index.json")).unwrap(),
            "{\"activeId\":\"mine\"}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}