//! ArtKit 素材库插件后端 RPC 入口。

use std::path::PathBuf;
use std::time::Instant;

use artkit_plugin_api::guest::{ok_json, parse_params, Emit};
use artkit_plugin_api::protocol::RpcError;
use artkit_plugin_api::EVENT_COMM_MESSAGE;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::library::{AssetPatch, BatchPatch, ImportOptions, Library, Query};

pub const PLUGIN_ID: &str = "com.artkit.asset-library";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Plugin {
    library: Library,
    data_dir: PathBuf,
    started_at: Instant,
}

#[derive(Debug, Deserialize)]
struct IdParams {
    id: String,
}

#[derive(Debug, Deserialize)]
struct NumericIdParams {
    id: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdsParams {
    ids: Vec<String>,
    #[serde(default)]
    delete_files: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameParams {
    id: i64,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FolderCreateParams {
    name: String,
    #[serde(default)]
    parent_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NameParams {
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectCreateParams {
    name: String,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectUpdateParams {
    id: i64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportPathsParams {
    paths: Vec<String>,
    #[serde(default)]
    options: ImportOptions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportDataParams {
    data_url: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    options: ImportOptions,
    #[serde(default)]
    imported_from: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateParams {
    id: String,
    #[serde(default)]
    patch: AssetPatch,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchUpdateParams {
    ids: Vec<String>,
    #[serde(default)]
    patch: BatchPatch,
}

fn rpc_err(e: String) -> RpcError {
    RpcError::invalid_params(e)
}

impl Plugin {
    pub fn new(data_dir: PathBuf) -> Result<Self, String> {
        let library = Library::open(&data_dir)?;
        Ok(Self { library, data_dir, started_at: Instant::now() })
    }

    pub fn handle(&self, method: &str, params: Value, _emit: &Emit<'_>) -> Result<Value, RpcError> {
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
                let stats = self.library.stats().map_err(rpc_err)?;
                ok_json(&json!({
                    "ok": true,
                    "plugin": PLUGIN_ID,
                    "version": VERSION,
                    "uptimeMs": self.started_at.elapsed().as_millis() as u64,
                    "dataDir": self.data_dir.to_string_lossy(),
                    "stats": stats,
                }))
            }
            "library.taxonomy" => ok_json(&self.library.taxonomy().map_err(rpc_err)?),
            "library.stats" => ok_json(&self.library.stats().map_err(rpc_err)?),
            "library.storage" => ok_json(&self.library.storage_info()),
            "library.setStorageRoot" => {
                #[derive(Deserialize)]
                struct RootParams {
                    root: String,
                }
                let p: RootParams = parse_params(params)?;
                ok_json(&self.library.set_storage_root(&p.root).map_err(rpc_err)?)
            }
            "library.query" => {
                let q: Query = parse_params(params)?;
                ok_json(&self.library.query(&q).map_err(rpc_err)?)
            }
            "folder.create" => {
                let p: FolderCreateParams = parse_params(params)?;
                ok_json(&self.library.folder_create(&p.name, p.parent_id).map_err(rpc_err)?)
            }
            "folder.rename" => {
                let p: RenameParams = parse_params(params)?;
                ok_json(&self.library.folder_rename(p.id, &p.name).map_err(rpc_err)?)
            }
            "folder.delete" => {
                let p: NumericIdParams = parse_params(params)?;
                ok_json(&self.library.folder_delete(p.id).map_err(rpc_err)?)
            }
            "tag.create" => {
                let p: NameParams = parse_params(params)?;
                ok_json(&self.library.tag_create(&p.name).map_err(rpc_err)?)
            }
            "tag.rename" => {
                let p: RenameParams = parse_params(params)?;
                ok_json(&self.library.tag_rename(p.id, &p.name).map_err(rpc_err)?)
            }
            "tag.delete" => {
                let p: NumericIdParams = parse_params(params)?;
                ok_json(&self.library.tag_delete(p.id).map_err(rpc_err)?)
            }
            "project.create" => {
                let p: ProjectCreateParams = parse_params(params)?;
                ok_json(&self.library.project_create(&p.name, &p.description).map_err(rpc_err)?)
            }
            "project.update" => {
                let p: ProjectUpdateParams = parse_params(params)?;
                ok_json(&self.library.project_update(p.id, p.name.as_deref(), p.description.as_deref()).map_err(rpc_err)?)
            }
            "project.delete" => {
                let p: NumericIdParams = parse_params(params)?;
                ok_json(&self.library.project_delete(p.id).map_err(rpc_err)?)
            }
            "asset.importPaths" => {
                let p: ImportPathsParams = parse_params(params)?;
                ok_json(&self.library.import_paths(&p.paths, p.options).map_err(rpc_err)?)
            }
            "asset.importData" => {
                let p: ImportDataParams = parse_params(params)?;
                let from = if p.imported_from.is_empty() { "data-url" } else { p.imported_from.as_str() };
                ok_json(&self.library.import_data_url(&p.data_url, &p.name, p.options, from).map_err(rpc_err)?)
            }
            "asset.get" => {
                let p: IdParams = parse_params(params)?;
                ok_json(&self.library.get_asset(&p.id).map_err(rpc_err)?)
            }
            "asset.update" => {
                let p: UpdateParams = parse_params(params)?;
                ok_json(&self.library.update_asset(&p.id, p.patch).map_err(rpc_err)?)
            }
            "asset.batchUpdate" => {
                let p: BatchUpdateParams = parse_params(params)?;
                ok_json(&self.library.batch_update(&p.ids, p.patch).map_err(rpc_err)?)
            }
            "asset.remove" => {
                let p: IdsParams = parse_params(params)?;
                ok_json(&self.library.remove(&p.ids, p.delete_files).map_err(rpc_err)?)
            }
            "asset.thumb" => {
                let p: IdParams = parse_params(params)?;
                let data_url = self.library.thumb_data_url(&p.id).map_err(rpc_err)?;
                ok_json(&json!({ "dataUrl": data_url }))
            }
            "asset.original" => {
                let p: IdParams = parse_params(params)?;
                ok_json(&self.library.original_data_url(&p.id).map_err(rpc_err)?)
            }
            other => Err(RpcError::method_not_found(other)),
        }
    }

    /// 接收宿主消息总线事件：查图画布 → 素材库（ASSET_SAVE_FROM_BOARD）。
    pub fn on_event(&self, event: &str, data: Value, emit: &Emit<'_>) {
        if event != EVENT_COMM_MESSAGE {
            return;
        }
        let action = data.get("action").and_then(|v| v.as_str()).unwrap_or("");
        if action != "ASSET_SAVE_FROM_BOARD" {
            return;
        }
        let payload = data.get("payload").cloned().unwrap_or(Value::Null);
        let data_url = payload.get("dataUrl").and_then(|v| v.as_str()).unwrap_or("");
        let name = payload.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let options: ImportOptions = payload
            .get("options")
            .cloned()
            .and_then(|v| serde_json::from_value::<ImportOptions>(v).ok())
            .unwrap_or_default();
        let res = self.library.import_data_url(data_url, name, options, "reference-board");
        match res {
            Ok(out) => {
                let _ = emit(
                    "asset.library.saved",
                    json!({
                        "ok": true,
                        "duplicate": out.duplicate,
                        "id": out.asset.id,
                        "name": out.asset.name,
                        "folderId": out.asset.folder_id,
                    }),
                );
                eprintln!("[asset-library] 已从查图画布保存素材：{}（duplicate={}）", out.asset.name, out.duplicate);
            }
            Err(e) => {
                eprintln!("[asset-library] 从查图画布保存素材失败：{e}");
                let _ = emit("asset.library.saveFailed", json!({ "ok": false, "error": e }));
            }
        }
    }
}