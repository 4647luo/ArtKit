//! Krita adapter — user-level pykrita bridge (`artkit_colorbridge`) + loopback HTTP.
//!
//! Krita 5.2+ ships a Python plugin API (libkis). ArtKit writes a small user-level
//! extension into `%APPDATA%\krita\pykrita` and enables it in `%LOCALAPPDATA%\kritarc`.
//! When Krita starts, the extension opens a token-protected HTTP server on a random
//! `127.0.0.1` port and writes a per-PID discovery file into `%LOCALAPPDATA%\ArtKit`.
//! ArtKit discovers that file, pings the plugin and reads/writes the active view's
//! foreground/background colors. Every write is read back with `colorForCanvas()`
//! and only counts as verified when the read-back matches.
//!
//! Krita 5.3 removed/never had a supported memory-slot route for third-party sync,
//! so the Python plug-in is the officially supported integration path. The server
//! binds loopback only and requires the random per-launch token from the discovery
//! file, so local web pages cannot drive Krita through it.

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{parse_hex_rgb, winproc, LinkSnapshot, Rgb, SlotColor, WriteSpec};

pub const ADAPTER_ID: &str = "krita";
const PLUGIN_KEY: &str = "enable_artkit_colorbridge";

const DESKTOP_SRC: &str = include_str!("../../../krita/artkit_colorbridge.desktop");
const INIT_SRC: &str = include_str!("../../../krita/artkit_colorbridge/__init__.py");
const PLUGIN_SRC: &str = include_str!("../../../krita/artkit_colorbridge/artkit_colorbridge.py");

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Discovery {
    pid: u32,
    port: u16,
    token: String,
    #[serde(default)]
    version: String,
    #[serde(default, rename = "pluginVersion")]
    plugin_version: String,
    #[serde(default)]
    started: u64,
}

struct KritaConn {
    pid: u32,
    port: u16,
    token: String,
    stream: TcpStream,
    buf: Vec<u8>,
    /// Fire-and-forget preview requests whose HTTP response has not been drained yet.
    pending_preview_responses: u32,
}

pub struct KritaLink {
    preferred_pid: Option<u32>,
    last_pid: Option<u32>,
    last_version: Option<String>,
    diagnostics: Vec<String>,
    conn: Option<KritaConn>,
    /// Cached discovery entry for realtime preview: avoids re-reading discovery JSON and
    /// enumerating processes on every frame; cleared on disconnect or I/O failure.
    cached_discovery: Option<Discovery>,
    /// 自动安装线程是否已经为“Krita 运行期间被回写禁用”挂过延迟启用线程，避免重复 spawn。
    auto_enable_armed: bool,
}

impl Default for KritaLink {
    fn default() -> Self {
        Self::new()
    }
}

impl KritaLink {
    pub fn new() -> Self {
        Self {
            preferred_pid: None,
            last_pid: None,
            last_version: None,
            diagnostics: Vec::new(),
            conn: None,
            cached_discovery: None,
            auto_enable_armed: false,
        }
    }

    pub fn preferred_pid(&self) -> Option<u32> {
        self.preferred_pid
    }

    pub fn set_preferred_pid(&mut self, pid: Option<u32>) {
        self.preferred_pid = pid;
    }

    pub fn active_pid(&self) -> Option<u32> {
        self.last_pid
    }

    pub fn diagnostics(&self) -> Vec<String> {
        self.diagnostics.iter().rev().take(30).cloned().collect()
    }

    pub fn clear_diagnostics(&mut self) {
        self.diagnostics.clear();
    }

    fn note(&mut self, text: impl Into<String>) {
        self.diagnostics.push(text.into());
        if self.diagnostics.len() > 80 {
            self.diagnostics.remove(0);
        }
    }

    // ---- Filesystem locations ----------------------------------------------
    fn state_dir() -> PathBuf {
        env_dir("LOCALAPPDATA")
            .map(|p| p.join("ArtKit"))
            .unwrap_or_else(|| std::env::temp_dir().join("ArtKit"))
    }

    fn pykrita_dir() -> Option<PathBuf> {
        env_dir("APPDATA").map(|p| p.join("krita").join("pykrita"))
    }

    fn kritarc_path() -> Option<PathBuf> {
        env_dir("LOCALAPPDATA").map(|p| p.join("kritarc"))
    }

    fn app_exe_candidates() -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(pf) = env_dir("ProgramFiles") {
            out.push(pf.join("Krita (x64)").join("bin").join("krita.exe"));
            out.push(pf.join("Krita").join("bin").join("krita.exe"));
        }
        out.push(PathBuf::from(r"C:\Program Files\Krita (x64)\bin\krita.exe"));
        if let Some(lad) = env_dir("LOCALAPPDATA") {
            out.push(lad.join("Programs").join("Krita (x64)").join("bin").join("krita.exe"));
        }
        out
    }

    fn app_installed(procs: &[(u32, String)]) -> bool {
        !procs.is_empty() || Self::app_exe_candidates().iter().any(|p| p.is_file())
    }

    fn plugin_files_installed() -> bool {
        let Some(dir) = Self::pykrita_dir() else { return false };
        dir.join("artkit_colorbridge.desktop").is_file()
            && dir.join("artkit_colorbridge").join("artkit_colorbridge.py").is_file()
    }

    /// 桥接文件是否缺失或内容落后于内置版本。
    fn plugin_files_outdated() -> bool {
        let Some(dir) = Self::pykrita_dir() else { return false };
        let same = |path: PathBuf, src: &str| fs::read_to_string(path).map(|s| s == src).unwrap_or(false);
        let files_ok = same(dir.join("artkit_colorbridge.desktop"), DESKTOP_SRC)
            && same(dir.join("artkit_colorbridge").join("__init__.py"), INIT_SRC)
            && same(dir.join("artkit_colorbridge").join("artkit_colorbridge.py"), PLUGIN_SRC);
        !files_ok
    }

    /// 静默自动安装/更新桥接：仅当本机已安装（或正在运行）Krita 且桥接缺失/过旧/未启用时写入，
    /// 不需要用户手动点击。返回是否发生了写入。
    pub fn ensure_installed_silent(&mut self) -> Result<bool, String> {
        let running = !winproc::find_processes(&["krita.exe"]).is_empty();
        if !Self::app_installed(&[]) && !running {
            return Ok(false);
        }
        let outdated = Self::plugin_files_outdated();
        let enabled = Self::kritarc_enabled();
        if !outdated && enabled {
            return Ok(false);
        }
        if running && !enabled && self.auto_enable_armed {
            // 已有延迟启用线程在等 Krita 退出，避免每轮重复安装/重复 spawn。
            if !outdated { return Ok(false); }
        }
        let was_running = running;
        self.install()?;
        if was_running {
            self.auto_enable_armed = true;
        }
        Ok(true)
    }

    fn kritarc_enabled() -> bool {
        let Some(path) = Self::kritarc_path() else { return false };
        fs::read_to_string(path)
            .map(|text| kritarc_has_enabled(&text, PLUGIN_KEY))
            .unwrap_or(false)
    }

    // ---- Discovery & HTTP ---------------------------------------------------
    fn discover() -> Vec<Discovery> {
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir(Self::state_dir()) else { return out };
        let krita_pids: std::collections::HashSet<u32> = winproc::find_processes(&["krita.exe"]).into_iter().map(|(p, _)| p).collect();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("krita_bridge_") || !name.ends_with(".json") {
                continue;
            }
            if let Some(fname_pid) = name.strip_prefix("krita_bridge_").and_then(|s| s.strip_suffix(".json")).and_then(|s| s.parse::<u32>().ok()) {
                if !krita_pids.contains(&fname_pid) {
                    let _ = fs::remove_file(entry.path());
                    continue;
                }
            }
            let Ok(text) = fs::read_to_string(entry.path()) else { continue };
            let Ok(info) = serde_json::from_str::<Discovery>(&text) else { continue };
            if info.port == 0 || info.token.is_empty() {
                continue;
            }
            // Drop registry entries left behind by a crashed/closed Krita.
            if !krita_pids.contains(&info.pid) {
                let _ = fs::remove_file(entry.path());
                continue;
            }
            out.push(info);
        }
        out.sort_by(|a, b| b.started.cmp(&a.started).then_with(|| b.pid.cmp(&a.pid)));
        out
    }

    fn pick_instance(&self) -> Option<Discovery> {
        let list = Self::discover();
        if let Some(want) = self.preferred_pid {
            // 固定了目标实例（取色实时预览/最终确认）时严格匹配 PID；目标退出后绝不
            // 自动改写到另一个同时运行的 Krita 实例。
            return list.into_iter().find(|d| d.pid == want);
        }
        list.into_iter().next()
    }

    fn last_instance(&mut self) -> Option<Discovery> {
        let found = self.pick_instance();
        if let Some(d) = &found {
            self.cached_discovery = Some(d.clone());
            self.last_pid = Some(d.pid);
            if !d.version.is_empty() {
                self.last_version = Some(d.version.clone());
            }
        }
        found
    }

    /// Reuse one persistent loopback TCP connection per discovered Krita instance.
    /// On any I/O failure the socket is dropped immediately (no stale buffered response or
    /// queued old command is replayed); the next call reconnects from scratch.
    fn ensure_conn(&mut self, inst: &Discovery, timeout_ms: u64) -> Result<(), String> {
        let same = self
            .conn
            .as_ref()
            .map(|c| c.pid == inst.pid && c.port == inst.port && c.token == inst.token)
            .unwrap_or(false);
        if same {
            return Ok(());
        }
        self.conn = None;
        let addr = SocketAddr::from(([127, 0, 0, 1], inst.port));
        let timeout = Duration::from_millis(timeout_ms);
        let stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("连接 Krita 桥接失败: {e}"))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        self.conn = Some(KritaConn { pid: inst.pid, port: inst.port, token: inst.token.clone(), stream, buf: Vec::with_capacity(512), pending_preview_responses: 0 });
        Ok(())
    }

    fn send_read(conn: &mut KritaConn, method: &str, path: &str, body: Option<&Value>, timeout_ms: u64) -> Result<Value, String> {
        let _ = conn.stream.set_nonblocking(false);
        let timeout = Duration::from_millis(timeout_ms);
        let _ = conn.stream.set_read_timeout(Some(timeout));
        let _ = conn.stream.set_write_timeout(Some(timeout));
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-ArtKit-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{payload}",
            conn.port, conn.token, payload.len()
        );
        let _ = conn.stream.set_write_timeout(Some(Duration::from_millis(timeout_ms))); conn.stream.write_all(request.as_bytes()).map_err(|e| format!("__NOT_SENT__向 Krita 桥接发送请求失败: {e}"))?;
        let _ = conn.stream.flush();
        loop {
            if let Some(split) = conn.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&conn.buf[..split]).to_string();
                let status_line = head.lines().next().unwrap_or("");
                let code = status_line.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
                let content_len = head
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse::<usize>().ok());
                if let Some(len) = content_len {
                    let body_start = split + 4;
                    if conn.buf.len() >= body_start + len {
                        let body = conn.buf[body_start..body_start + len].to_vec();
                        conn.buf.drain(..body_start + len);
                        let body_text = String::from_utf8_lossy(&body).to_string();
                        if code != 200 {
                            return Err(format!("Krita 桥接返回 HTTP {code}: {}", body_text.chars().take(160).collect::<String>()));
                        }
                        return serde_json::from_str::<Value>(&body_text).map_err(|e| format!("Krita 桥接返回了无法解析的 JSON: {e}"));
                    }
                }
            }
            let mut chunk = [0u8; 2048];
            let n = conn.stream.read(&mut chunk).map_err(|e| format!("读取 Krita 桥接响应失败: {e}"))?;
            if n == 0 {
                return Err("Krita 桥接关闭了连接".into());
            }
            conn.buf.extend_from_slice(&chunk[..n]);
            if conn.buf.len() > 256 * 1024 {
                return Err("Krita 桥接响应过大".into());
            }
        }
    }

    fn drain_pending_previews(&mut self, budget_ms: u64) -> Result<(), String> {
        let t0 = std::time::Instant::now();
        loop {
            let pending = self.conn.as_ref().map(|c| c.pending_preview_responses).unwrap_or(0);
            if pending == 0 {
                return Ok(());
            }
            let Some(conn) = self.conn.as_mut() else { return Ok(()); };
            match Self::drain_preview_responses(conn) {
                Ok(consumed) => {
                    conn.pending_preview_responses = conn.pending_preview_responses.saturating_sub(consumed as u32);
                }
                Err(e) => {
                    self.conn = None;
                    self.cached_discovery = None;
                    return Err(e);
                }
            }
            if self.conn.as_ref().map(|c| c.pending_preview_responses).unwrap_or(0) == 0 {
                return Ok(());
            }
            if t0.elapsed() >= Duration::from_millis(budget_ms) {
                self.conn = None;
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn http_call(&mut self, inst: &Discovery, method: &str, path: &str, body: Option<&Value>, timeout_ms: u64) -> Result<Value, String> {
        // 修复连接风暴根因：旧逻辑只要发现还有未读 /preview 响应就拆掉 TCP 重连（每次后台 poll /color 都会触发）。
        // 改为复用持久连接，先把未消费的预览 HTTP 响应按完整帧收走（本机回环通常 <2ms）。
        if self.conn.as_ref().map(|c| c.pending_preview_responses > 0).unwrap_or(false) {
            let _ = self.drain_pending_previews(40);
        }
        let mut last_err = String::new();
        for attempt in 0..2 {
            if let Err(e) = self.ensure_conn(inst, timeout_ms) {
                return Err(e);
            }
            let res = {
                let conn = self.conn.as_mut().expect("conn just ensured");
                Self::send_read(conn, method, path, body, timeout_ms)
            };
            match res {
                Ok(v) => return Ok(v),
                Err(e) => {
                    let not_sent = e.starts_with("__NOT_SENT__");
                    self.conn = None;
                    last_err = e.trim_start_matches("__NOT_SENT__").to_string();
                    // 仅在 write_all 尚未把请求完整发出时才安全重试；/set 读超时绝不盲重发，
                    // 杜绝“超时后旧色迟到覆盖新色”。
                    if not_sent && attempt + 1 < 2 {
                        continue;
                    }
                    break;
                }
            }
        }
        Err(last_err)
    }    fn ping(&mut self, inst: &Discovery) -> Result<Value, String> {
        let v = self.http_call(inst, "GET", "/ping", None, 250)?;
        if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
            Ok(v)
        } else {
            Err("Krita 桥接拒绝请求".into())
        }
    }

    // ---- Status -------------------------------------------------------------
    pub fn status(&mut self) -> Value {
        let procs = winproc::find_processes(&["krita.exe"]);
        let pids: Vec<u32> = procs.iter().map(|(pid, _)| *pid).collect();
        let running = !procs.is_empty();
        let app_ok = Self::app_installed(&procs);
        let files_ok = Self::plugin_files_installed();
        let enabled = Self::kritarc_enabled();

        let mut state = "not_installed";
        let mut connected = false;
        let mut message = String::new();
        let mut live_pid: Option<u32> = None;
        let mut live_version: Option<String> = None;
        let mut live = false;

        if !app_ok {
            message = "未检测到 Krita。安装 Krita 5.2 或更高版本后，ArtKit 会自动在后台安装桥接，无需手动操作。".into();
        } else if !files_ok {
            state = "not_installed";
            message = "ArtKit 会在后台自动安装 Krita 桥接插件（无需手动点击）；写入后完全退出并重启 Krita 即可。".into();
        } else if !enabled {
            state = "plugin_disabled";
            message = if running {
                "ArtKit 桥接插件已写入并会自动启用：完全退出 Krita（包括托盘）后重新打开即可（也可在 设置 > 配置 Krita > Python 插件管理 确认勾选 ArtKit Color Bridge）。".into()
            } else {
                "ArtKit 桥接插件已写入并自动启用：启动 Krita 并打开画布后会自动连接。".into()
            };
        } else if let Some(inst) = self.last_instance() {
            match self.ping(&inst) {
                Ok(pong) => {
                    live = true;
                    live_pid = Some(inst.pid);
                    let ver = pong.get("version").and_then(|x| x.as_str()).unwrap_or(&inst.version).to_string();
                    if !ver.is_empty() {
                        live_version = Some(ver);
                    }
                    let has_view = pong.get("hasView").and_then(|x| x.as_bool()).unwrap_or(false);
                    if has_view {
                        state = "connected";
                        connected = true;
                        message = format!(
                            "已连接 Krita{}（打开画布，前景/背景色双向实时同步）",
                            live_version.as_ref().map(|v| format!(" {v}")).unwrap_or_default()
                        );
                    } else {
                        state = "waiting_view";
                        message = "Krita 已启动，桥接已加载；打开任意画布或图片后自动连接并同步颜色。".into();
                    }
                    self.note(format!("ping ok pid={} hasView={has_view} state={state}", inst.pid));
                }
                Err(e) => {
                    self.note(format!("ping failed pid={} err={e}", inst.pid));
                }
            }
        }

        if !live {
            if app_ok && files_ok && enabled {
                if running {
                    state = "waiting_plugin";
                    message = "Krita 正在运行，但 ArtKit 桥接尚未加载：请完全退出（包括托盘）并重新打开 Krita；若仍如此，在 设置 > 配置 Krita > Python 插件管理 勾选 ArtKit Color Bridge。".into();
                } else {
                    state = "not_running";
                    message = "启动 Krita 并打开画布后会自动连接。".into();
                }
            }
            live_pid = None;
            live_version = None;
            self.last_pid = None;
            self.last_version = None;
        }

        json!({
            "id": "krita",
            "name": "Krita",
            "state": state,
            "connected": connected,
            "running": running || live,
            "pids": pids,
            "pid": live_pid,
            "targetPid": live_pid,
            "version": live_version,
            "driverAvailable": app_ok,
            "installed": files_ok,
            "appInstalled": app_ok,
            "pluginEnabled": enabled,
            "supportedFeatures": ["foreground", "background", "both", "swap", "read", "write", "two-way"],
            "capabilities": {
                "foreground": true,
                "background": true,
                "transparent": false,
                "swap": true,
                "multiInstance": true,
                "method": "Krita Python 插件 artkit_colorbridge + 本机回环 HTTP（随机端口 + 每次启动随机令牌）"
            },
            "message": message,
            "diagnostics": self.diagnostics(),
        })
    }

    /// Install / update the pykrita bridge and enable it in kritarc.
    pub fn install(&mut self) -> Result<Value, String> {
        let running = !winproc::find_processes(&["krita.exe"]).is_empty();
        if !Self::app_installed(&[]) && !running {
            return Err("未检测到 Krita 安装。请先安装 Krita 5.2 或更高版本（krita.org / 微软商店），安装后 ArtKit 会自动写入桥接。".into());
        }
        let Some(pykrita) = Self::pykrita_dir() else {
            return Err("无法定位 %APPDATA%\\krita\\pykrita（未找到 APPDATA 环境变量）".into());
        };
        let plugin_dir = pykrita.join("artkit_colorbridge");
        fs::create_dir_all(&plugin_dir).map_err(|e| format!("创建 Krita 插件目录失败: {e}"))?;
        fs::write(pykrita.join("artkit_colorbridge.desktop"), DESKTOP_SRC.as_bytes()).map_err(|e| format!("写入 Krita 插件清单失败: {e}"))?;
        fs::write(plugin_dir.join("__init__.py"), INIT_SRC.as_bytes()).map_err(|e| format!("写入 Krita 插件入口失败: {e}"))?;
        fs::write(plugin_dir.join("artkit_colorbridge.py"), PLUGIN_SRC.as_bytes()).map_err(|e| format!("写入 Krita 桥接脚本失败: {e}"))?;

        let kritarc = Self::kritarc_path().ok_or_else(|| "无法定位 kritarc（未找到 LOCALAPPDATA 环境变量）".to_string())?;
        write_kritarc_enabled(&kritarc, PLUGIN_KEY, true)?;

        if running {
            // Krita rewrites kritarc on exit from its in-memory copy; re-apply the
            // enable switch as soon as the process has fully exited.
            let path = kritarc.clone();
            std::thread::spawn(move || {
                for _ in 0..7200 {
                    if winproc::find_processes(&["krita.exe"]).is_empty() {
                        std::thread::sleep(Duration::from_millis(900));
                        let _ = write_kritarc_enabled(&path, PLUGIN_KEY, true);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            });
            self.note("bridge installed while Krita running; deferred kritarc enable armed");
        } else {
            self.note("bridge installed and enabled");
        }

        let message = if running {
            "ArtKit 桥接已写入 Krita。请完全退出 Krita（包括托盘）后重新打开；关闭后会自动启用插件。"
        } else {
            "ArtKit 桥接已安装并启用。启动 Krita 并打开画布后会自动连接。"
        };
        Ok(json!({
            "ok": true,
            "installed": true,
            "enabled": true,
            "running": running,
            "restartRequired": true,
            "message": message,
            "pluginDir": plugin_dir.to_string_lossy(),
            "kritarc": kritarc.to_string_lossy(),
        }))
    }

    // ---- Connection management ---------------------------------------------
    pub fn connect(&mut self, params: &Value) -> Result<Value, String> {
        if let Some(pid) = params.get("pid").and_then(|v| v.as_u64()) {
            self.preferred_pid = Some(pid as u32);
        } else {
            // 无 PID 的显式连接表示重新发现任意健康实例，清除旧的临时固定。
            self.preferred_pid = None;
        }
        let st = self.status();
        let state = st.get("state").and_then(|v| v.as_str()).unwrap_or("");
        match state {
            "connected" | "waiting_view" => Ok(json!({
                "ok": true,
                "connected": state == "connected",
                "state": state,
                "pid": st.get("pid").cloned().unwrap_or(Value::Null),
                "snapshot": if state == "connected" { self.read().ok().map(|s| super::photoshop::snapshot_json(&s)).unwrap_or(Value::Null) } else { Value::Null },
                "message": st.get("message").cloned().unwrap_or(Value::Null),
            })),
            _ => Err(st
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("Krita 尚未连接")
                .to_string()),
        }
    }

    /// Fire a non-blocking preview at the plugin's single-slot latest-value queue. The plugin
    /// returns immediately without touching Qt / reading back; its GUI-thread timer applies
    /// only the newest pending colour. Final confirmation still uses `write()` (/set).
    pub fn preview_write_fast(&mut self, spec: &WriteSpec) -> Result<(), String> {
        if spec.op != "fg" {
            return Err("Krita 实时预览仅支持前景色".into());
        }
        let inst = match self.cached_discovery.clone() {
            Some(d) if self.preferred_pid.map(|p| p == d.pid).unwrap_or(true) => d,
            _ => self
                .last_instance()
                .ok_or_else(|| "Krita 桥接未连接：请先启动 Krita，并打开画布".to_string())?,
        };
        if let Err(e) = self.ensure_conn(&inst, 120) {
            self.cached_discovery = None;
            self.note(format!("preview connect failed pid={} err={e}", inst.pid));
            return Err(format!("Krita 快速预览连接失败：{e}"));
        }
        let payload = json!({ "op": "fg", "fg": hex_of_rgb(spec.rgb) }).to_string();
        let request = format!(
            "POST /preview HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-ArtKit-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{payload}",
            inst.port, inst.token, payload.len()
        );
        // True fire-and-forget: write the request and return immediately, without waiting for
        // the HTTP response. The bridge's single-slot queue keeps only the newest colour.
        let conn = self.conn.as_mut().expect("conn ensured");
        let res = conn.stream.write_all(request.as_bytes());
        if let Err(e) = res {
            self.conn = None;
            self.cached_discovery = None;
            return Err(format!("Krita 快速预览发送失败：{e}"));
        }
        conn.pending_preview_responses = conn.pending_preview_responses.saturating_add(1);
        // Every 8 previews, drain old responses non-blocking so the loopback socket buffer
        // never fills and no Qt/HTTP backlog builds up. Bytes are ignored: they belong to
        // superseded preview colours.
        if conn.pending_preview_responses >= 8 {
            match Self::drain_preview_responses(conn) {
                Ok(consumed) => {
                    conn.pending_preview_responses = conn.pending_preview_responses.saturating_sub(consumed as u32);
                }
                Err(e) => {
                    self.conn = None;
                    self.cached_discovery = None;
                    return Err(format!("Krita 桥接连接已断开：{e}"));
                }
            }
            // 保留持久连接：未执行完的旧预览由 ColorLane 单槽最新值覆盖淘汰，无需靠拆连接清空。
        }
        self.last_pid = Some(inst.pid);
        Ok(())
    }

    /// Non-blocking drain of fire-and-forget preview responses using exact HTTP framing.
    /// Returns how many complete responses were consumed; partial bytes stay in conn.buf so
    /// a later read can finish the response instead of mis-parsing it.
    fn drain_preview_responses(conn: &mut KritaConn) -> Result<usize, String> {
        if conn.stream.set_nonblocking(true).is_err() {
            return Ok(0);
        }
        let mut consumed = 0usize;
        let mut closed = false;
        let mut chunk = [0u8; 4096];
        loop {
            // Consume every complete response currently buffered.
            loop {
                let Some(split) = conn.buf.windows(4).position(|w| w == b"\r\n\r\n") else { break };
                let head = String::from_utf8_lossy(&conn.buf[..split]).to_string();
                let content_len = head
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                let end = split + 4 + content_len;
                if conn.buf.len() < end {
                    break;
                }
                conn.buf.drain(..end);
                consumed += 1;
            }
            match conn.stream.read(&mut chunk) {
                Ok(0) => { closed = true; break; }
                Ok(n) => conn.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    let _ = conn.stream.set_nonblocking(false);
                    return Err(e.to_string());
                }
            }
            if conn.buf.len() > 256 * 1024 {
                let _ = conn.stream.set_nonblocking(false);
                return Err("Krita 预览响应积压过多".into());
            }
        }
        let _ = conn.stream.set_nonblocking(false);
        if closed { Err("Krita 桥接关闭了连接".into()) } else { Ok(consumed) }
    }

    /// Immediately discard any queued fire-and-forget preview in the Krita bridge.
    /// Called on cancel / live stop so no old colour is applied after the session ends.
    pub fn cancel_preview(&mut self) {
        self.conn = None;
        let Some(inst) = self.cached_discovery.clone().or_else(|| self.last_instance()) else { return };
        // 不带请求体：Krita 桥接插件的 /cancel 分支不会读取 Content-Length 请求体，若沿用
        // keep-alive 发送 `{}`，残留字节会被当作下一条 HTTP 请求，导致随后的恢复 `/set` 失败。
        let _ = self.http_call(&inst, "POST", "/cancel", None, 200);
    }

    pub fn disconnect(&mut self) -> Result<Value, String> {
        self.conn = None;
        self.cached_discovery = None;
        Ok(json!({
            "ok": true,
            "note": "已停止由 ArtKit 发起的写入；Krita 内的桥接插件保持只读待命，取色器下次轮询仍可接收外部改色。"
        }))
    }

    // ---- Read / write -------------------------------------------------------
    pub fn read(&mut self) -> Result<LinkSnapshot, String> {
        let inst = self
            .last_instance()
            .ok_or_else(|| "Krita 桥接未连接：请先启动 Krita，并确认已在 设置 > 配置 Krita > Python 插件管理 勾选 ArtKit Color Bridge".to_string())?;
        let v = self.http_call(&inst, "GET", "/color", None, 140).map_err(|e| {
            self.note(format!("read failed pid={} err={e}", inst.pid));
            e
        })?;
        if !v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
            let msg = v.get("message").and_then(|x| x.as_str()).unwrap_or("Krita 没有打开的画布");
            return Err(msg.to_string());
        }
        snapshot_from_payload(&v).ok_or_else(|| "Krita 返回的颜色数据无效".to_string())
    }

    pub fn write(&mut self, spec: &WriteSpec) -> Result<(LinkSnapshot, bool), String> {
        let inst = self
            .last_instance()
            .ok_or_else(|| "Krita 桥接未连接：请先启动 Krita，并打开画布".to_string())?;
        let fg_hex = hex_of_rgb(spec.rgb);
        let bg_hex = hex_of_rgb(spec.bg.unwrap_or(spec.rgb));
        let body = json!({ "op": spec.op, "fg": fg_hex, "bg": bg_hex });
        let v = self.http_call(&inst, "POST", "/set", Some(&body), 1500).map_err(|e| {
            self.note(format!("write failed pid={} err={e}", inst.pid));
            format!("写入 Krita 失败：{e}")
        })?;
        if !v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
            let msg = v
                .get("message")
                .or_else(|| v.get("error"))
                .and_then(|x| x.as_str())
                .unwrap_or("Krita 写入失败")
                .to_string();
            self.note(format!("write rejected pid={} err={msg}", inst.pid));
            return Err(msg);
        }
        let snap = snapshot_from_payload(&v).ok_or_else(|| "Krita 写入后未返回颜色回读数据".to_string())?;
        let verified = v.get("verified").and_then(|x| x.as_bool()).unwrap_or(false);
        self.last_pid = Some(inst.pid);
        self.note(format!("write op={} verified={} -> {}", spec.op, verified, snap.hex()));
        Ok((snap, verified))
    }
}

fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
}

fn hex_of_rgb(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

fn snapshot_from_payload(v: &Value) -> Option<LinkSnapshot> {
    let fg = parse_hex_rgb(v.get("fg")?.as_str()?)?;
    let bg = v.get("bg").and_then(|x| x.as_str()).and_then(parse_hex_rgb).unwrap_or(Rgb { r: 255, g: 255, b: 255 });
    let active = v.get("active").and_then(|x| x.as_u64()).unwrap_or(0) as u8;
    Some(LinkSnapshot {
        fg: SlotColor::opaque(fg),
        bg: SlotColor::opaque(bg),
        active,
    })
}

// ---- kritarc (INI) helpers --------------------------------------------------

/// Return true when `[python]` in the INI text has `key=true`.
pub fn kritarc_has_enabled(text: &str, key: &str) -> bool {
    let mut in_python = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_python = line[1..line.len() - 1].trim().eq_ignore_ascii_case("python");
            continue;
        }
        if !in_python {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case(key) {
                return v.trim().eq_ignore_ascii_case("true");
            }
        }
    }
    false
}

/// Set `key=true` under `[python]` while preserving every other line/section.
pub fn set_kritarc_enabled_text(original: &str, key: &str, enabled: bool) -> String {
    let nl = if original.contains("\r\n") { "\r\n" } else { "\n" };
    let target_line = format!("{key}={}", if enabled { "true" } else { "false" });
    let mut lines: Vec<String> = original.lines().map(|s| s.to_string()).collect();

    let header = lines
        .iter()
        .position(|l| {
            let t = l.trim();
            t.starts_with('[') && t.ends_with(']') && t[1..t.len() - 1].trim().eq_ignore_ascii_case("python")
        });

    if let Some(h) = header {
        let end = lines
            .iter()
            .enumerate()
            .skip(h + 1)
            .find(|(_, l)| {
                let t = l.trim();
                t.starts_with('[') && t.ends_with(']')
            })
            .map(|(i, _)| i)
            .unwrap_or(lines.len());
        for line in lines.iter_mut().take(end).skip(h + 1) {
            if let Some((k, _)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    *line = target_line.clone();
                    let mut out = lines.join(nl);
                    out.push_str(nl);
                    return out;
                }
            }
        }
        let mut insert_at = end;
        while insert_at > h + 1 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        lines.insert(insert_at, target_line);
    } else {
        while lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
            lines.pop();
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push("[python]".to_string());
        lines.push(target_line);
    }

    let mut out = lines.join(nl);
    out.push_str(nl);
    out
}

fn write_kritarc_enabled(path: &Path, key: &str, enabled: bool) -> Result<(), String> {
    let original = fs::read_to_string(path).unwrap_or_default();
    let updated = set_kritarc_enabled_text(&original, key, enabled);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 kritarc 目录失败: {e}"))?;
    }
    fs::write(path, updated.as_bytes()).map_err(|e| format!("写入 kritarc 失败: {e}"))?;
    Ok(())
}

#[allow(dead_code)]
fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kritarc_inserts_python_section_when_missing() {
        let src = "CanvasOnlyActive=false\r\nLastColorHistory=x\r\n";
        let out = set_kritarc_enabled_text(src, PLUGIN_KEY, true);
        assert!(out.contains("[python]\r\nenable_artkit_colorbridge=true\r\n"), "{out}");
        assert!(out.contains("CanvasOnlyActive=false"));
        assert!(kritarc_has_enabled(&out, PLUGIN_KEY));
    }

    #[test]
    fn kritarc_updates_existing_key_and_preserves_other_sections() {
        let src = "[General]\nA=1\n[python]\nenable_scripter=true\nenable_artkit_colorbridge=false\n\n[other]\nB=2\n";
        let out = set_kritarc_enabled_text(src, PLUGIN_KEY, true);
        assert!(out.contains("enable_artkit_colorbridge=true"));
        assert!(!out.contains("enable_artkit_colorbridge=false"));
        assert!(out.contains("enable_scripter=true"));
        assert!(out.contains("[other]\nB=2"));
        assert!(kritarc_has_enabled(&out, PLUGIN_KEY));
    }

    #[test]
    fn kritarc_adds_key_into_existing_python_section() {
        let src = "[python]\nenable_scripter=true\n[Misc]\nX=1\n";
        let out = set_kritarc_enabled_text(src, PLUGIN_KEY, true);
        let python_pos = out.find("[python]").unwrap();
        let key_pos = out.find("enable_artkit_colorbridge=true").unwrap();
        let misc_pos = out.find("[Misc]").unwrap();
        assert!(python_pos < key_pos && key_pos < misc_pos, "{out}");
        assert!(kritarc_has_enabled(&out, PLUGIN_KEY));
    }

    #[test]
    fn plugin_payload_parses_hex() {
        let v = json!({ "ok": true, "fg": "#12AB34", "bg": "#FFFFFF", "active": 0, "verified": true });
        let snap = snapshot_from_payload(&v).unwrap();
        assert_eq!(snap.hex(), "#12AB34");
        assert_eq!(snap.bg.r, 255);
        assert!(super::snapshot_from_payload(&json!({"fg":"nope"})).is_none());
    }
}