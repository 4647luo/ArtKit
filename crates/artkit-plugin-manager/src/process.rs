//! A running plugin child process speaking newline-delimited JSON-RPC on stdio.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use artkit_plugin_api::protocol::{RpcError, WireMessage};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex as AsyncMutex};

use crate::error::ManagerError;
use crate::ManagerEvent;

type PendingMap = Arc<StdMutex<HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>>>;

pub struct PluginProcess {
    pub plugin_id: String,
    pub pid: u32,
    stdin: AsyncMutex<ChildStdin>,
    pending: PendingMap,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    child: AsyncMutex<Option<Child>>,
}

impl PluginProcess {
    /// Spawns a plugin backend. `data_dir` is the plugin's private data directory.
    pub fn spawn(
        plugin_id: String,
        program: &Path,
        args: &[String],
        work_dir: &Path,
        data_dir: &Path,
        events: tokio::sync::broadcast::Sender<ManagerEvent>,
    ) -> Result<Arc<Self>, ManagerError> {
        std::fs::create_dir_all(data_dir)?;

        let mut cmd = Command::new(program);
        cmd.args(args)
            .arg("--data-dir")
            .arg(data_dir)
            .current_dir(work_dir)
            .env("ARTKIT_PLUGIN_ID", &plugin_id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| ManagerError::Spawn(format!("无法启动 {}：{e}", program.display())))?;
        let pid = child.id().unwrap_or(0);
        let stdin = child.stdin.take().ok_or_else(|| ManagerError::Spawn("无法连接功能标准输入".into()))?;
        let stdout = child.stdout.take().ok_or_else(|| ManagerError::Spawn("无法连接功能标准输出".into()))?;
        let stderr = child.stderr.take();

        let pending: PendingMap = Arc::new(StdMutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let stopping = Arc::new(AtomicBool::new(false));

        let this = Arc::new(Self {
            plugin_id: plugin_id.clone(),
            pid,
            stdin: AsyncMutex::new(stdin),
            pending: pending.clone(),
            next_id: AtomicU64::new(1),
            alive: alive.clone(),
            stopping: stopping.clone(),
            child: AsyncMutex::new(Some(child)),
        });

        // ---- stdout reader: responses + pushed events ----
        {
            let pending = pending.clone();
            let alive = alive.clone();
            let stopping = stopping.clone();
            let id_for_log = plugin_id.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                loop {
                    match lines.next_line().await {
                        Ok(Some(line)) => {
                            let line = line.trim();
                            if line.is_empty() {
                                continue;
                            }
                            let msg: WireMessage = match serde_json::from_str(line) {
                                Ok(m) => m,
                                Err(e) => {
                                    log::warn!("plugin[{id_for_log}]: 无法解析的消息（{e}）: {}", truncate(line, 200));
                                    continue;
                                }
                            };
                            if let Some(event) = msg.event {
                                let data = msg.data.unwrap_or(Value::Null);
                                let _ = events.send(ManagerEvent::Notification {
                                    plugin_id: id_for_log.clone(),
                                    event,
                                    data,
                                });
                                continue;
                            }
                            if let Some(req_id) = msg.id {
                                let tx = pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&req_id);
                                if let Some(tx) = tx {
                                    let result = match msg.error {
                                        Some(err) => Err(err),
                                        None => Ok(msg.result.unwrap_or(Value::Null)),
                                    };
                                    let _ = tx.send(result);
                                }
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            log::warn!("plugin[{id_for_log}]: 读取 stdout 失败: {e}");
                            break;
                        }
                    }
                }
                alive.store(false, Ordering::SeqCst);
                // Fail every in-flight request.
                let drained: Vec<_> = pending.lock().unwrap_or_else(|e| e.into_inner()).drain().collect();
                for (_, tx) in drained {
                    let _ = tx.send(Err(RpcError::internal("功能进程已退出")));
                }
                if !stopping.load(Ordering::SeqCst) {
                    log::error!("plugin[{id_for_log}]: 功能进程意外退出");
                    let _ = events.send(ManagerEvent::Crashed {
                        plugin_id: id_for_log.clone(),
                        message: "功能进程意外退出".into(),
                    });
                }
            });
        }

        // ---- stderr → core log ----
        if let Some(stderr) = stderr {
            let id_for_log = plugin_id.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    log::info!("plugin[{id_for_log}]: {line}");
                }
            });
        }

        Ok(this)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Kills a plugin that stopped draining its stdin. A partially written JSON line would
    /// corrupt the stdio framing, so the only safe recovery is terminating the process.
    async fn kill_stuck(&self) {
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.kill().await;
        }
        self.alive.store(false, Ordering::SeqCst);
    }

    /// Sends one request and awaits its response.
    pub async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, ManagerError> {
        if !self.is_alive() {
            return Err(ManagerError::Runtime("功能进程未运行".into()));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);

        let msg = WireMessage {
            id: Some(id),
            method: Some(method.to_string()),
            params: Some(params),
            result: None,
            error: None,
            event: None,
            data: None,
        };
        let mut line = msg.to_line();
        line.push('\n');
        let write_result = {
            let mut stdin = self.stdin.lock().await;
            tokio::time::timeout(Duration::from_secs(5), async {
                stdin.write_all(line.as_bytes()).await?;
                let _ = stdin.flush().await;
                Ok::<(), std::io::Error>(())
            })
            .await
        };
        match write_result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                return Err(ManagerError::Runtime(format!("写入功能标准输入失败：{e}")));
            }
            Err(_) => {
                self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                self.kill_stuck().await;
                return Err(ManagerError::Runtime("功能进程无响应：请求写入超时".into()));
            }
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(err))) => Err(ManagerError::Rpc(err.message)),
            Ok(Err(_)) => Err(ManagerError::Runtime("功能连接已断开".into())),
            Err(_) => {
                self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                Err(ManagerError::Timeout(timeout))
            }
        }
    }

    /// Pushes a host-originated event to the plugin process (no response expected).
    /// Used by the ArtKit message bus (`comm.message`) and other host notifications.
    pub async fn push_event(&self, event: &str, data: Value) -> Result<(), ManagerError> {
        if !self.is_alive() {
            return Err(ManagerError::Runtime("功能进程未运行".into()));
        }
        let msg = WireMessage {
            id: None,
            method: None,
            params: None,
            result: None,
            error: None,
            event: Some(event.to_string()),
            data: Some(data),
        };
        let mut line = msg.to_line();
        line.push('\n');
        // A busy plugin (e.g. synchronous image/network work) stops draining stdin; never let
        // an unbounded pipe write block the host command for minutes.
        let write_result = {
            let mut stdin = self.stdin.lock().await;
            tokio::time::timeout(Duration::from_secs(5), async {
                stdin.write_all(line.as_bytes()).await?;
                let _ = stdin.flush().await;
                Ok::<(), std::io::Error>(())
            })
            .await
        };
        match write_result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(ManagerError::Runtime(format!("写入功能标准输入失败：{e}"))),
            Err(_) => {
                self.kill_stuck().await;
                Err(ManagerError::Runtime("功能进程无响应：事件发送超时".into()))
            }
        }
    }

    /// Gracefully deactivates and terminates the process.
    pub async fn shutdown(&self, grace: Duration) {
        self.stopping.store(true, Ordering::SeqCst);
        if self.is_alive() {
            let _ = self.request("lifecycle.deactivate", Value::Null, grace).await;
        }
        let mut guard = self.child.lock().await;
        if let Some(mut child) = guard.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
        }
        self.alive.store(false, Ordering::SeqCst);
    }
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}