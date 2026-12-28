//! Photoshop adapter — user-level CEP panel ("ArtKit Color Bridge") + per-PID file mailboxes.
//!
//! Design (clean-room implementation):
//! - The extension lives in `%APPDATA%\Adobe\CEP\extensions\com.artkit.colorbridge`
//!   (no admin rights needed). Unsigned CEP extensions require
//!   `HKCU\Software\Adobe\CSXS.<n>\PlayerDebugMode = "1"`, which `install()` sets for every
//!   detected CSXS runtime.
//! - The hidden panel applies colours through Photoshop's ActionManager
//!   (`setd` / `FrgC` / `BckC` / `Srce=photoshopPicker`; `Exch` for swap) — the same event
//!   an in-app colour picker fires, so Photoshop's WinTab/Wacom/Huion/XP-Pen tablet context
//!   stays intact (no focus change, no synthetic mouse clicks, no lost first-stroke pressure).
//! - 2.1 multi-instance routing: every command gets a unique `operationId` and is written
//!   atomically to the target instance's own queue `cmd_<pid>.txt`. The panel acknowledges
//!   with `ack_<pid>.txt` carrying the same `operationId`; `state_<pid>.txt` carries the
//!   read-back colours plus the `operationId` that produced them. Stale receipts from an
//!   older command can never be mistaken for success.
//! - Legacy panels (installed before 2.1) only read `cmd.txt`; the writer falls back to that
//!   shared file after 700 ms without an ack, and still requires a fresh state read-back.
//! - `client_alive.txt` is refreshed by ArtKit; when ArtKit is not polling the panel stops
//!   asking ExtendScript for state.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
};

use super::winproc;
use super::{LinkSnapshot, SlotColor, WriteSpec};

pub const ADAPTER_ID: &str = "photoshop";
const EXT_ID: &str = "com.artkit.colorbridge";
const CSXS_VERSIONS: [u32; 7] = [6, 7, 8, 9, 10, 11, 12];
const HEARTBEAT_FRESH_MS: u64 = 9_000;
const CMD_TIMEOUT_MS: u64 = 5000;
const LEGACY_FALLBACK_AFTER_MS: u64 = 700;

pub struct PhotoshopLink {
    ext_dir: PathBuf,
    data_dir: PathBuf,
    diag: Vec<String>,
    last_heartbeat_log: Option<Instant>,
    last_cleanup: Option<Instant>,
    /// Last COM probe result (works even when the CEP bridge is not installed/opened).
    com_checked_ms: u128,
    com_ok: bool,
    com_snap: Option<LinkSnapshot>,
    /// Pinned (pid, creation_time) for the realtime preview session so each frame avoids
    /// enumerating all Photoshop processes / running file_version again.
    preview_instance: Option<(u32, Option<u64>)>,
    last_alive_touch: Option<Instant>,
    /// 缓存扩展安装检测，避免每帧访问文件系统。
    installed_cache: Option<(Instant, bool)>,
    inst_cache: Option<(Instant, Vec<PsInstance>)>,
    /// 缓存实例/心跳校验时间，实时预览每 250ms 复核一次，避免每帧枚举进程与 stat 心跳。
    last_target_check: Option<Instant>,
}

// --- Photoshop COM fallback -------------------------------------------------
// Photoshop exposes an out-of-process COM automation server (`Photoshop.Application`).
// When the CEP panel is missing, disabled or waiting for a heartbeat, ArtKit can still
// set/read the foreground/background colour through a short PowerShell + ExtendScript
// call. This requires nothing to be installed inside Photoshop and works with stock
// Photoshop 2020+ (including Photoshop 2026), as long as both apps run at the same
// privilege level.

fn base64_utf16le(s: &str) -> String {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(s.len() * 2 + 16);
    for u in s.encode_utf16() {
        bytes.push((u & 0xFF) as u8);
        bytes.push((u >> 8) as u8);
    }
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TBL[((n >> 18) & 63) as usize] as char);
        out.push(TBL[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TBL[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TBL[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn run_ps_jsx(jsx: &str) -> Result<String, String> {
    run_ps_jsx_timeout(jsx, std::time::Duration::from_millis(6000))
}

fn run_ps_jsx_timeout(jsx: &str, timeout: std::time::Duration) -> Result<String, String> {
    let jsx_ps = jsx.replace('\'', "''");
    // Resolve powershell.exe explicitly so a stripped PATH does not break the call.
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n\
         $ps = $null\n\
         try {{ $ps = [Runtime.InteropServices.Marshal]::GetActiveObject('Photoshop.Application') }} catch {{ }}\n\
         if (-not $ps) {{ try {{ $ps = New-Object -ComObject Photoshop.Application }} catch {{ throw '无法连接到 Photoshop COM 自动化接口（请确认 Photoshop 正在运行且与 ArtKit 权限一致）' }} }}\n\
         $jsx = '{jsx_ps}'\n\
         $r = $ps.DoJavaScript($jsx)\n\
         [Console]::Out.Write('ARTKIT:' + [string]$r)\n"
    );
    let encoded = base64_utf16le(&script);
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encoded])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("调用 Photoshop COM 失败: {e}"))?;
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "Photoshop COM 自动化超时（{}ms）：Photoshop 可能正在启动、被模态对话框阻塞或主线程繁忙",
                        timeout.as_millis()
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待 Photoshop COM 自动化失败: {e}"));
            }
        }
    };
    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut stdout_buf);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_end(&mut stderr_buf);
    }
    let stdout = String::from_utf8_lossy(&stdout_buf);
    let stderr = String::from_utf8_lossy(&stderr_buf);
    if !status.success() && stdout.is_empty() && stderr.is_empty() {
        return Err(format!("Photoshop COM 自动化进程异常退出（{status}）"));
    }
    let payload = stdout.split("ARTKIT:").nth(1).unwrap_or("").trim().to_string();
    if payload.is_empty() {
        let detail = stderr.trim();
        let fallback = stdout.trim();
        let msg = if !detail.is_empty() { detail } else if !fallback.is_empty() { fallback } else { "Photoshop COM 未返回结果" };
        return Err(msg.chars().take(260).collect());
    }
    Ok(payload)
}

fn parse_com_hex_pair(s: &str) -> Option<LinkSnapshot> {
    let mut parts = s.trim().split('|');
    let fg = parts.next()?.trim().trim_start_matches('#');
    let bg = parts.next()?.trim().trim_start_matches('#');
    let parse = |h: &str| -> Option<SlotColor> {
        if h.len() < 6 { return None; }
        let r = u8::from_str_radix(&h[0..2], 16).ok()?;
        let g = u8::from_str_radix(&h[2..4], 16).ok()?;
        let b = u8::from_str_radix(&h[4..6], 16).ok()?;
        Some(SlotColor { r, g, b, transparent: false })
    };
    Some(LinkSnapshot { fg: parse(fg)?, bg: parse(bg)?, active: 0 })
}

fn com_snapshot() -> Result<LinkSnapshot, String> {
    com_snapshot_timeout(5000)
}

fn com_snapshot_timeout(timeout_ms: u64) -> Result<LinkSnapshot, String> {
    let jsx = "var f = app.foregroundColor.rgb.hexValue; var b = app.backgroundColor.rgb.hexValue; f + '|' + b;";
    let raw = run_ps_jsx_timeout(jsx, std::time::Duration::from_millis(timeout_ms))?;
    parse_com_hex_pair(&raw).ok_or_else(|| format!("Photoshop COM 返回了无法识别的颜色：{}", raw.chars().take(80).collect::<String>()))
}

fn com_apply(spec: &WriteSpec) -> Result<LinkSnapshot, String> {
    let fg = format!("{:02X}{:02X}{:02X}", spec.rgb.r, spec.rgb.g, spec.rgb.b);
    let bg_rgb = spec.bg.unwrap_or(spec.rgb);
    let bg = format!("{:02X}{:02X}{:02X}", bg_rgb.r, bg_rgb.g, bg_rgb.b);
    let body = match spec.op.as_str() {
        "bg" => format!("var c = new SolidColor(); c.rgb.hexValue = \"{bg}\"; app.backgroundColor = c;"),
        "both" => format!(
            "var c = new SolidColor(); c.rgb.hexValue = \"{fg}\"; app.foregroundColor = c; var d = new SolidColor(); d.rgb.hexValue = \"{bg}\"; app.backgroundColor = d;"
        ),
        "swap" => "var tf = app.foregroundColor; app.foregroundColor = app.backgroundColor; app.backgroundColor = tf;".to_string(),
        _ => format!("var c = new SolidColor(); c.rgb.hexValue = \"{fg}\"; app.foregroundColor = c;"),
    };
    let jsx = format!("{body} app.foregroundColor.rgb.hexValue + '|' + app.backgroundColor.rgb.hexValue;");
    let raw = run_ps_jsx_timeout(&jsx, std::time::Duration::from_millis(6000))?;
    parse_com_hex_pair(&raw).ok_or_else(|| format!("Photoshop COM 写入后返回了无法识别的颜色：{}", raw.chars().take(80).collect::<String>()))
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PsInstance {
    pub pid: u32,
    /// Full executable path (installed path of this instance).
    pub exe: String,
    pub version: String,
    pub foreground: bool,
    pub creation_time: Option<u64>,
    pub heartbeat_age_ms: Option<u64>,
    pub connected: bool,
    pub node_fs: Option<bool>,
    pub state: Option<LinkSnapshot>,
    pub state_age_ms: Option<u64>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug)]
struct StateFile {
    snap: LinkSnapshot,
    mtime_ms: u128,
    raw: String,
    op_id: Option<String>,
}

#[derive(Clone, Debug)]
struct AckFile {
    op_id: String,
    ok: bool,
    snap: Option<LinkSnapshot>,
    message: String,
}

fn parse_snapshot_fields(parts: &[&str]) -> Option<LinkSnapshot> {
    let nums: Vec<u8> = parts.iter().filter_map(|s| s.trim().parse::<u8>().ok()).collect();
    if nums.len() != 6 {
        return None;
    }
    Some(LinkSnapshot {
        fg: SlotColor { r: nums[0], g: nums[1], b: nums[2], transparent: false },
        bg: SlotColor { r: nums[3], g: nums[4], b: nums[5], transparent: false },
        active: 0,
    })
}

/// Parse `r|g|b|r|g|b|timestamp[|operationId]` written by the panel.
fn parse_state_raw(raw: &str) -> Option<(LinkSnapshot, Option<String>)> {
    let parts: Vec<&str> = raw.trim().split('|').collect();
    if parts.len() < 6 {
        return None;
    }
    let snap = parse_snapshot_fields(&parts[..6])?;
    let op_id = parts.get(7).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Some((snap, op_id))
}

/// Parse `operationId|OK|r|g|b|r|g|b|ts` or `operationId|ERR|message`.
fn parse_ack_raw(raw: &str) -> Option<AckFile> {
    let parts: Vec<&str> = raw.trim().splitn(3, '|').collect();
    if parts.len() < 2 || parts[0].trim().is_empty() {
        return None;
    }
    let op_id = parts[0].trim().to_string();
    if parts[1].trim() == "OK" {
        let rest: Vec<&str> = parts.get(2).copied().unwrap_or("").split('|').collect();
        let snap = if rest.len() >= 6 { parse_snapshot_fields(&rest[..6]) } else { None };
        Some(AckFile { op_id, ok: true, snap, message: String::new() })
    } else {
        Some(AckFile { op_id, ok: false, snap: None, message: parts.get(2).copied().unwrap_or("").trim().to_string() })
    }
}

/// Choose the instance to talk to.
/// Priority: explicit preferred PID (alive) → foreground connected instance →
/// connected instance with freshest heartbeat → any instance (reported as not connected).
fn pick_from_instances(list: &[PsInstance], preferred: Option<u32>) -> Option<PsInstance> {
    if list.is_empty() {
        return None;
    }
    if let Some(pid) = preferred {
        if let Some(i) = list.iter().find(|x| x.pid == pid) {
            return Some(i.clone());
        }
    }
    if let Some(i) = list.iter().filter(|x| x.connected && x.foreground).min_by_key(|x| x.heartbeat_age_ms.unwrap_or(u64::MAX)) {
        return Some(i.clone());
    }
    let mut connected: Vec<&PsInstance> = list.iter().filter(|x| x.connected).collect();
    connected.sort_by_key(|x| (x.heartbeat_age_ms.unwrap_or(u64::MAX), x.pid));
    if let Some(i) = connected.first() {
        return Some((*i).clone());
    }
    let mut all: Vec<&PsInstance> = list.iter().collect();
    all.sort_by_key(|x| (x.heartbeat_age_ms.unwrap_or(u64::MAX), x.pid));
    all.first().map(|i| (*i).clone())
}

fn expected_ok(spec: &WriteSpec, snap: &LinkSnapshot) -> bool {
    let r = spec.rgb;
    match spec.op.as_str() {
        "bg" => snap.bg.r == r.r && snap.bg.g == r.g && snap.bg.b == r.b,
        "both" => {
            let bg = spec.bg.unwrap_or(r);
            snap.fg.r == r.r && snap.fg.g == r.g && snap.fg.b == r.b && snap.bg.r == bg.r && snap.bg.g == bg.g && snap.bg.b == bg.b
        }
        "swap" => true,
        _ => snap.fg.r == r.r && snap.fg.g == r.g && snap.fg.b == r.b,
    }
}

impl PhotoshopLink {
    pub fn new(data_dir: &Path) -> Self {
        let ext_dir = appdata_dir().join("Adobe").join("CEP").join("extensions").join(EXT_ID);
        Self {
            ext_dir,
            data_dir: data_dir.to_path_buf(),
            diag: Vec::new(),
            last_heartbeat_log: None,
            last_cleanup: None,
            com_checked_ms: 0,
            com_ok: false,
            com_snap: None,
            preview_instance: None,
            last_alive_touch: None,
            installed_cache: None,
            inst_cache: None,
            last_target_check: None,
        }
    }

    fn log(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        self.diag.push(format!("[ps] {m}"));
        if self.diag.len() > 120 {
            self.diag.remove(0);
        }
    }

    pub fn ext_dir(&self) -> &Path {
        &self.ext_dir
    }

    pub fn diagnostics(&self) -> Vec<String> {
        self.diag.clone()
    }

    pub fn clear_diagnostics(&mut self) {
        self.diag.clear();
    }

    pub fn is_installed(&self) -> bool {
        self.ext_dir.join("CSXS").join("manifest.xml").is_file() && self.ext_dir.join("index.html").is_file()
    }

    /// 桥接文件是否缺失或内容落后于当前内置版本（用于自动静默安装/更新）。
    pub fn needs_update(&self) -> bool {
        let manifest_ok = std::fs::read_to_string(self.ext_dir.join("CSXS").join("manifest.xml"))
            .map(|s| s == MANIFEST_XML)
            .unwrap_or(false);
        let panel_ok = std::fs::read_to_string(self.ext_dir.join("index.html"))
            .map(|s| s == PANEL_HTML)
            .unwrap_or(false);
        !(manifest_ok && panel_ok)
    }

    /// 静默自动安装/更新：本机存在 Adobe CEP 环境（扩展目录或任意 CSXS 版本）或 Photoshop 正在运行时，
    /// 若桥接缺失或过旧则直接写入，无需用户手动点击。返回是否发生了写入。
    /// 仅在 ArtKit 自己的扩展目录内写文件，不触碰其他 Adobe 插件。
    pub fn ensure_installed_silent(&mut self) -> Result<bool, String> {
        if !self.needs_update() && self.is_installed() {
            return Ok(false);
        }
        let cep_root = self.ext_dir.parent().map(|p| p.exists()).unwrap_or(false);
        let running = !winproc::find_processes(&["Photoshop.exe"]).is_empty();
        if !(cep_root || running || !detect_csxs_versions().is_empty()) {
            return Ok(false);
        }
        self.install()?;
        self.installed_cache = None;
        Ok(true)
    }

    fn is_installed_cached(&mut self) -> bool {
        if let Some((t, v)) = self.installed_cache {
            if t.elapsed() < Duration::from_millis(1500) {
                return v;
            }
        }
        let v = self.is_installed();
        self.installed_cache = Some((Instant::now(), v));
        v
    }

    fn mailbox_path(&self, name: &str) -> PathBuf {
        self.ext_dir.join(name)
    }

    /// Remove this extension's own stale mailbox files: queues/acks/heartbeats belonging to
    /// PIDs that no longer exist, leftovers older than 24 h, and `.tmp` files. Only files
    /// inside ArtKit's own extension directory are ever touched.
    pub fn cleanup_stale_files(&mut self) -> usize {
        if !self.ext_dir.is_dir() {
            return 0;
        }
        let live: Vec<u32> = winproc::find_processes(&["Photoshop.exe"]).into_iter().map(|(p, _)| p).collect();
        let mut removed = 0usize;
        let Ok(rd) = std::fs::read_dir(&self.ext_dir) else { return 0 };
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            if !(name.ends_with(".txt") || name.ends_with(".tmp")) {
                continue;
            }
            if name == "nodefs.txt" || name == "mypid.txt" || name == "client_alive.txt" {
                continue;
            }
            let path = ent.path();
            let age_old = ent
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.elapsed().ok())
                .map(|d| d.as_secs() > 24 * 3600)
                .unwrap_or(false);
            let pid_part = name.rsplit_once('_').map(|(_, r)| r.trim_end_matches(".txt")).and_then(|p| p.parse::<u32>().ok());
            let dead_pid = pid_part.map(|p| !live.contains(&p)).unwrap_or(false);
            let tmp_leftover = name.ends_with(".tmp") && ent.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|d| d.as_secs() > 30).unwrap_or(false);
            if age_old || (dead_pid && name != "heartbeat_shared.txt") || tmp_leftover {
                if std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
        }
        if removed > 0 {
            self.log(format!("清理了 {removed} 个过期的桥接临时文件"));
        }
        removed
    }

    fn maybe_cleanup(&mut self) {
        if self.last_cleanup.map(|t| t.elapsed() > Duration::from_secs(30)).unwrap_or(true) {
            self.last_cleanup = Some(Instant::now());
            let _ = self.cleanup_stale_files();
        }
    }

    /// Write the CEP extension files into the user-level extensions directory.
    /// Only ArtKit's own extension directory and its own mailbox files are modified.
    pub fn install(&mut self) -> Result<Value, String> {
        let csxs = self.ext_dir.join("CSXS");
        std::fs::create_dir_all(&csxs).map_err(|e| format!("创建扩展目录失败: {e}"))?;
        std::fs::write(csxs.join("manifest.xml"), MANIFEST_XML).map_err(|e| format!("写入 manifest 失败: {e}"))?;
        std::fs::write(self.ext_dir.join("index.html"), PANEL_HTML).map_err(|e| format!("写入面板失败: {e}"))?;
        // clear our own stale mailbox files from a previous installation
        for name in ["cmd.txt", "client_alive.txt", "error.txt", "apply_error.txt", "nodefs.txt", "mypid.txt"] {
            let _ = std::fs::remove_file(self.ext_dir.join(name));
        }
        let _ = self.cleanup_stale_files();
        let detected = detect_csxs_versions();
        let target_versions: Vec<u32> = if detected.is_empty() { CSXS_VERSIONS.to_vec() } else { detected.clone() };
        let debug_versions = enable_player_debug_mode(&target_versions);
        let verified_files = csxs.join("manifest.xml").is_file() && self.ext_dir.join("index.html").is_file();
        self.log(format!(
            "extension installed at {} (detected CSXS: {:?}, PlayerDebugMode set: {:?})",
            self.ext_dir.display(),
            detected,
            debug_versions
        ));
        Ok(json!({
            "ok": verified_files,
            "installed": verified_files,
            "extDir": self.ext_dir.to_string_lossy(),
            "csxsDetected": detected,
            "playerDebugModeVersions": debug_versions,
            "nodeFileAccess": "manifest 启用 --enable-nodejs；面板启动时写入 nodefs.txt=1 表示 Node fs 可用",
            "restartRequired": true,
            "note": "Photoshop 在启动时加载 CEP 桥接；首次安装或更新后请完全退出并重启 Photoshop。重启后桥接会在后台自动加载，不会显示浮动面板，也无需手动打开。",
        }))
    }

    /// Remove ArtKit's own extension directory only. PlayerDebugMode is left untouched
    /// (other unsigned Adobe panels may rely on it); no other Adobe plugin is modified.
    pub fn uninstall(&mut self) -> Result<Value, String> {
        if self.ext_dir.file_name().map(|n| n == EXT_ID).unwrap_or(false) && self.ext_dir.exists() {
            std::fs::remove_dir_all(&self.ext_dir).map_err(|e| format!("删除扩展目录失败: {e}"))?;
        }
        self.log(format!("extension removed from {}", self.ext_dir.display()));
        Ok(json!({ "ok": true, "installed": false, "extDir": self.ext_dir.to_string_lossy(), "note": "仅删除了 ArtKit 自己的扩展目录，未改动其他 Adobe 插件或 PlayerDebugMode 配置。" }))
    }

    fn touch_alive(&mut self) {
        if !self.is_installed_cached() {
            return;
        }
        // The CEP panel only needs a liveness timestamp fresher than 4 s. Throttle writes
        // so realtime preview does not do an extra file write on every 16 ms frame.
        let now = Instant::now();
        if let Some(prev) = self.last_alive_touch {
            if now.duration_since(prev) < Duration::from_millis(500) {
                return;
            }
        }
        self.last_alive_touch = Some(now);
        let _ = std::fs::write(self.mailbox_path("client_alive.txt"), now_ms().to_string());
    }

    fn read_state_file(&self, pid: u32) -> Option<StateFile> {
        let path = self.mailbox_path(&format!("state_{pid}.txt"));
        let raw = std::fs::read_to_string(&path).ok()?;
        let (snap, op_id) = parse_state_raw(&raw)?;
        let mtime_ms = std::fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
        Some(StateFile { snap, mtime_ms, raw, op_id })
    }

    fn read_ack_file(&self, pid: u32) -> Option<AckFile> {
        let raw = std::fs::read_to_string(self.mailbox_path(&format!("ack_{pid}.txt"))).ok()?;
        parse_ack_raw(&raw)
    }

    /// 等待面板写出第一份 state 文件（仅当文件暂不存在时短轮询；已有文件立即返回）。
    /// 旧版 CEP/Photoshop 2020 上 CEP 引擎启动比心跳慢 20~80ms，直接读会误报“尚未写出状态”。
    fn wait_state_file(&self, pid: u32, timeout_ms: u64) -> Option<StateFile> {
        if let Some(st) = self.read_state_file(pid) {
            return Some(st);
        }
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(12));
            if let Some(st) = self.read_state_file(pid) {
                return Some(st);
            }
        }
        None
    }

    /// 当前是否有可用连接（CEP 心跳或已就绪的 COM 自动化）。不触发耗时的 COM 探测，
/// 可在 400ms 的状态轮询与后台自动附加中使用；Photoshop 退出后自动清掉旧 COM 状态。
    pub fn connected_live(&mut self) -> bool {
        let running = !winproc::find_processes(&["Photoshop.exe"]).is_empty();
        if !running {
            self.com_ok = false;
            self.com_snap = None;
            return false;
        }
        if self.instances().iter().any(|i| i.connected) {
            return true;
        }
        self.com_ok
    }

    pub fn instances(&mut self) -> Vec<PsInstance> {
        if let Some((at, cached)) = &self.inst_cache {
            if at.elapsed() < Duration::from_millis(150) {
                return cached.clone();
            }
        }
        let found = winproc::find_processes(&["Photoshop.exe"]);
        let fg = winproc::foreground_pid();
        let installed = self.is_installed();
        let mut version_cache: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let mut out = Vec::new();
        let multi = found.len() > 1;
        for (pid, exe) in found {
            let version = version_cache.entry(exe.clone()).or_insert_with(|| winproc::file_version(&exe)).clone();
            let mut inst = PsInstance {
                pid,
                exe,
                version,
                foreground: fg == pid,
                creation_time: winproc::process_creation_time(pid),
                heartbeat_age_ms: None,
                connected: false,
                node_fs: None,
                state: None,
                state_age_ms: None,
                last_error: None,
            };
            if installed {
                if let Ok(meta) = std::fs::metadata(self.mailbox_path(&format!("heartbeat_{pid}.txt"))) {
                    if let Ok(modified) = meta.modified() {
                        if let Ok(age) = std::time::SystemTime::now().duration_since(modified) {
                            let age_ms = age.as_millis() as u64;
                            inst.heartbeat_age_ms = Some(age_ms);
                            inst.connected = age_ms < HEARTBEAT_FRESH_MS;
                        }
                    }
                }
                if let Ok(text) = std::fs::read_to_string(self.mailbox_path("nodefs.txt")) {
                    inst.node_fs = Some(text.trim() == "1");
                }
                if let Some(st) = self.read_state_file(pid) {
                    inst.state = Some(st.snap);
                    inst.state_age_ms = Some(now_ms().saturating_sub(st.mtime_ms) as u64);
                }
                let err_file = self.mailbox_path(&format!("apply_error_{pid}.txt"));
                let legacy_err = if multi { None } else { Some(self.mailbox_path("apply_error.txt")) };
                let err_text = std::fs::read_to_string(&err_file).ok().or_else(|| legacy_err.and_then(|p| std::fs::read_to_string(p).ok()));
                if let Some(t) = err_text {
                    let t = t.trim();
                    if !t.is_empty() {
                        inst.last_error = Some(t.to_string());
                    }
                }
            }
            out.push(inst);
        }
        self.inst_cache = Some((Instant::now(), out.clone()));
        out
    }

    fn pick_instance(&mut self, preferred: Option<u32>) -> Option<PsInstance> {
        let list = self.instances();
        pick_from_instances(&list, preferred)
    }

    /// Probe Photoshop's COM automation server, caching the result briefly so status polling
    /// stays cheap. Returns true when the stock COM interface responded.
    fn com_probe(&mut self, max_age_ms: u64) -> bool {
        let now = now_ms();
        if self.com_checked_ms > 0 && now.saturating_sub(self.com_checked_ms) < max_age_ms as u128 {
            return self.com_ok;
        }
        self.com_checked_ms = now;
        // 状态轮询必须快速返回：Photoshop 被启动画面/模态框阻塞时 COM 调用会一直挂起，
        // 这里给 700ms 硬超时（进程会被杀掉），并把失败结果缓存 8 秒。
        match com_snapshot_timeout(700) {
            Ok(snap) => {
                if !self.com_ok {
                    self.log("Photoshop COM automation available (no CEP bridge needed)");
                }
                self.com_ok = true;
                self.com_snap = Some(snap);
                true
            }
            Err(e) => {
                if self.com_ok {
                    self.log(format!("Photoshop COM probe failed: {e}"));
                }
                self.com_ok = false;
                self.com_snap = None;
                false
            }
        }
    }

    pub fn status(&mut self) -> Value {
        self.maybe_cleanup();
        let installed = self.is_installed();
        let csxs_detected = detect_csxs_versions();
        let debug_enabled: Vec<u32> = csxs_detected.iter().copied().filter(|v| player_debug_enabled(*v)).collect();
        let instances = self.instances();
        let running = !instances.is_empty();
        let cep_connected = instances.iter().any(|i| i.connected);
        let com_connected = if running && !cep_connected {
            self.com_probe(8000)
        } else {
            if !running {
                self.com_ok = false;
            }
            false
        };
        let connected = cep_connected || com_connected;
        let picked = pick_from_instances(&instances, None);
        let state = if !running {
            if installed || self.com_ok { "not_running" } else { "not_installed" }
        } else if connected {
            "connected"
        } else if installed {
            "waiting_panel"
        } else {
            "waiting_panel"
        };
        let message = match state {
            "not_installed" => "ArtKit 会在后台自动安装 Photoshop 桥接扩展（无需手动点击）。写入后首次启动 Photoshop 即可在后台加载；在此之前 ArtKit 也会优先使用系统自带的 COM 自动化连接。",
            "not_running" => "Photoshop 当前未运行；启动 Photoshop 后会自动连接（可直接使用 COM 自动化，无需安装桥接）。",
            "connected" if cep_connected => "已连接：Photoshop 的 ArtKit 桥接面板正在上报心跳，颜色可双向同步。",
            "connected" => "已连接：通过 Photoshop 自带的 COM 自动化接口直接读写前景色，无需安装任何扩展。",
            _ => "检测到 Photoshop 进程，但 COM 自动化未响应，桥接面板也没有心跳。桥接扩展会由 ArtKit 自动写入，请完全退出并重启 Photoshop；同时确认 Photoshop 与 ArtKit 权限一致（都以普通身份或都以管理员身份运行）。",
        };
        let connection_method = if !running { "none" } else if cep_connected { "cep" } else if com_connected { "com" } else { "none" };
        let self_elevated = winproc::is_self_elevated();
        let target_elevated = picked.as_ref().and_then(|i| winproc::process_is_elevated(i.pid));
        let admin_mismatch = target_elevated.map(|t| t != self_elevated);
        json!({
            "id": ADAPTER_ID,
            "name": "Adobe Photoshop",
            "state": state,
            "connected": connected,
            "connectionMethod": connection_method,
            "installed": installed,
            "running": running,
            "extensionInstalled": installed,
            "extensionLoaded": cep_connected,
            "extensionDir": self.ext_dir.to_string_lossy(),
            "cepDir": self.ext_dir.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
            "csxsDetected": csxs_detected,
            "playerDebugModeVersions": debug_enabled,
            "nodeFileAccess": instances.first().and_then(|i| i.node_fs),
            "version": picked.as_ref().map(|i| i.version.clone()),
            "targetPid": picked.as_ref().map(|i| i.pid),
            "foregroundPid": instances.iter().find(|i| i.foreground).map(|i| i.pid),
            "selfElevated": self_elevated,
            "targetElevated": target_elevated,
            "adminMismatch": admin_mismatch,
            "instances": instances,
            "message": message,
            "capabilities": {
                "foreground": true, "background": true, "transparent": false,
                "swap": true, "multiInstance": true, "perInstanceQueue": true,
                "method": "COM 自动化（Photoshop.Application + DoJavaScript，免安装）+ 可选 CEP 桥接面板",
                "fallback": "CEP 面板 / ExtendScript + 剪贴板辅助"
            },
            "diagnostics": self.diag.iter().rev().take(12).cloned().collect::<Vec<_>>(),
        })
    }

    pub fn connect(&mut self, preferred_pid: Option<u32>) -> Result<Value, String> {
        self.maybe_cleanup();
        self.touch_alive();
        let mut inst = self.pick_instance(preferred_pid).ok_or_else(|| "未检测到正在运行的 Photoshop 进程".to_string())?;
        if inst.connected {
            // 所有版本通用：CEP 面板在后台线程里稍后才会写出第一份 state_<pid>.txt
            // （Photoshop 2020 首次附加尤其明显）。这里最多等 600ms 拿到首帧状态，
            // 避免刚连接就报“桥接面板尚未写出颜色状态”。
            let waited = self.wait_state_file(inst.pid, 600);
            let state = waited.map(|s| s.snap);
            self.log(format!("connected to pid {} (v{}, foreground={})", inst.pid, inst.version, inst.foreground));
            return Ok(json!({ "ok": true, "connected": true, "method": "cep", "pid": inst.pid, "version": inst.version, "state": state }));
        }
        // No CEP heartbeat: try Photoshop's built-in COM automation (nothing to install).
        match com_snapshot_timeout(5000) {
            Ok(snap) => {
                self.com_checked_ms = now_ms();
                self.com_ok = true;
                self.com_snap = Some(snap.clone());
                self.log(format!("connected to pid {} via COM automation", inst.pid));
                Ok(json!({
                    "ok": true, "connected": true, "method": "com", "pid": inst.pid,
                    "version": inst.version, "snapshot": snapshot_json(&snap),
                }))
            }
            Err(e) => Err(format!(
                "Photoshop (pid {}) 已运行，但 COM 自动化无法响应，CEP 桥接也没有心跳：{e}。请确认 Photoshop 已完全启动、与 ArtKit 权限一致，并完全退出后重启 Photoshop 以加载自动安装的桥接。",
                inst.pid
            )),
        }
    }

    pub fn read(&mut self, preferred_pid: Option<u32>) -> Result<(u32, LinkSnapshot), String> {
        self.touch_alive();
        let inst = self.pick_instance(preferred_pid).ok_or_else(|| "未检测到正在运行的 Photoshop".to_string())?;
        if inst.connected {
            let mut st = match self.wait_state_file(inst.pid, 450) {
                Some(s) => s,
                None => return Err("桥接面板尚未写出颜色状态（CEP 面板可能仍在启动，请稍后重试）".to_string()),
            };
            // 状态文件旧（面板空闲时 CEP 约 2.5s 才刷一次）只立即重读一次文件即可；
            // 旧逻辑先 sleep 60ms 再读旧文件并立刻 break，每次空闲 poll 白等 60ms+。
            if now_ms().saturating_sub(st.mtime_ms) > 700 {
                if let Some(s) = self.read_state_file(inst.pid) {
                    st = s;
                }
            }            return Ok((inst.pid, st.snap));
        }
        // CEP panel not available: read directly through COM automation.
        match com_snapshot_timeout(2500) {
            Ok(snap) => {
                self.com_checked_ms = now_ms();
                self.com_ok = true;
                self.com_snap = Some(snap.clone());
                Ok((inst.pid, snap))
            }
            Err(e) => Err(format!("Photoshop COM 回读失败：{e}")),
        }
    }

    /// 取消实时预览时抓取目标实例当前颜色，用于取消后恢复原色。只读状态文件，不等待
    /// 面板下一轮刷新（避免把 800ms 等待带进取色取消/关闭流程）；若没有 CEP 心跳或状态
    /// 文件则返回 None，由上层如实跳过恢复。
    pub fn preview_snapshot(&mut self, preferred_pid: Option<u32>) -> Option<LinkSnapshot> {
        self.touch_alive();
        let inst = self.pick_instance(preferred_pid)?;
        if let Some(want) = preferred_pid {
            if inst.pid != want {
                return None;
            }
        }
        if !inst.connected {
            return None;
        }
        self.read_state_file(inst.pid).map(|s| s.snap)
    }

    /// Remove any unconsumed preview command queued for the target instance so it can never
    /// be applied by the CEP panel after the picker session has ended.
    pub fn cancel_preview(&mut self, pid: Option<u32>) {
        let pid = pid.or_else(|| self.preview_instance.map(|(p, _)| p));
        self.preview_instance = None;
        self.last_target_check = None;
        if let Some(pid) = pid {
            let _ = std::fs::remove_file(self.mailbox_path(&format!("cmd_{pid}.txt")));
        }
    }

    fn write_cmd_atomic(&mut self, file_name: &str, content: &str, op_id: &str) -> Result<(), String> {
        let tmp = self.mailbox_path(&format!("{file_name}.{op_id}.tmp"));
        std::fs::write(&tmp, content).map_err(|e| format!("写入命令失败: {e}"))?;
        let target = self.mailbox_path(file_name);
        let mut last_err = String::new();
        // CEP 面板可能在同一瞬间读 cmd 文件；Windows 文件共享冲突时短暂重试，避免单次
        // rename 失败让实时预览掉帧或让最终确认回退到较慢的 COM 路径。
        for attempt in 0..5 {
            match std::fs::rename(&tmp, &target) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = e.to_string();
                    if attempt < 4 {
                        std::thread::sleep(std::time::Duration::from_millis(1 + attempt as u64));
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&tmp);
        Err(format!("写入命令失败: {last_err}"))
    }

    /// Send the colour command to the picked instance and verify it.
    ///
    /// Returns a JSON result whose `status` is one of:
    /// `verified` (ack matched the operationId AND fresh state read-back matches),
    /// `sent_unverified` (ack OK but state did not (yet) confirm the colour),
    /// and returns `Err` when nothing could be delivered (not installed / panel down / timeout).
    pub fn write(&mut self, preferred_pid: Option<u32>, spec: &WriteSpec) -> Result<Value, String> {
        self.maybe_cleanup();
        self.touch_alive();
        let inst = self.pick_instance(preferred_pid).ok_or_else(|| "未检测到正在运行的 Photoshop".to_string())?;
        let mut cep_err: Option<String> = None;
        if inst.connected && self.is_installed() {
            match self.write_via_cep(Some(inst.pid), spec) {
                Ok(v) => return Ok(v),
                Err(e) => {
                    // CEP 已经取走命令但 Photoshop 主线程短暂繁忙（等待回执超时）时，命令行仍在其队列里，
                    // 这时再并发走 COM 会与 CEP 争抢 Photoshop 主线程并额外阻塞 6 秒；直接如实返回让上层重试。
                    if e.contains("等待 Photoshop 回执超时") {
                        self.log(format!("CEP write timed out waiting for Photoshop; skip COM fallback to avoid contention: {e}"));
                        return Err(format!("CEP：{e}"));
                    }
                    self.log(format!("CEP write failed, trying COM automation: {e}"));
                    cep_err = Some(e);
                }
            }
        }
        // COM fallback: works on stock Photoshop without installing or opening any panel.
        // COM cannot select a specific Photoshop process when several are running; refuse the
        // fallback instead of risking writing into a different instance than the pinned target.
        if preferred_pid.is_some() {
            let ps_count = winproc::find_processes(&["Photoshop.exe"]).len();
            if ps_count > 1 {
                return Err("检测到多个 Photoshop 实例且 CEP 桥接不可用；为避免写入错误实例，已拒绝 COM 回退".into());
            }
        }
        let op_id = super::super::injection::next_operation_id("ps-com");
        match com_apply(spec) {
            Ok(snap) => {
                let verified = expected_ok(spec, &snap);
                self.com_checked_ms = now_ms();
                self.com_ok = true;
                self.com_snap = Some(snap.clone());
                let status = if verified { "verified" } else { "sent_unverified" };
                let message = if verified {
                    "已写入 Photoshop 并回读校验一致"
                } else {
                    "Photoshop 已执行写入，但回读颜色与目标不一致"
                };
                self.log(format!("write {} -> pid {} via COM status={status} fg={}", spec.op, inst.pid, hex_of(&snap.fg)));
                Ok(json!({
                    "ok": verified,
                    "status": status,
                    "success": verified,
                    "sent": true,
                    "applied": true,
                    "verified": verified,
                    "operationId": op_id,
                    "adapterId": ADAPTER_ID,
                    "targetPid": inst.pid,
                    "pid": inst.pid,
                    "mode": "com-automation",
                    "snapshot": snapshot_json(&snap),
                    "message": message,
                }))
            }
            Err(e) => {
                let cep_part = cep_err.map(|c| format!("CEP：{c}；")).unwrap_or_default();
                Err(format!("{cep_part}Photoshop COM 自动化写入失败：{e}"))
            }
        }
    }

    /// 实时预览专用：只做一次原子投递到当前实例的 per-PID 命令文件，不删 ack、不读 state、
    /// 不等待回执。CEP 面板每 16ms 消费一次队列；后到的颜色通过原子 rename 覆盖旧命令，
    /// 天然实现“最新值优先”。最终确认仍走 `write()` 的完整回执 + 状态回读校验。
    pub fn preview_write(&mut self, preferred_pid: Option<u32>, spec: &WriteSpec) -> Result<Value, String> {
        if !self.is_installed_cached() {
            return Err("Photoshop 桥接扩展尚未安装".into());
        }
        self.touch_alive();
        // Fast path: reuse the previously validated instance (pid + process creation time).
        // Full process/heartbeat revalidation is throttled to 250ms instead of running on every
        // frame; first frame, target change, restart or write failure re-enumerates immediately.
        let now = Instant::now();
        let check_due = self.last_target_check.map(|t| now.duration_since(t) >= Duration::from_millis(250)).unwrap_or(true);
        let cached = self.preview_instance.as_ref().and_then(|(pid, created)| {
            if preferred_pid.map(|want| want != *pid).unwrap_or(false) {
                return None;
            }
            if !check_due {
                return Some(*pid);
            }
            if !winproc::process_exists(*pid) {
                return None;
            }
            if let Some(ct) = created {
                if winproc::process_creation_time(*pid) != Some(*ct) {
                    return None;
                }
            }
            let fresh = std::fs::metadata(self.mailbox_path(&format!("heartbeat_{pid}.txt")))
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
                .map(|age| age.as_millis() < HEARTBEAT_FRESH_MS as u128)
                .unwrap_or(false);
            if !fresh {
                return None;
            }
            Some(*pid)
        });
        let pid = if let Some(pid) = cached {
            if check_due {
                self.last_target_check = Some(now);
            }
            pid
        } else {
            if self.preview_instance.is_some() && check_due {
                // Cached instance became invalid (panel heartbeat stale / process gone).
                self.preview_instance = None;
                self.last_target_check = Some(now);
                return Err("Photoshop 桥接面板未响应（等待心跳）".into());
            }
            let inst = self.pick_instance(preferred_pid).ok_or_else(|| "未检测到正在运行的 Photoshop".to_string())?;
            if let Some(want) = preferred_pid {
                if inst.pid != want {
                    return Err(format!("目标 Photoshop 实例（PID {want}）已退出，未改写到其他实例"));
                }
            }
            if !inst.connected {
                return Err("Photoshop 桥接面板未响应（等待心跳）".into());
            }
            self.preview_instance = Some((inst.pid, inst.creation_time));
            self.last_target_check = Some(now);
            inst.pid
        };
        let op_id = super::super::injection::next_operation_id("psp");
        let cmd = match spec.op.as_str() {
            "bg" => format!("{op_id}|{pid}|1|{}|{}|{}", spec.rgb.r, spec.rgb.g, spec.rgb.b),
            "both" => {
                let bg = spec.bg.unwrap_or(spec.rgb);
                format!("{op_id}|{pid}|2|{}|{}|{}|{}|{}|{}", spec.rgb.r, spec.rgb.g, spec.rgb.b, bg.r, bg.g, bg.b)
            }
            "swap" => format!("{op_id}|{pid}|swap"),
            _ => format!("{op_id}|{pid}|0|{}|{}|{}", spec.rgb.r, spec.rgb.g, spec.rgb.b),
        };
        if let Err(e) = self.write_cmd_atomic(&format!("cmd_{pid}.txt"), &cmd, &op_id) {
            // Force immediate revalidation on the next frame after an I/O failure.
            self.preview_instance = None;
            self.last_target_check = None;
            return Err(e);
        }
        Ok(json!({
            "ok": true,
            "status": "sent",
            "sent": true,
            "applied": false,
            "verified": false,
            "operationId": op_id,
            "targetPid": pid,
            "mode": "cep-preview",
            "message": "已投递到 Photoshop CEP 队列",
        }))
    }

    /// Send the colour command over the CEP bridge and verify it.
    fn write_via_cep(&mut self, preferred_pid: Option<u32>, spec: &WriteSpec) -> Result<Value, String> {
        if !self.is_installed() {
            return Err("Photoshop 桥接扩展尚未安装".into());
        }
        self.touch_alive();
        let inst = self.pick_instance(preferred_pid).ok_or_else(|| "未检测到正在运行的 Photoshop".to_string())?;
        if let Some(want) = preferred_pid {
            if inst.pid != want {
                return Err(format!("目标 Photoshop 实例（PID {want}）已退出，未向其他实例发送命令"));
            }
        }
        if !inst.connected {
            return Err("Photoshop 桥接面板未响应（等待心跳）".into());
        }
        let pid = inst.pid;
        // The panel must agree with the OS on who this instance is: a reused PID with an
        // old heartbeat for another process must not receive commands.
        if !winproc::find_processes(&["Photoshop.exe"]).iter().any(|(p, _)| *p == pid) {
            return Err(format!("目标 Photoshop 实例（PID {pid}）已退出，未发送命令"));
        }
        let before = self.read_state_file(pid);
        let before_mtime = before.as_ref().map(|s| s.mtime_ms).unwrap_or(0);
        let op_id = super::super::injection::next_operation_id("ps");
        // 预览已经把目标色写进 Photoshop（状态文件是最新且与目标一致）时，最终确认直接回读校验即可，
        // 不再把同一条 setd 重复投递给 Photoshop 主线程，最终确认从 ~30ms 降到 1ms 级。
        if spec.op != "swap" {
            if let Some(b) = &before {
                if expected_ok(spec, &b.snap) && now_ms().saturating_sub(b.mtime_ms) <= 1500 {
                    self.log(format!("write {} -> pid {pid}: already applied by preview, skip duplicate setd", spec.op));
                    return Ok(json!({
                        "ok": true,
                        "status": "verified",
                        "success": true,
                        "sent": false,
                        "applied": true,
                        "verified": true,
                        "operationId": op_id,
                        "adapterId": ADAPTER_ID,
                        "targetPid": pid,
                        "pid": pid,
                        "snapshot": snapshot_json(&b.snap),
                        "message": "Photoshop 当前颜色已是目标色（预览已落地），已回读校验",
                    }));
                }
            }
        }
        let cmd = match spec.op.as_str() {
            "bg" => format!("{op_id}|{pid}|1|{}|{}|{}", spec.rgb.r, spec.rgb.g, spec.rgb.b),
            "both" => {
                let bg = spec.bg.unwrap_or(spec.rgb);
                format!("{op_id}|{pid}|2|{}|{}|{}|{}|{}|{}", spec.rgb.r, spec.rgb.g, spec.rgb.b, bg.r, bg.g, bg.b)
            }
            "swap" => format!("{op_id}|{pid}|swap"),
            _ => format!("{op_id}|{pid}|0|{}|{}|{}", spec.rgb.r, spec.rgb.g, spec.rgb.b),
        };
        // clear a stale ack for this pid so it can't be matched against the new operationId
        let _ = std::fs::remove_file(self.mailbox_path(&format!("ack_{pid}.txt")));
        let _ = std::fs::remove_file(self.mailbox_path(&format!("apply_error_{pid}.txt")));
        self.write_cmd_atomic(&format!("cmd_{pid}.txt"), &cmd, &op_id)?;
        let sent_at = Instant::now();
        let mut legacy_written = false;
        let mut ack: Option<AckFile> = None;
        let mut fresh_state: Option<StateFile> = None;
        while sent_at.elapsed() < Duration::from_millis(CMD_TIMEOUT_MS) {
            // CEP 面板每 2ms 检查一次命令队列；后端用 1ms 轮询尽快取走回执，避免固定等待放大延迟。
            std::thread::sleep(Duration::from_millis(1));
            if let Some(a) = self.read_ack_file(pid) {
                if a.op_id == op_id {
                    ack = Some(a);
                    break;
                }
            }
            if let Some(st) = self.read_state_file(pid) {
                // Only accept a state that proves OUR operation finished. Previously any state
                // bump broke the wait loop, including the last in-flight preview finishing just
                // after the final command was queued; that also removed the final cmd file
                // before the panel could read it. Require our operationId (new panel) or, for
                // legacy panels that omit op_id, a strictly newer matching expected colour.
                let ours = st.op_id.as_deref() == Some(op_id.as_str());
                let legacy_match = st.op_id.is_none()
                    && st.mtime_ms > before_mtime
                    && expected_ok(spec, &st.snap);
                if ours || legacy_match {
                    fresh_state = Some(st);
                    // If the panel is new it writes an ack right after the state; poll briefly
                    // for the matching operationId instead of sleeping a fixed 45 ms.
                    let ack_wait = Instant::now();
                    loop {
                        if let Some(a) = self.read_ack_file(pid) {
                            if a.op_id == op_id {
                                ack = Some(a);
                                break;
                            }
                        }
                        if ack_wait.elapsed() >= Duration::from_millis(30) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    break;
                }
            }
            // Old panel fallback: it only reads the shared cmd.txt.
            if !legacy_written && !self.mailbox_path(&format!("cmd_{pid}.txt")).exists() && sent_at.elapsed() >= Duration::from_millis(LEGACY_FALLBACK_AFTER_MS) {
                legacy_written = true;
                let _ = self.write_cmd_atomic("cmd.txt", &cmd, &op_id);
            }
        }
        // clean up our queue file if the panel did not consume it (so it can't re-fire later)
        let queue_file = self.mailbox_path(&format!("cmd_{pid}.txt"));
        if queue_file.exists() {
            let _ = std::fs::remove_file(&queue_file);
        }
        let err_note = std::fs::read_to_string(self.mailbox_path(&format!("apply_error_{pid}.txt")))
            .ok()
            .filter(|t| !t.trim().is_empty())
            .or_else(|| {
                if winproc::find_processes(&["Photoshop.exe"]).len() > 1 {
                    None
                } else {
                    std::fs::read_to_string(self.mailbox_path("apply_error.txt")).ok().filter(|t| !t.trim().is_empty())
                }
            });

        if let Some(a) = &ack {
            if !a.ok {
                let msg = if a.message.is_empty() { "Photoshop 脚本执行失败".to_string() } else { a.message.clone() };
                self.log(format!("write {} -> pid {pid}: script error: {msg}", spec.op));
                return Err(format!("Photoshop 脚本执行失败: {msg}"));
            }
        }
        let state_after = fresh_state.or_else(|| self.read_state_file(pid).filter(|s| s.mtime_ms > before_mtime));
        let (applied, verified) = match (&state_after, &ack) {
            (Some(st), ack_ok) => {
                let op_matches = st.op_id.as_deref() == Some(op_id.as_str()) || ack_ok.as_ref().map(|a| a.op_id == op_id && a.ok).unwrap_or(false) || st.op_id.is_none();
                let matches = expected_ok(spec, &st.snap);
                (op_matches, op_matches && matches)
            }
            (None, Some(a)) if a.ok => (true, false),
            _ => (false, false),
        };
        if ack.is_none() && state_after.is_none() {
            let msg = err_note.unwrap_or_else(|| format!("等待 Photoshop 回执超时（{}ms，operationId={op_id}）", CMD_TIMEOUT_MS));
            self.log(format!("write {} -> pid {pid} failed: {msg}", spec.op));
            return Err(msg);
        }
        let snap = state_after.as_ref().map(|s| s.snap.clone()).or_else(|| ack.as_ref().and_then(|a| a.snap.clone()));
        let status = if verified {
            "verified"
        } else if applied {
            "sent_unverified"
        } else {
            "needs_confirmation"
        };
        let message = if verified {
            "已写入 Photoshop 并回读校验一致"
        } else if applied {
            "Photoshop 回执已确认，但颜色状态尚未回读一致（稍后会自动刷新）"
        } else {
            "命令已发送，但尚未收到对应回执或回读状态"
        };
        self.log(format!("write {} -> pid {pid} status={status} fg={:?}", spec.op, snap.as_ref().map(|s| hex_of(&s.fg))));
        Ok(json!({
            "ok": verified,
            "status": status,
            "success": verified,
            "sent": true,
            "applied": applied,
            "verified": verified,
            "operationId": op_id,
            "adapterId": ADAPTER_ID,
            "targetPid": pid,
            "pid": pid,
            "snapshot": snap.as_ref().map(snapshot_json),
            "message": message,
        }))
    }

    /// Ask Photoshop to take keyboard focus back (used when returning from a pick).
    pub fn request_focus(&mut self, pid: Option<u32>) {
        if let Some(inst) = self.pick_instance(pid) {
            let _ = std::fs::write(self.mailbox_path(&format!("focus_{}.txt", inst.pid)), "1");
        }
    }
}

pub fn snapshot_json(s: &LinkSnapshot) -> Value {
    json!({
        "fg": { "r": s.fg.r, "g": s.fg.g, "b": s.fg.b, "transparent": s.fg.transparent, "hex": hex_of(&s.fg) },
        "bg": { "r": s.bg.r, "g": s.bg.g, "b": s.bg.b, "transparent": s.bg.transparent, "hex": hex_of(&s.bg) },
        "active": s.active,
    })
}

fn hex_of(c: &SlotColor) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

fn appdata_dir() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Enumerate `HKCU\Software\Adobe\CSXS.<n>` subkeys actually present on this machine.
fn detect_csxs_versions() -> Vec<u32> {
    unsafe {
        let sub = wide("Software\\Adobe");
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE, &mut key).0 != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for idx in 0..256u32 {
            let mut name = [0u16; 64];
            let mut len = name.len() as u32;
            let rc = RegEnumKeyExW(key, idx, windows::core::PWSTR(name.as_mut_ptr()), &mut len, None, windows::core::PWSTR::null(), None, None);
            if rc.0 != 0 {
                break;
            }
            let s = String::from_utf16_lossy(&name[..len as usize]);
            if let Some(rest) = s.strip_prefix("CSXS.") {
                if let Ok(v) = rest.parse::<u32>() {
                    out.push(v);
                }
            }
        }
        let _ = RegCloseKey(key);
        out.sort();
        out.dedup();
        out
    }
}

fn player_debug_enabled(ver: u32) -> bool {
    unsafe {
        let sub = wide(&format!("Software\\Adobe\\CSXS.{ver}"));
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_QUERY_VALUE, &mut key).0 != 0 {
            return false;
        }
        let name = wide("PlayerDebugMode");
        let mut buf = [0u8; 64];
        let mut len = buf.len() as u32;
        let mut ty = REG_VALUE_TYPE::default();
        let rc = RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, Some(&mut ty), Some(buf.as_mut_ptr()), Some(&mut len));
        let _ = RegCloseKey(key);
        if rc.0 != 0 {
            return false;
        }
        let u16s: Vec<u16> = buf[..(len as usize).min(buf.len())].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let s = String::from_utf16_lossy(&u16s);
        s.trim_matches('\0').trim() == "1"
    }
}

/// Create `HKCU\Software\Adobe\CSXS.<n>` and set PlayerDebugMode = "1" for each version.
fn enable_player_debug_mode(versions: &[u32]) -> Vec<u32> {
    let mut set = Vec::new();
    for ver in versions {
        let sub = wide(&format!("Software\\Adobe\\CSXS.{ver}"));
        let name = wide("PlayerDebugMode");
        let value = wide("1");
        unsafe {
            let mut key = HKEY::default();
            let rc = RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None);
            if rc.0 == 0 {
                let bytes = std::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2);
                let rc2 = RegSetValueExW(key, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes));
                let _ = RegCloseKey(key);
                if rc2.0 == 0 {
                    set.push(*ver);
                }
            }
        }
    }
    set
}

const MANIFEST_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>
<ExtensionManifest xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" ExtensionBundleId="com.artkit.colorbridge" ExtensionBundleName="ArtKit Color Bridge" ExtensionBundleVersion="2.3.0" Version="7.0">
  <ExtensionList>
    <Extension Id="com.artkit.colorbridge" Version="2.2.0"/>
  </ExtensionList>
  <ExecutionEnvironment>
    <HostList>
      <Host Name="PHXS" Version="[16.0,99.9]"/>
      <Host Name="PHSP" Version="[16.0,99.9]"/>
    </HostList>
    <LocaleList>
      <Locale Code="All"/>
    </LocaleList>
    <RequiredRuntimeList>
      <RequiredRuntime Name="CSXS" Version="6.0"/>
    </RequiredRuntimeList>
  </ExecutionEnvironment>
  <DispatchInfoList>
    <Extension Id="com.artkit.colorbridge">
      <DispatchInfo>
        <Resources>
          <MainPath>./index.html</MainPath>
          <CEFCommandLine>
            <Parameter>--enable-nodejs</Parameter>
            <Parameter>--disable-background-timer-throttling</Parameter>
          </CEFCommandLine>
        </Resources>
        <Lifecycle>
          <!-- 后台桥接面板不自动显示：PS 2020（CEP 9）会忽略 1×1 窗口尺寸，在左上角露出一个
               “ArtKit Color Bridge”浮动小窗并可能抢走焦点/遮挡点击；改为 applicationActivate
               触发后台加载后，CEP 仍会启动引擎执行桥接脚本，但不会创建可见面板。 -->
          <AutoVisible>false</AutoVisible>
          <StartOn>
            <Event>applicationActivate</Event>
          </StartOn>
        </Lifecycle>
        <UI>
          <Type>Custom</Type>
          <Menu>ArtKit Color Bridge</Menu>
          <Geometry>
            <Size>
              <Height>1</Height>
              <Width>1</Width>
            </Size>
          </Geometry>
        </UI>
      </DispatchInfo>
    </Extension>
  </DispatchInfoList>
</ExtensionManifest>
"#;

/// Hidden panel (2.1): per-instance command queue `cmd_<pid>.txt`, `operationId` echo in
/// `ack_<pid>.txt` / `state_<pid>.txt`, atomic temp+rename writes, legacy `cmd.txt` fallback,
/// stale-file cleanup. Uses Node's `fs` so the mailbox check never enters Photoshop's
/// single-threaded ExtendScript engine unless there is an actual write or a state read is due.
const PANEL_HTML: &str = r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>ArtKit Color Bridge</title><style>body{margin:0;background:transparent}</style></head>
<body>
<script>
(function () {
  var dir = '';
  try {
    dir = window.__adobe_cep__.getSystemPath('extension');
    if (String(dir).indexOf('file:///') === 0) { dir = String(dir).slice(8); }
    try { dir = decodeURIComponent(dir); } catch (e) {}
  } catch (e) {}
  dir = String(dir).replace(/\\/g, '/');
  var fs = null;
  try { fs = require('fs'); } catch (e) { fs = null; }
  if (!fs || typeof fs.readFileSync !== 'function') {
    try {
      var probe = new File(dir + '/nodefs.txt'); probe.open('w'); probe.write('0'); probe.close();
    } catch (e) {}
    return;
  }
  try { fs.writeFileSync(dir + '/nodefs.txt', '1'); } catch (e) {}
  var myPid = '';
  var lastParsed = null;
  var nodePidTries = 0;
  var detectLog = [];
  var startedAt = Date.now();
  var lastOpId = '';
  var lastStateRaw = '';
  var lastCmdMtime = 0;
  var stateMisses = 0;
  var ticks = 0;
  // Only one ExtendScript apply may be in flight: previews arrive faster than Photoshop
  // can execute them, so a second evalScript would queue behind the first and build a
  // backlog (delaying final confirmation). While busy the newest cmd_<pid>.txt stays in
  // the mailbox and is picked up on the next tick after the in-flight apply finishes.
  var applying = false;
  var lastApplyAt = 0;
  function nowMs() { return Date.now(); }
  function evalScript(script, cb) {
    try { window.__adobe_cep__.evalScript(script, function (r) { if (cb) cb(r); }); }
    catch (e) { if (cb) cb(''); }
  }
  function suffix() { return '_' + (myPid || 'shared'); }
  function writeAtomic(name, text) {
    var target = dir + '/' + name;
    var tmp = target + '.' + nowMs() + '.tmp';
    try {
      fs.writeFileSync(tmp, String(text));
      try { fs.renameSync(tmp, target); }
      catch (eR) { try { fs.writeFileSync(target, String(text)); } catch (eW) {} try { fs.unlinkSync(tmp); } catch (eU) {} }
    } catch (e) {}
  }
  function touch(name, text) { try { fs.writeFileSync(dir + '/' + name, String(text)); } catch (e) {} }
  function unlink(name) { try { fs.unlinkSync(dir + '/' + name); } catch (e) {} }
  function adoptPid(raw) {
    var v = String(raw === undefined || raw === null ? '' : raw).replace(/\s+/g, '');
    if (!/^[0-9]+$/.test(v) || v === '0') { return false; }
    if (myPid === v) { return true; }
    myPid = v;
    logDetect('adopted pid ' + v);
    // A command queued before this panel started belongs to a previous panel generation.
    unlink('cmd_' + myPid + '.txt');
    touch('mypid.txt', myPid);
    touch('heartbeat_' + myPid + '.txt', nowMs());
    if (lastParsed) { writeState(lastParsed, nowMs(), ''); }
    // 完成实例识别后立刻主动写一次首帧颜色状态，不依赖 client_alive 是否已刷新或
    // 后续 24ms 轮询；这样 ArtKit 第一次 read/connect 不必盲等 CEP 定时器（PS 2020 尤其重要）。
    try {
      evalScript(READ_STATE, function (res) {
        var parsed = parseResult(res);
        if (parsed) { lastParsed = parsed; writeState(parsed, nowMs(), ''); }
      });
    } catch (eFirst) {}
    return true;
  }
  function logDetect(s) {
    try {
      detectLog.push((nowMs() - startedAt) + 'ms ' + s);
      if (detectLog.length > 16) { detectLog.shift(); }
      fs.writeFileSync(dir + '/detect_log.txt', detectLog.join('\n'));
    } catch (e) {}
  }
  function detectPidFromNode() {
    if (myPid || nodePidTries >= 4) { return; }
    nodePidTries++;
    try {
      var cp = require('child_process');
      var ps = "$p=$PID; for($i=0;$i -lt 8;$i++){ $x=Get-CimInstance Win32_Process -Filter ('ProcessId='+$p); if(-not $x){break}; if($x.Name -eq 'Photoshop.exe'){ Write-Output $p; break }; $p=$x.ParentProcessId }";
      // execFileSync bypasses cmd.exe so the -Command string is not mangled by nested quotes.
      // CEP's embedded Node has a minimal PATH, so resolve powershell.exe from %SystemRoot%.
      var sysRoot = (process.env && (process.env.SystemRoot || process.env.WINDIR)) || 'C:\\Windows';
      var psExe = sysRoot + '\\System32\\WindowsPowerShell\\v1.0\\powershell.exe';
      var out = cp.execFileSync(psExe, ["-NoProfile", "-NonInteractive", "-Command", ps], { timeout: 8000, windowsHide: true });
      logDetect('node try' + nodePidTries + ' out=' + JSON.stringify(String(out)));
      adoptPid(String(out));
    } catch (e) {
      var em = String(e && e.message ? e.message : e).replace(/\s+/g, ' ').slice(0, 220);
      if (e && e.stderr) { em += ' stderr=' + String(e.stderr).replace(/\s+/g, ' ').slice(0, 200); }
      if (e && e.stdout) { em += ' stdout=' + String(e.stdout).replace(/\s+/g, ' ').slice(0, 120); }
      logDetect('node try' + nodePidTries + ' err=' + em);
    }
  }
  function detectPid() {
    if (myPid) { return; }
    try {
      var env = window.__adobe_cep__.getHostEnvironment();
      if (env && env.appPid !== undefined && env.appPid !== null && adoptPid(env.appPid)) { return; }
    } catch (e) {}
    evalScript("(function(){try{var p=$.pid;return (p===undefined||p===null)?'':String(p);}catch(e){return '';}})()", function (r) {
      if (nodePidTries === 0) { logDetect('evalScript pid=' + JSON.stringify(String(r))); }
      if (!adoptPid(r)) { detectPidFromNode(); }
    });
  }
  function parseResult(r) {
    if (typeof r !== 'string') { return null; }
    var p = r.trim().split('|');
    if (p.length < 7 || p[0] !== 'OK') { return null; }
    return { fg: [p[1], p[2], p[3]].map(Number), bg: [p[4], p[5], p[6]].map(Number) };
  }
  function sixOf(parsed) { return parsed.fg.concat(parsed.bg).join('|'); }
  function writeState(parsed, ts, opId) {
    var raw = sixOf(parsed) + '|' + ts + '|' + (opId || '');
    lastStateRaw = sixOf(parsed);
    writeAtomic('state' + suffix() + '.txt', raw);
  }
  function writeAck(opId, parsed, err) {
    if (!opId) { return; }
    if (err) { writeAtomic('ack' + suffix() + '.txt', opId + '|ERR|' + String(err).slice(0, 300)); }
    else { writeAtomic('ack' + suffix() + '.txt', opId + '|OK|' + sixOf(parsed) + '|' + nowMs()); }
  }
  function applyScript(parts) {
    var op = parts[2];
    var js = "(function(){try{";
    js += "function _set(isBg,r,g,b){try{";
    js += "var a=new ActionDescriptor(),ref=new ActionReference();";
    js += "ref.putProperty(charIDToTypeID('Clr '),isBg?charIDToTypeID('BckC'):charIDToTypeID('FrgC'));";
    js += "a.putReference(charIDToTypeID('null'),ref);";
    js += "var c=new ActionDescriptor();c.putDouble(charIDToTypeID('Rd  '),r);c.putDouble(charIDToTypeID('Grn '),g);c.putDouble(charIDToTypeID('Bl  '),b);";
    js += "a.putObject(charIDToTypeID('T   '),charIDToTypeID('RGBC'),c);";
    js += "a.putString(charIDToTypeID('Srce'),'photoshopPicker');";
    js += "executeAction(charIDToTypeID('setd'),a,DialogModes.NO);";
    js += "}catch(e){try{var cur=isBg?app.backgroundColor:app.foregroundColor;if(cur&&cur.typename==='SolidColor'){cur.rgb.red=r;cur.rgb.green=g;cur.rgb.blue=b;}else{cur=new SolidColor();cur.rgb.red=r;cur.rgb.green=g;cur.rgb.blue=b;}if(isBg){app.backgroundColor=cur;}else{app.foregroundColor=cur;}}catch(e2){var col=new SolidColor();col.rgb.red=r;col.rgb.green=g;col.rgb.blue=b;if(isBg){app.backgroundColor=col;}else{app.foregroundColor=col;}}}}";
    if (op === 'swap') {
      js += "try{executeAction(charIDToTypeID('Exch'),undefined,DialogModes.NO);}catch(e){var t=app.foregroundColor;app.foregroundColor=app.backgroundColor;app.backgroundColor=t;}";
    } else if (op === '2' && parts.length >= 9) {
      js += "_set(false," + Number(parts[3]) + "," + Number(parts[4]) + "," + Number(parts[5]) + ");";
      js += "_set(true," + Number(parts[6]) + "," + Number(parts[7]) + "," + Number(parts[8]) + ");";
    } else {
      js += "_set(" + (op === '1' ? 'true' : 'false') + "," + Number(parts[3]) + "," + Number(parts[4]) + "," + Number(parts[5]) + ");";
    }
    js += "var f=app.foregroundColor,b=app.backgroundColor;";
    js += "return 'OK|'+(Math.round(f.rgb.red)+'|'+Math.round(f.rgb.green)+'|'+Math.round(f.rgb.blue)+'|'+Math.round(b.rgb.red)+'|'+Math.round(b.rgb.green)+'|'+Math.round(b.rgb.blue));";
    js += "}catch(e){return 'ERR|'+e;}})()";
    return js;
  }
  var READ_STATE = "(function(){try{var f=app.foregroundColor,b=app.backgroundColor;return 'OK|'+(Math.round(f.rgb.red)+'|'+Math.round(f.rgb.green)+'|'+Math.round(f.rgb.blue)+'|'+Math.round(b.rgb.red)+'|'+Math.round(b.rgb.green)+'|'+Math.round(b.rgb.blue));}catch(e){return 'ERR|'+e;}})()";
  function executeCommand(raw, sourceFile) {
    var parts = String(raw || '').trim().split('|');
    if (parts.length < 3) { return false; }
    var opId = parts[0];
    if (opId === lastOpId) { return false; }
    if (myPid && parts[1] !== myPid) { return false; }
    lastOpId = opId;
    // consume the queue file before executing so a crashed panel never re-fires it blindly;
    // only delete if it still holds the exact command we read (a newer preview may have replaced it)
    if (sourceFile) {
      try {
        var curRaw = String(fs.readFileSync(dir + '/' + sourceFile, 'utf8'));
        if (curRaw === raw) { unlink(sourceFile); }
      } catch (eUl) {
        try { unlink(sourceFile); } catch (eUl2) {}
      }
    }
    applying = true;
    try {
      evalScript(applyScript(parts), function (res) {
        try {
          var parsed = parseResult(res);
          if (parsed) {
            lastParsed = parsed;
            writeState(parsed, nowMs(), opId);
            writeAck(opId, parsed, null);
            unlink('apply_error_' + (myPid || 'shared') + '.txt');
            unlink('apply_error.txt');
          } else {
            var msg = String(res || 'empty result').slice(0, 300);
            touch('apply_error_' + (myPid || 'shared') + '.txt', msg);
            writeAck(opId, null, msg);
          }
        } finally {
          lastApplyAt = nowMs();
          applying = false;
          // 当前写入完成：若拖动期间已有更新的预览落在信箱里，立即取走，不等下一次 2ms 定时器。
          setTimeout(tick, 0);
        }
      });
    } catch (eApply) {
      applying = false;
      writeAck(opId, null, String(eApply && eApply.message ? eApply.message : eApply));
    }
    return true;
  }
  detectPid();
  touch('heartbeat' + suffix() + '.txt', nowMs());
  function tick() {
    try {
      ticks++;
      if (!myPid && ticks % 25 === 5) { detectPid(); }
      if (ticks % 40 === 0) { touch('heartbeat' + suffix() + '.txt', nowMs()); }
      // focus restore trigger
      try {
        var fp = dir + '/focus' + suffix() + '.txt';
        if (fs.existsSync(fp)) {
          unlink('focus' + suffix() + '.txt');
          try {
            var env2 = window.__adobe_cep__.getHostEnvironment() || {};
            window.__adobe_cep__.dispatchEvent({ type: 'com.adobe.PhotoshopLoseFocus', scope: 'APPLICATION', appId: String(env2.appId || ''), extensionId: 'com.artkit.colorbridge', data: '' });
          } catch (eD) {}
        }
      } catch (eF2) {}
      // 1) primary: this instance's own command queue `cmd_<pid>.txt`
      var handled = false;
      if (!applying && myPid) {
        var qPath = dir + '/cmd_' + myPid + '.txt';
        try {
          // 直接 readFileSync（不存在会抛错）省掉 existsSync 的一次文件系统往返。
          var qRaw = String(fs.readFileSync(qPath, 'utf8'));
          handled = executeCommand(qRaw, 'cmd_' + myPid + '.txt');
        } catch (eQ2) {}
      }
      // 2) legacy fallback: shared cmd.txt (only for panels/backends without per-PID queue)
      if (!applying && !handled) {
        var cmdPath = dir + '/cmd.txt';
        var st = null;
        try { st = fs.statSync(cmdPath); } catch (eS) { st = null; }
        var mt = st ? (st.mtimeMs !== undefined ? st.mtimeMs : st.mtime.getTime()) : 0;
        if (mt && mt !== lastCmdMtime) {
          lastCmdMtime = mt;
          var raw = '';
          try { raw = String(fs.readFileSync(cmdPath, 'utf8')); } catch (eR) { raw = ''; }
          var parts = raw.trim().split('|');
          if (parts.length >= 3 && (myPid === '' || parts[1] === myPid)) {
            executeCommand(raw, null);
          }
        }
      }
      // 空闲时降低 ExtendScript 状态回读频率，拖动/写色期间完全跳过，
      // 避免与 setd 争抢 Photoshop 主线程（以前每 ~48ms 一次回读会在拖动时显著拉高延迟）。
      // 写色回执里已带回最新颜色，因此命令结束后 260ms 内无需额外回读；空闲约 60ms 一次。
      if (!applying && ticks % 12 === 0 && (nowMs() - lastApplyAt) > 260) {
        var alive = false;
        try {
          var ca = dir + '/client_alive.txt';
          if (fs.existsSync(ca)) {
            var caSt = fs.statSync(ca);
            var caMt = caSt.mtimeMs !== undefined ? caSt.mtimeMs : caSt.mtime.getTime();
            alive = (nowMs() - caMt) < 4000;
          }
        } catch (eA) {}
        if (alive) {
          evalScript(READ_STATE, function (res) {
            var parsed = parseResult(res);
            if (parsed) {
              lastParsed = parsed;
              stateMisses = 0;
              if (sixOf(parsed) !== lastStateRaw) { writeState(parsed, nowMs(), ''); }
            } else if (++stateMisses <= 2) {
              touch('error.txt', String(res || 'read state failed').slice(0, 400));
            }
          });
        }
      }
    } catch (e) {
      try { touch('error.txt', String(e && e.message ? e.message : e)); } catch (e2) {}
    }
  }
  // startup grace: let Photoshop and other panels finish initialising.
  // 5ms 轮询命令信箱，拖动时单帧命令可更快被面板取走；文件读取本身极轻量。
  setTimeout(function () { tick(); setInterval(tick, 2); }, 2500);
})();
</script>
</body></html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn inst(pid: u32, connected: bool, foreground: bool, age: Option<u64>) -> PsInstance {
        PsInstance {
            pid,
            exe: String::new(),
            version: String::new(),
            foreground,
            creation_time: None,
            heartbeat_age_ms: age,
            connected,
            node_fs: None,
            state: None,
            state_age_ms: None,
            last_error: None,
        }
    }

    #[test]
    fn instance_selection_prefers_explicit_then_foreground_healthy() {
        let list = vec![inst(1, true, false, Some(100)), inst(2, false, true, Some(50)), inst(3, true, false, Some(900))];
        // explicit preferred wins even if it is not the healthiest
        assert_eq!(pick_from_instances(&list, Some(3)).unwrap().pid, 3);
        // no explicit pid: skip the foreground instance whose panel is unhealthy
        assert_eq!(pick_from_instances(&list, None).unwrap().pid, 1);
        // foreground and healthy → follow foreground
        let list2 = vec![inst(1, true, false, Some(100)), inst(2, true, true, Some(800))];
        assert_eq!(pick_from_instances(&list2, None).unwrap().pid, 2);
        // preferred pid no longer running → fall back to healthy instance
        assert_eq!(pick_from_instances(&list, Some(99)).unwrap().pid, 1);
        assert!(pick_from_instances(&[], Some(1)).is_none());
    }

    #[test]
    fn state_and_ack_parsing_include_operation_id() {
        let (snap, op) = parse_state_raw("10|20|30|40|50|60|1700000000|ps-123-7").unwrap();
        assert_eq!((snap.fg.r, snap.fg.g, snap.fg.b), (10, 20, 30));
        assert_eq!((snap.bg.r, snap.bg.g, snap.bg.b), (40, 50, 60));
        assert_eq!(op.as_deref(), Some("ps-123-7"));
        // legacy state without opId
        let (snap2, op2) = parse_state_raw("10|20|30|40|50|60|1700000000").unwrap();
        assert!(op2.is_none());
        assert_eq!(snap2.fg.b, 30);
        assert!(parse_state_raw("10|20|30").is_none());
        assert!(parse_state_raw("a|b|c|d|e|f").is_none());

        let ack = parse_ack_raw("ps-123-7|OK|10|20|30|40|50|60|1700000000").unwrap();
        assert_eq!(ack.op_id, "ps-123-7");
        assert!(ack.ok);
        assert_eq!(ack.snap.unwrap().bg.b, 60);
        let bad = parse_ack_raw("ps-123-7|ERR|boom").unwrap();
        assert!(!bad.ok);
        assert_eq!(bad.message, "boom");
        assert!(parse_ack_raw("|OK|x").is_none());
    }

    #[test]
    fn verified_requires_matching_colour_and_operation() {
        let spec = WriteSpec { op: "fg".into(), rgb: super::super::Rgb { r: 1, g: 2, b: 3 }, bg: None, transparent: false };
        let ok_snap = LinkSnapshot {
            fg: SlotColor { r: 1, g: 2, b: 3, transparent: false },
            bg: SlotColor { r: 9, g: 9, b: 9, transparent: false },
            active: 0,
        };
        let bad_snap = LinkSnapshot { fg: SlotColor { r: 1, g: 2, b: 4, transparent: false }, ..ok_snap.clone() };
        assert!(expected_ok(&spec, &ok_snap));
        assert!(!expected_ok(&spec, &bad_snap));
        let both = WriteSpec { op: "both".into(), rgb: spec.rgb, bg: Some(super::super::Rgb { r: 9, g: 9, b: 9 }), transparent: false };
        assert!(expected_ok(&both, &ok_snap));
        let both_bad = WriteSpec { op: "both".into(), rgb: spec.rgb, bg: Some(super::super::Rgb { r: 9, g: 9, b: 8 }), transparent: false };
        assert!(!expected_ok(&both_bad, &ok_snap));
    }

    #[test]
    fn panel_contains_per_pid_queue_and_operation_ack() {
        assert!(PANEL_HTML.contains("cmd_' + myPid + '.txt"));
        assert!(PANEL_HTML.contains("ack' + suffix() + '.txt"));
        assert!(PANEL_HTML.contains("writeState(parsed, nowMs(), opId)"));
        assert!(PANEL_HTML.contains("setd"));
        assert!(PANEL_HTML.contains("FrgC") && PANEL_HTML.contains("BckC") && PANEL_HTML.contains("Exch"));
        // panel must never steal focus or synthesise mouse input
        assert!(!PANEL_HTML.contains("click("));
    }

    #[test]
    fn cleanup_only_touches_own_extension_directory() {
        let dir = std::env::temp_dir().join(format!("artkit-ps-ext-test-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ack_999999.txt"), "x").unwrap();
        std::fs::write(dir.join("state_999999.txt"), "x").unwrap();
        std::fs::write(dir.join("cmd_999999.txt.op.tmp"), "x").unwrap();
        std::fs::write(dir.join("keep.json"), "{}").unwrap();
        let mut ps = PhotoshopLink::new(&dir);
        ps.ext_dir = dir.clone();
        let removed = ps.cleanup_stale_files();
        assert!(removed >= 2);
        assert!(dir.join("keep.json").exists());
        assert!(!dir.join("ack_999999.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 手动诊断：需要 Photoshop 正在运行；`cargo test ... -- --ignored com_automation_roundtrip`。
    #[test]
    #[ignore]
    fn com_automation_roundtrip() {
        let original = com_snapshot().expect("Photoshop COM 应可读取前景色");
        let spec = crate::link::WriteSpec {
            op: "fg".into(),
            rgb: crate::link::Rgb { r: 0x12, g: 0xAB, b: 0x34 },
            bg: None,
            transparent: false,
        };
        let after = com_apply(&spec).expect("Photoshop COM 应可写入前景色");
        assert_eq!((after.fg.r, after.fg.g, after.fg.b), (0x12, 0xAB, 0x34));
        let restore = crate::link::WriteSpec {
            op: "fg".into(),
            rgb: crate::link::Rgb { r: original.fg.r, g: original.fg.g, b: original.fg.b },
            bg: None,
            transparent: false,
        };
        let restored = com_apply(&restore).expect("应能恢复原前景色");
        assert_eq!((restored.fg.r, restored.fg.g, restored.fg.b), (original.fg.r, original.fg.g, original.fg.b));
    }
}