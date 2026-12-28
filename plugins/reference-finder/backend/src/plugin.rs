//! 找参考插件后端：在线搜图（花瓣网 / Pinterest / Pixiv / 自定义网站）、缩略图与原图代理。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use artkit_plugin_api::guest::{emit_event, ok_json, parse_params, Emit};
use artkit_plugin_api::protocol::RpcError;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::search::SearchService;

pub const PLUGIN_ID: &str = "com.artkit.reference-finder";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Plugin {
    search: Arc<SearchService>,
    data_dir: PathBuf,
    started_at: Instant,
    /// 当前批量缩略图任务的取消标记；新一批任务/新搜索会取消上一批。
    thumbs_cancel: Mutex<Option<Arc<AtomicBool>>>,
    /// 当前异步搜索的取消标记；新搜索/前端取消会终止旧搜索的结果推送。
    search_cancel: Mutex<Option<Arc<AtomicBool>>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchQueryParams {
    query: String,
    #[serde(default)]
    page: u32,
    #[serde(default)]
    sources: Option<Vec<String>>,
    /// 前端每次搜索生成的请求编号；后端用它给增量事件打标，避免旧搜索的迟到结果串台。
    #[serde(default)]
    request_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchImageParams {
    source: String,
    url: String,
    /// 备用图片地址（预览图 / 原图 / 作品页地址），主缩略图失败时依次重试。
    #[serde(default)]
    alts: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SearchThumbsParams {
    items: Vec<SearchImageParams>,
    request_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TranslateParams {
    query: String,
    to: String,
}

impl Plugin {
    pub fn new(data_dir: PathBuf) -> Result<Self, String> {
        let search = Arc::new(SearchService::new(&data_dir));
        Ok(Self { search, data_dir, started_at: Instant::now(), thumbs_cancel: Mutex::new(None), search_cancel: Mutex::new(None) })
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
            "lifecycle.health" => ok_json(&json!({
                "ok": true,
                "plugin": PLUGIN_ID,
                "version": VERSION,
                "uptimeMs": self.started_at.elapsed().as_millis() as u64,
                "dataDir": self.data_dir.to_string_lossy(),
            })),
            "search.settings" => ok_json(&self.search.settings_json()),
            "search.recommend" => {
                let res = self.search.recommend().map_err(RpcError::invalid_params)?;
                ok_json(&res)
            }
            "search.settings.set" => {
                let snapshot = self.search.set_settings(&params).map_err(RpcError::invalid_params)?;
                ok_json(&snapshot)
            }
            "search.query" => {
                let p: SearchQueryParams = parse_params(params)?;
                let res = self
                    .search
                    .search_with_progress(&p.query, p.page, p.sources, &p.request_id, Some(|ev: Value| {
                        let _ = emit("search.source", ev);
                    }))
                    .map_err(RpcError::invalid_params)?;
                ok_json(&res)
            }
            "search.query.async" => {
                let p: SearchQueryParams = parse_params(params)?;
                let search = Arc::clone(&self.search);
                let request_id = p.request_id.clone();
                // 只保留最新一次搜索：取消上一轮，旧搜索不再推进或推送事件。
                let cancel = Arc::new(AtomicBool::new(false));
                if let Some(prev) = self
                    .search_cancel
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .replace(Arc::clone(&cancel))
                {
                    prev.store(true, Ordering::Relaxed);
                }
                let cancel_job = Arc::clone(&cancel);
                let cancel_emit = Arc::clone(&cancel);
                std::thread::Builder::new()
                    .name("ref-search".into())
                    .spawn(move || {
                        let res = search.search_with_progress_cancelled(
                            &p.query,
                            p.page,
                            p.sources,
                            &p.request_id,
                            Some(Arc::clone(&cancel_job)),
                            Some(|ev: Value| {
                                if !cancel_emit.load(Ordering::Relaxed) {
                                    emit_event("search.source", ev);
                                }
                            }),
                        );
                        // 被更新请求取消的旧搜索：静默退出，避免旧结果/旧错误覆盖新搜索。
                        if cancel_job.load(Ordering::Relaxed) {
                            return;
                        }
                        let payload = match res {
                            Ok(mut v) => {
                                if let Some(o) = v.as_object_mut() {
                                    o.insert("requestId".into(), json!(p.request_id));
                                }
                                v
                            }
                            Err(message) => json!({
                                "requestId": p.request_id,
                                "items": [],
                                "errors": [{ "source": "all", "sourceName": "搜索", "message": message }],
                                "hasMore": false,
                                "page": p.page,
                                "error": message,
                            }),
                        };
                        emit_event("search.done", payload);
                    })
                    .map_err(|e| RpcError::internal(format!("无法启动搜索线程：{e}")))?;
                Ok(json!({ "ok": true, "accepted": true, "requestId": request_id }))
            }
            "search.cancel" => {
                if let Some(prev) = self.search_cancel.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    prev.store(true, Ordering::Relaxed);
                }
                ok_json(&json!({ "ok": true }))
            }
            "search.image" => {
                let p: SearchImageParams = parse_params(params)?;
                let data_url = self.search.image_data(&p.source, &p.url).map_err(RpcError::invalid_params)?;
                ok_json(&json!({ "dataUrl": data_url }))
            }
            "search.thumb" => {
                let p: SearchImageParams = parse_params(params)?;
                let data_url = self.search.thumb_data(&p.source, &p.url).map_err(RpcError::invalid_params)?;
                ok_json(&json!({ "dataUrl": data_url }))
            }
            "search.thumbs" => {
                let p: SearchThumbsParams = parse_params(params)?;
                let reqs: Vec<(String, String, Vec<String>)> =
                    p.items.into_iter().take(240).map(|i| (i.source, i.url, i.alts)).collect();
                // 同步版本会阻塞插件 stdout 主循环数分钟（其它搜索/总线事件全部排队），
                // 因此改为后台任务：立即 ack，逐张 emit `search.thumb`，结束 emit `search.thumbs.done`。
                let cancel = Arc::new(AtomicBool::new(false));
                if let Some(prev) = self.thumbs_cancel.lock().unwrap_or_else(|e| e.into_inner()).replace(Arc::clone(&cancel)) {
                    prev.store(true, Ordering::Relaxed);
                }
                let search = Arc::clone(&self.search);
                let request_id = p.request_id.clone();
                let request_id_ack = request_id.clone();
                let cancel_job = Arc::clone(&cancel);
                std::thread::Builder::new()
                    .name("ref-thumbs".into())
                    .spawn(move || {
                        let _items = search.thumbs_batch(reqs, Arc::clone(&cancel_job), |index, source, url, data| {
                            if !cancel_job.load(Ordering::Relaxed) {
                                emit_event(
                                    "search.thumb",
                                    json!({
                                        "requestId": request_id,
                                        "index": index,
                                        "source": source,
                                        "url": url,
                                        "dataUrl": data,
                                    }),
                                );
                            }
                        });
                        if !cancel_job.load(Ordering::Relaxed) {
                            // 成功的图片已经通过 search.thumb 事件逐张送达；这里只发完成信号，
                            // 不再把整批 dataURL 重复塞进一个大 payload。
                            emit_event(
                                "search.thumbs.done",
                                json!({ "requestId": request_id, "done": true }),
                            );
                        }
                    })
                    .map_err(|e| RpcError::internal(format!("无法启动缩略图线程：{e}")))?;
                ok_json(&json!({ "ok": true, "accepted": true, "requestId": request_id_ack }))
            }
            "search.thumbs.cancel" => {
                if let Some(prev) = self.thumbs_cancel.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    prev.store(true, Ordering::Relaxed);
                }
                ok_json(&json!({ "ok": true }))
            }
            "search.translate" => {
                let p: TranslateParams = parse_params(params)?;
                let res = self.search.translate(&p.query, &p.to).map_err(RpcError::invalid_params)?;
                ok_json(&res)
            }
            other => Err(RpcError::method_not_found(other)),
        }
    }
}