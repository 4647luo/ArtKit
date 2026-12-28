//! Clip Studio Paint Companion Mode adapter (TCP + QR pairing).
//!
//! This file is an original Rust implementation of the CSP Companion protocol;
//! it has NOT been validated against a live CSP install on this machine and is
//! reported as `待实机验证` in the UI.
//!
//! 2.1 hardening:
//! - explicit connection state machine with exponential backoff reconnect
//!   (1s, 2s, 4s, 8s, 15s, 30s);
//! - TCP stream reassembly with a hard cap on the receive buffer, EOF / timeout /
//!   read-error handling that never panics and never grows memory unboundedly;
//! - strictly increasing serial per request and response correlation;
//! - real foreground + background + transparent writes ("both" writes both slots
//!   and verifies each separately), read-back verification reported as
//!   `sent_unverified` instead of pretending success;
//! - pairing password encrypted at rest with Windows DPAPI (never written in
//!   plaintext, never logged, never returned to the UI).

use std::ffi::c_void;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{LinkSnapshot, Rgb, SlotColor, WriteSpec};
use super::pe::PeImage;
use super::winproc;

pub const ADAPTER_ID: &str = "csp";
const CSP_EXE: &str = "CLIPStudioPaint.exe";
const REMOTE_KEY: [u8; 7] = [0x74, 0xB2, 0x92, 0x5B, 0x4A, 0x21, 0xDA];
const AUTH_KEY: [u8; 7] = [0xB6, 0xD5, 0x92, 0xC4, 0xA7, 0x83, 0xE1];
const RECONNECT_MARKER: &str = "{{(([[reconnection request marker]]))}}\r\n";
const TYPE_CLIENT: u8 = 0x01;
const TYPE_SUCCESS: u8 = 0x06;
const TYPE_ERROR: u8 = 0x15;
const RS: u8 = 0x1E;
const TERM: u8 = 0x00;
const HEADER_PREAMBLE: &[u8] = b"$tcp_remote_command_protocol_version=1.0";
const MAX_U32: f64 = 4294967295.0;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(3);
const DEFAULT_GENERATION: &str = "G#1:2022.12";
const SESSION_FILE: &str = "csp_companion_session.json";
/// Hard cap for buffered, not-yet-terminated TCP data (256 KiB). Anything larger is a
/// protocol error and the connection is dropped instead of growing memory forever.
pub const MAX_RECV_BUF: usize = 256 * 1024;
pub const MAX_MESSAGES_PER_READ: usize = 64;
/// Exponential reconnect backoff in milliseconds: 1s, 2s, 4s, 8s, 15s, 30s.
/// Exponential reconnect backoff in milliseconds: 300ms, 600ms, 1s, 1.5s, 2.5s, 4s.
/// Keep the ceiling short so reopening CSP reconnects quickly without hammering.
pub const RECONNECT_BACKOFF_MS: [u64; 6] = [300, 600, 1_000, 1_500, 2_500, 4_000];
/// Read-back tolerance per RGB channel (CSP stores HSV as scaled integers).
pub const READBACK_TOLERANCE: u8 = 2;

/// CSP 的 HSV 量化回读校验：透明槽必须 transparent 一致，否则每通道允许 ±2 误差。
pub fn color_matches(slot: &SlotColor, rgb: Rgb, transparent: bool) -> bool {
    if slot.transparent != transparent {
        return false;
    }
    if transparent {
        return true;
    }
    let d = |a: u8, b: u8| (a as i16 - b as i16).abs() <= READBACK_TOLERANCE as i16;
    d(slot.r, rgb.r) && d(slot.g, rgb.g) && d(slot.b, rgb.b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CspState {
    NotPaired,
    PairedIdle,
    Connecting,
    Authenticating,
    Connected,
    Reconnecting,
    Disconnected,
    AuthenticationFailed,
    ProtocolError,
}

impl CspState {
    pub fn as_str(self) -> &'static str {
        match self {
            CspState::NotPaired => "not_paired",
            CspState::PairedIdle => "paired_idle",
            CspState::Connecting => "connecting",
            CspState::Authenticating => "authenticating",
            CspState::Connected => "connected",
            CspState::Reconnecting => "reconnecting",
            CspState::Disconnected => "disconnected",
            CspState::AuthenticationFailed => "authentication_failed",
            CspState::ProtocolError => "protocol_error",
        }
    }
}

pub fn backoff_ms(failures: u32) -> u64 {
    let idx = failures.saturating_sub(1) as usize;
    RECONNECT_BACKOFF_MS[idx.min(RECONNECT_BACKOFF_MS.len() - 1)]
}

#[derive(Clone, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CspPair {
    pub host: String,
    pub port: u16,
    pub password: String,
    pub generation: String,
    #[serde(default)]
    pub via: String,
}

impl std::fmt::Debug for CspPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the pairing password into diagnostics/logs.
        f.debug_struct("CspPair")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("password", &"<redacted>")
            .field("generation", &self.generation)
            .field("via", &self.via)
            .finish()
    }
}

/// On-disk session record. The password is stored DPAPI-encrypted (`passwordEnc`,
/// hex) — the legacy plaintext `password` field is only read to migrate old files.
#[derive(Clone, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct StoredSession {
    host: String,
    port: u16,
    #[serde(default)]
    password_enc: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    generation: String,
    #[serde(default)]
    protected: bool,
    #[serde(default)]
    saved_at: i64,
}

#[derive(Clone, Debug)]
pub struct CspMsg {
    pub kind: u8,
    pub command: String,
    pub detail: String,
    pub serial: Option<u64>,
}

/// Result of a single-slot write. `applied` means CSP acknowledged the command;
/// `verified` additionally means a read-back returned the requested colour.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CspWriteAck {
    pub slot: u8,
    pub transparent: bool,
    pub sent: bool,
    pub serial: Option<u64>,
    pub response_received: bool,
    pub applied: bool,
    pub verified: bool,
    pub read_back: Option<SlotColor>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CspWriteOutcome {
    pub snapshot: LinkSnapshot,
    pub fg: Option<CspWriteAck>,
    pub bg: Option<CspWriteAck>,
    /// 写后回读（request_state）耗时，毫秒；实时预览不等待回读，为 0。
    pub readback_ms: f64,
}

impl CspWriteOutcome {
    pub fn all_verified(&self) -> bool {
        let acks: Vec<&CspWriteAck> = [self.fg.as_ref(), self.bg.as_ref()].into_iter().flatten().collect();
        !acks.is_empty() && acks.iter().all(|a| a.verified)
    }
    pub fn any_applied(&self) -> bool {
        [self.fg.as_ref(), self.bg.as_ref()].into_iter().flatten().any(|a| a.applied)
    }
}

/// Installed CSP executable facts detected from the registry / common roots / running process.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CspInstallInfo {
    pub path: String,
    pub version: String,
    pub product_version: String,
    pub product_name: String,
    pub arch: String,
    pub file_sha256: String,
}

fn detect_install() -> Option<CspInstallInfo> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for (_, path) in winproc::find_processes(&[CSP_EXE]) {
        if !path.is_empty() {
            candidates.push(PathBuf::from(path));
        }
    }
    for e in winproc::registry_uninstall_entries() {
        let dn = e.display_name.to_ascii_lowercase();
        if dn.contains("clip studio paint") && !e.install_location.is_empty() {
            candidates.push(PathBuf::from(&e.install_location).join(CSP_EXE));
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "LOCALAPPDATA"] {
        if let Some(v) = std::env::var_os(var) {
            roots.push(PathBuf::from(v));
        }
    }
    let rels = [
        r"CELSYS\CLIP STUDIO 1.5\CLIP STUDIO PAINT\CLIPStudioPaint.exe",
        r"CELSYS\CLIP STUDIO PAINT\CLIPStudioPaint.exe",
        r"CLIP STUDIO 1.5\CLIP STUDIO PAINT\CLIPStudioPaint.exe",
    ];
    for r in &roots {
        for rel in rels {
            candidates.push(r.join(rel));
        }
    }
    let mut seen = std::collections::HashSet::new();
    for p in candidates {
        if !p.is_file() {
            continue;
        }
        let key = p.to_string_lossy().to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let Ok(pe) = PeImage::load(&p) else { continue };
        let ps = p.to_string_lossy().to_string();
        return Some(CspInstallInfo {
            version: winproc::file_version(&ps),
            product_version: winproc::file_product_version(&ps),
            product_name: winproc::file_product_name(&ps),
            arch: pe.arch().to_string(),
            file_sha256: pe.file_sha256(),
            path: ps,
        });
    }
    None
}

/// 只读暴露 CSP 安装信息，供笔刷优化环境扫描使用（不修改软件目录）。
pub fn install_info() -> Option<CspInstallInfo> {
    detect_install()
}

pub struct CspLink {
    data_dir: PathBuf,
    pair: Option<CspPair>,
    stream: Option<TcpStream>,
    recv_buf: Vec<u8>,
    last_hb: Option<Instant>,
    last_preview_drain: Option<Instant>,
    /// 快速反向监听单飞水位：已发出但尚未收到回应的 SyncColorCircleUIState 发送时间。
    /// 在回应到达或超过 45ms 之前不再发新请求，避免把多条请求堆进 CSP 的 UI 消息队列。
    pending_state: Option<Instant>,
    last_error: String,
    diag: Vec<String>,
    /// Honest live-roundtrip flag: `true` only after this adapter has read a real
    /// colour state back from the connected CSP (or a write was read-back verified).
    /// Being connected / paired alone never sets it.
    verified: bool,
    fg: SlotColor,
    bg: SlotColor,
    active: u8,
    last_hue_u32: u32,
    last_sat_u32: u32,
    // ---- 2.1 protocol / state machine state ----
    state: CspState,
    serial: u64,
    failures: u32,
    next_retry_at: Option<Instant>,
    last_rx: Option<Instant>,
    connected_at: Option<Instant>,
    reconnect_count: u32,
    rx_messages: u64,
    rx_dropped: u64,
}

fn xor_cycle(data: &[u8], key: &[u8]) -> Vec<u8> {
    data.iter().enumerate().map(|(i, b)| b ^ key[i % key.len()]).collect()
}

fn xor_hex(text: &str, key: &[u8]) -> String {
    hex::encode(xor_cycle(text.as_bytes(), key))
}

// ---------- DPAPI credential protection (raw FFI so no extra crate features needed) ----------

#[repr(C)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        pdatain: *const DataBlob,
        szdatadescr: *const u16,
        poptionalentropy: *const DataBlob,
        pvreserved: *mut c_void,
        ppromptstruct: *const c_void,
        dwflags: u32,
        pdataout: *mut DataBlob,
    ) -> i32;
    fn CryptUnprotectData(
        pdatain: *const DataBlob,
        ppszdatadescr: *mut *mut u16,
        poptionalentropy: *const DataBlob,
        pvreserved: *mut c_void,
        ppromptstruct: *const c_void,
        dwflags: u32,
        pdataout: *mut DataBlob,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(hmem: *mut c_void) -> *mut c_void;
}

const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

/// Encrypt a secret for the current Windows user with DPAPI (no UI prompt).
pub fn dpapi_protect(plain: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let input = DataBlob { cb_data: plain.len() as u32, pb_data: plain.as_ptr() as *mut u8 };
        let mut output = DataBlob { cb_data: 0, pb_data: std::ptr::null_mut() };
        let ok = CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output);
        if ok == 0 || output.pb_data.is_null() || output.cb_data == 0 {
            return None;
        }
        let out = std::slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec();
        LocalFree(output.pb_data as *mut c_void);
        Some(out)
    }
}

/// Decrypt a DPAPI blob produced by `dpapi_protect` for the current user.
pub fn dpapi_unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let input = DataBlob { cb_data: blob.len() as u32, pb_data: blob.as_ptr() as *mut u8 };
        let mut output = DataBlob { cb_data: 0, pb_data: std::ptr::null_mut() };
        let ok = CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output);
        if ok == 0 || output.pb_data.is_null() || output.cb_data == 0 {
            return None;
        }
        let out = std::slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec();
        LocalFree(output.pb_data as *mut c_void);
        Some(out)
    }
}

/// Decode a CSP Companion QR URL: `https://companion.clip-studio.com/rc/<locale>?s=<hex>`.
/// The `s` parameter is hex ciphertext XORed with `REMOTE_KEY`; plaintext is
/// `ips\tport\tpassword\tgeneration` (ips comma separated).
pub fn decode_qr_url(url: &str) -> Result<CspPair, String> {
    let u = url.trim();
    if !(u.starts_with("https://companion.clip-studio.com/") || u.starts_with("https://companion.clip-studio.cn/")) {
        return Err("不是 Clip Studio Companion Mode 的配对链接（域名不受信任，已拒绝）".into());
    }
    let rest = u.split_once("?s=").ok_or("配对链接缺少 s 参数")?.1;
    let hex_part = rest.split('&').next().unwrap_or("");
    if hex_part.is_empty() || hex_part.len() % 2 != 0 || !hex_part.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("配对参数格式不正确".into());
    }
    if hex_part.len() > 4096 {
        return Err("配对参数过长（已拒绝）".into());
    }
    let raw = hex::decode(hex_part).map_err(|_| "配对参数解码失败")?;
    let plain = String::from_utf8_lossy(&xor_cycle(&raw, &REMOTE_KEY)).to_string();
    let parts: Vec<&str> = plain.split('\t').collect();
    if parts.len() < 4 {
        return Err("配对信息字段不足".into());
    }
    let host = parts[0].split(',').next().unwrap_or("").trim().to_string();
    let port: u16 = parts[1].trim().parse().map_err(|_| "配对端口无效")?;
    let password = parts[2].trim().to_string();
    let generation = if parts[3].trim().is_empty() { DEFAULT_GENERATION.to_string() } else { parts[3].trim().to_string() };
    if port == 0 || password.is_empty() || password.len() > 512 {
        return Err("配对信息不完整".into());
    }
    validate_lan_host(&host)?;
    Ok(CspPair { host, port, password, generation, via: "qr".into() })
}

/// Only loopback / private-LAN destinations are accepted: a scanned QR code must never
/// make ArtKit send pairing credentials to a public address.
pub fn validate_lan_host(host: &str) -> Result<(), String> {
    let ip: IpAddr = host.trim_matches(|c| c == '[' || c == ']').parse().map_err(|_| "配对地址不是有效的 IP 地址（已拒绝）")?;
    let ok = match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || (v6.segments()[0] & 0xFE00) == 0xFC00 || (v6.segments()[0] & 0xFFC0) == 0xFE80,
    };
    if ok { Ok(()) } else { Err("二维码指向非本机局域网的地址，出于安全考虑已拒绝连接".into()) }
}

fn build_message(command: &str, detail: &Value, serial: u64) -> Vec<u8> {
    let detail_str = serde_json::to_string(detail).unwrap_or_else(|_| "{}".into());
    let mut out = Vec::with_capacity(64 + detail_str.len());
    out.push(TYPE_CLIENT);
    out.extend_from_slice(HEADER_PREAMBLE);
    out.push(RS);
    out.extend_from_slice(format!("$command={command}").as_bytes());
    out.push(RS);
    out.extend_from_slice(format!("$serial={serial}").as_bytes());
    out.push(RS);
    out.extend_from_slice(b"$detail=");
    out.extend_from_slice(detail_str.as_bytes());
    out.push(RS);
    out.push(TERM);
    out
}

/// Parse all complete `0x00`-terminated messages in `buf`; returns the messages and
/// the incomplete tail that must be kept for the next read. Malformed frames are
/// skipped (never panic); `$serial` is parsed when present for request/response matching.
pub fn parse_messages(buf: &[u8]) -> (Vec<CspMsg>, Vec<u8>) {
    let mut msgs = Vec::new();
    let mut consumed = 0usize;
    for (i, &b) in buf.iter().enumerate() {
        if b != TERM {
            continue;
        }
        if msgs.len() >= MAX_MESSAGES_PER_READ {
            consumed = i + 1;
            continue;
        }
        let raw = &buf[consumed..i];
        consumed = i + 1;
        if raw.len() < 2 {
            continue;
        }
        let kind = raw[0];
        let mut body = &raw[1..];
        while body.last() == Some(&RS) {
            body = &body[..body.len() - 1];
        }
        let mut command = String::new();
        let mut detail = String::new();
        let mut serial: Option<u64> = None;
        for part in body.split(|&c| c == RS) {
            let s = String::from_utf8_lossy(part);
            if let Some(v) = s.strip_prefix("$command=") {
                command = v.to_string();
            } else if let Some(v) = s.strip_prefix("$detail=") {
                detail = v.to_string();
            } else if let Some(v) = s.strip_prefix("$serial=") {
                serial = v.trim().parse::<u64>().ok();
            }
        }
        if command.is_empty() && kind != TYPE_ERROR {
            // Not a command frame (maybe part of the header banner): skip it.
            continue;
        }
        msgs.push(CspMsg { kind, command, detail, serial });
    }
    (msgs, buf[consumed..].to_vec())
}

fn rgb_to_hsv_u32(r: u8, g: u8, b: u8) -> (u32, u32, u32) {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let cmax = rf.max(gf).max(bf);
    let cmin = rf.min(gf).min(bf);
    let delta = cmax - cmin;
    let mut h = if delta < 1e-9 {
        0.0
    } else if cmax == rf {
        60.0 * (((gf - bf) / delta) % 6.0)
    } else if cmax == gf {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    let s = if cmax < 1e-9 { 0.0 } else { delta / cmax };
    let enc = |v: f64, max: f64| -> u32 { ((v.clamp(0.0, max) / max) * MAX_U32).round() as u32 };
    (enc(h, 360.0), enc(s, 1.0), enc(cmax, 1.0))
}

fn hsv_to_rgb(h_u32: u32, s_u32: u32, v_u32: u32) -> (u8, u8, u8) {
    let h = ((h_u32 as f64 / MAX_U32) * 360.0) % 360.0;
    let s = s_u32 as f64 / MAX_U32;
    let v = v_u32 as f64 / MAX_U32;
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let cv = |u: f64| -> u8 { ((u + m) * 255.0).round().clamp(0.0, 255.0) as u8 };
    (cv(r1), cv(g1), cv(b1))
}


impl CspLink {
    pub fn new(data_dir: &Path) -> Self {
        let mut s = Self {
            data_dir: data_dir.to_path_buf(),
            pair: None,
            stream: None,
            recv_buf: Vec::new(),
            last_hb: None,
            last_preview_drain: None,
            pending_state: None,
            last_error: String::new(),
            diag: Vec::new(),
            verified: false,
            fg: SlotColor { r: 0, g: 0, b: 0, transparent: false },
            bg: SlotColor { r: 255, g: 255, b: 255, transparent: false },
            active: 0,
            last_hue_u32: 0,
            last_sat_u32: 0,
            state: CspState::NotPaired,
            serial: 0,
            failures: 0,
            next_retry_at: None,
            last_rx: None,
            connected_at: None,
            reconnect_count: 0,
            rx_messages: 0,
            rx_dropped: 0,
        };
        s.load_session();
        s
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.diag.push(format!("[csp] {}", msg.into()));
        if self.diag.len() > 120 {
            self.diag.remove(0);
        }
    }

    fn session_path(&self) -> PathBuf {
        self.data_dir.join(SESSION_FILE)
    }

    fn load_session(&mut self) {
        let Ok(text) = std::fs::read_to_string(self.session_path()) else { return };
        let Ok(stored) = serde_json::from_str::<StoredSession>(&text) else {
            self.log("配对会话文件格式无效，已忽略");
            return;
        };
        let password = if !stored.password_enc.is_empty() {
            let blob = hex::decode(&stored.password_enc).ok().and_then(|b| dpapi_unprotect(&b));
            match blob {
                Some(p) => String::from_utf8_lossy(&p).to_string(),
                None => {
                    self.log("无法用当前 Windows 用户凭据解密 CSP 配对密码（会话文件来自其他用户/机器），已忽略");
                    return;
                }
            }
        } else if !stored.password.is_empty() {
            self.log("检测到旧版明文配对会话，已迁移为 DPAPI 加密存储");
            stored.password.clone()
        } else {
            return;
        };
        if validate_lan_host(&stored.host).is_err() || stored.port == 0 || password.is_empty() {
            return;
        }
        let pair = CspPair { host: stored.host, port: stored.port, password, generation: if stored.generation.is_empty() { DEFAULT_GENERATION.into() } else { stored.generation }, via: "session".into() };
        let legacy_plaintext = !stored.password.is_empty() && stored.password_enc.is_empty();
        self.pair = Some(pair);
        self.state = CspState::PairedIdle;
        if legacy_plaintext {
            // Rewrites the file with only the DPAPI-protected password.
            self.save_session();
        }
    }

    /// Persist the pairing session. The password is encrypted with DPAPI; if encryption
    /// fails the session is NOT written in plaintext (memory-only pairing).
    fn save_session(&self) -> bool {
        let Some(p) = &self.pair else { return false };
        let Some(enc) = dpapi_protect(p.password.as_bytes()) else { return false };
        let stored = StoredSession {
            host: p.host.clone(),
            port: p.port,
            password_enc: hex::encode(enc),
            password: String::new(),
            generation: p.generation.clone(),
            protected: true,
            saved_at: crate::store::now_millis(),
        };
        match serde_json::to_string_pretty(&stored) {
            Ok(text) => std::fs::write(self.session_path(), text).is_ok(),
            Err(_) => false,
        }
    }

    pub fn diagnostics(&self) -> Vec<String> {
        self.diag.clone()
    }

    pub fn clear_diagnostics(&mut self) {
        self.diag.clear();
    }

    pub fn is_connected(&self) -> bool {
        self.stream.is_some() && self.state == CspState::Connected
    }

    /// 是否已有保存的配对会话（不要求当前在线）。
    pub fn has_session(&self) -> bool {
        self.pair.is_some()
    }

    /// 当前连接状态（诊断与自检用）。
    pub fn state(&self) -> CspState {
        self.state
    }

    fn drop_stream(&mut self) {
        if let Some(s) = self.stream.take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        self.recv_buf.clear();
        self.last_hb = None;
        self.last_preview_drain = None;
        self.pending_state = None;
        self.connected_at = None;
        if self.pair.is_some() {
            if !matches!(self.state, CspState::AuthenticationFailed | CspState::ProtocolError) {
                self.state = CspState::Disconnected;
            }
        } else {
            self.state = CspState::NotPaired;
        }
    }

    fn note_failure(&mut self, msg: &str) {
        self.last_error = msg.to_string();
        self.failures = self.failures.saturating_add(1);
        let wait = backoff_ms(self.failures);
        self.next_retry_at = Some(Instant::now() + Duration::from_millis(wait));
        self.log(format!("{msg}（第 {} 次失败，{}ms 后重试）", self.failures, wait));
    }

    fn send(&mut self, command: &str, detail: &Value) -> Result<u64, String> {
        self.serial = self.serial.wrapping_add(1).max(1);
        let serial = self.serial;
        let msg = build_message(command, detail, serial);
        let res = {
            let Some(stream) = self.stream.as_mut() else { return Err("CSP 未连接".to_string()) };
            // Write timeout is set once on socket open; avoid a setsockopt syscall per colour frame.
            stream.write_all(&msg)
        };
        match res {
            Ok(()) => Ok(serial),
            Err(e) => {
                let err = format!("发送失败: {e}");
                self.last_error = err.clone();
                self.drop_stream();
                if self.pair.is_some() {
                    self.state = CspState::Reconnecting;
                }
                self.failures = self.failures.saturating_add(1);
                let wait = backoff_ms(self.failures);
                self.next_retry_at = Some(Instant::now() + Duration::from_millis(wait));
                self.log(format!("TCP 写入失败：{e}，连接已断开，{wait}ms 后重试"));
                Err(err)
            }
        }
    }

    /// Read whatever arrives within `timeout`. Never panics; handles EOF, timeout and
    /// protocol overflows. Returns parsed messages (incomplete tail stays buffered).
    fn recv(&mut self, timeout: Duration) -> Vec<CspMsg> {
        let mut chunk = [0u8; 16384];
        let mut got_any = false;
        // first read: honour timeout
        {
            let Some(stream) = self.stream.as_mut() else { return Vec::new() };
            let _ = stream.set_read_timeout(Some(timeout));
            match stream.read(&mut chunk) {
                Ok(0) => {
                    self.rx_dropped += 1;
                    self.drop_stream();
                    if self.pair.is_some() {
                        self.state = CspState::Reconnecting;
                    }
                    self.last_error = "对端关闭连接 (EOF)".into();
                    self.log("对端关闭连接 (EOF)，将按退避策略重连");
                    self.failures = self.failures.saturating_add(1);
                    let wait = backoff_ms(self.failures);
                    self.next_retry_at = Some(Instant::now() + Duration::from_millis(wait));
                    return Vec::new();
                }
                Ok(n) => {
                    self.recv_buf.extend_from_slice(&chunk[..n]);
                    self.last_rx = Some(Instant::now());
                    got_any = true;
                }
                Err(e) if e.kind() == ErrorKind::TimedOut || e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => {
                    self.last_error = format!("读取失败: {e}");
                    self.drop_stream();
                    if self.pair.is_some() {
                        self.state = CspState::Reconnecting;
                    }
                    self.failures = self.failures.saturating_add(1);
                    let wait = backoff_ms(self.failures);
                    self.next_retry_at = Some(Instant::now() + Duration::from_millis(wait));
                    self.log(format!("TCP 读取错误：{e}，连接已断开，{wait}ms 后重试"));
                    return Vec::new();
                }
            }
        }
        // drain whatever else is immediately available (bounded, TRUE non-blocking).
        // 修复：旧逻辑 set_read_timeout(1ms) 在 Windows 默认 15.625ms 计时粒度下每次 read 睡 ~15.6ms。
        if got_any {
            if let Some(stream) = self.stream.as_mut() {
                let _ = stream.set_nonblocking(true);
                let mut extra = 0usize;
                loop {
                    if extra >= 32 || self.recv_buf.len() > MAX_RECV_BUF {
                        break;
                    }
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            self.recv_buf.extend_from_slice(&chunk[..n]);
                            self.last_rx = Some(Instant::now());
                            extra += 1;
                        }
                        Err(_) => break,
                    }
                }
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
            }
        }
        if self.recv_buf.len() > MAX_RECV_BUF {
            self.recv_buf.clear();
            self.rx_dropped += 1;
            self.last_error = "CSP 数据包超过最大缓存上限，已丢弃并断开连接".into();
            self.log("接收缓存超过 256 KiB 上限：判定为协议异常，断开连接");
            self.drop_stream();
            if self.pair.is_some() {
                self.state = CspState::ProtocolError;
                self.next_retry_at = Some(Instant::now() + Duration::from_millis(backoff_ms(self.failures.max(1))));
            }
            return Vec::new();
        }
        let (msgs, rest) = parse_messages(&self.recv_buf);
        self.recv_buf = rest;
        self.rx_messages += msgs.len() as u64;
        msgs
    }

    /// Collect messages until `deadline`, stopping early when `stop` returns true.
    fn wait_messages<F: Fn(&CspMsg) -> bool>(&mut self, deadline: Instant, mut stop: F) -> Vec<CspMsg> {
        let mut out = Vec::new();
        loop {
            let remain = deadline.saturating_duration_since(Instant::now());
            if remain.is_zero() || self.stream.is_none() {
                break;
            }
            let step = remain.min(Duration::from_millis(80));
            let msgs = self.recv(step);
            let done = msgs.iter().any(|m| stop(m));
            out.extend(msgs);
            if done {
                break;
            }
        }
        out
    }

    fn open_socket(host: &str, port: u16) -> Result<TcpStream, String> {
        let addr: SocketAddr = format!("{}:{}", host, port).parse().map_err(|_| "配对地址无效".to_string())?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(900)).map_err(|e| format!("无法连接 CSP ({host}:{port}): {e}"))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));
        Ok(stream)
    }

    fn authenticate(&mut self, reconnect: bool) -> Result<(), String> {
        let Some(pair) = self.pair.clone() else { return Err("CSP 尚未配对".into()) };
        self.state = CspState::Authenticating;
        let current = if reconnect { xor_hex(RECONNECT_MARKER, &AUTH_KEY) } else { xor_hex(&pair.password, &AUTH_KEY) };
        let new_token = xor_hex(&pair.password, &AUTH_KEY);
        let serial = self.send("Authenticate", &json!([pair.generation, current, new_token]))?;
        let deadline = Instant::now() + Duration::from_millis(2500);
        let msgs = self.wait_messages(deadline, |m| (m.kind == TYPE_SUCCESS || m.kind == TYPE_ERROR) && (m.command == "Authenticate" || m.serial == Some(serial) || m.serial.is_none()));
        for m in &msgs {
            if m.kind == TYPE_SUCCESS && (m.command == "Authenticate" || m.command.is_empty() || m.serial == Some(serial)) {
                self.failures = 0;
                self.next_retry_at = None;
                return Ok(());
            }
            if m.kind == TYPE_ERROR {
                self.state = CspState::AuthenticationFailed;
                return Err(format!("CSP 拒绝认证: {}", m.detail.chars().take(160).collect::<String>()));
            }
        }
        Err("CSP 认证响应超时".into())
    }

    fn activation(&mut self) {
        let _ = self.send("TellHeartbeat", &json!({ "IdleTimerResetRequested": true }));
        let _ = self.send("GetModifyKeyString", &json!({ "CtrlPushed": false, "AltPushed": false, "ShiftPushed": false }));
        let _ = self.send("GetServerSelectedTabKind", &json!({}));
        let _ = self.send("SetServerSelectedTabKind", &json!({}));
        let _ = self.send("TellHeartbeat", &json!({ "IdleTimerResetRequested": true }));
        self.last_hb = Some(Instant::now());
    }

    /// Connect using the stored pair: reconnection marker first, then a fresh
    /// authentication on a new socket. Never retries faster than the backoff schedule.
    pub fn connect_stored(&mut self) -> Result<Value, String> {
        if self.pair.is_none() {
            self.state = CspState::NotPaired;
            return Err("CSP 尚未配对：请先在 CSP 中打开“连接智能手机”，然后扫描二维码或手动输入配对链接".into());
        }
        if self.is_connected() {
            let p = self.pair.as_ref().unwrap();
            return Ok(json!({ "ok": true, "connected": true, "via": "already", "host": p.host, "port": p.port, "generation": p.generation }));
        }
        let pair = self.pair.clone().unwrap();
        let was_connected_before = self.connected_at.is_some() || self.failures > 0;
        self.drop_stream();
        self.state = if was_connected_before { CspState::Reconnecting } else { CspState::Connecting };
        let started = Instant::now();
        let mut last_err = String::new();
        // 1) reconnection marker on a fresh socket
        match Self::open_socket(&pair.host, pair.port) {
            Ok(s) => {
                self.stream = Some(s);
                self.recv_buf.clear();
                match self.authenticate(true) {
                    Ok(()) => {
                        self.activation();
                        self.state = CspState::Connected;
                        self.connected_at = Some(Instant::now());
                        self.last_error.clear();
                        self.failures = 0;
                        self.next_retry_at = None;
                        if was_connected_before {
                            self.reconnect_count += 1;
                        }
                        self.log(format!("已通过会话标记重连 {}:{}（{}ms）", pair.host, pair.port, started.elapsed().as_millis()));
                        return Ok(json!({ "ok": true, "connected": true, "via": "reconnect", "host": pair.host, "port": pair.port, "generation": pair.generation, "connectMs": started.elapsed().as_millis() as u64 }));
                    }
                    Err(e) => last_err = e,
                }
                self.drop_stream();
            }
            Err(e) => last_err = e,
        }
        // 若第 1 步 TCP 连接本身未建立成功（超时/拒连），立即进入退避，不再立刻开第 2 个 socket 再等一遍超时。
        if self.stream.is_none() && last_err.starts_with("无法连接 CSP") {
            self.state = CspState::Reconnecting;
            self.failures = self.failures.saturating_add(1);
            let wait = backoff_ms(self.failures);
            self.next_retry_at = Some(Instant::now() + Duration::from_millis(wait));
            return Err(last_err);
        }
        // 2) fresh authentication
        self.state = if was_connected_before { CspState::Reconnecting } else { CspState::Connecting };
        match Self::open_socket(&pair.host, pair.port) {
            Ok(s) => {
                self.stream = Some(s);
                self.recv_buf.clear();
                match self.authenticate(false) {
                    Ok(()) => {
                        self.activation();
                        self.state = CspState::Connected;
                        self.connected_at = Some(Instant::now());
                        self.last_error.clear();
                        self.failures = 0;
                        self.next_retry_at = None;
                        if was_connected_before {
                            self.reconnect_count += 1;
                        }
                        if !self.save_session() {
                            self.log("DPAPI 凭据保存失败：本次配对仅在内存中有效");
                        }
                        self.log(format!("全新认证成功 {}:{}（{}ms）", pair.host, pair.port, started.elapsed().as_millis()));
                        return Ok(json!({ "ok": true, "connected": true, "via": "fresh", "host": pair.host, "port": pair.port, "generation": pair.generation, "connectMs": started.elapsed().as_millis() as u64 }));
                    }
                    Err(e) => {
                        last_err = e;
                        if self.state == CspState::AuthenticationFailed {
                            self.last_error = last_err.clone();
                            self.failures = self.failures.saturating_add(1);
                            self.next_retry_at = Some(Instant::now() + Duration::from_millis(backoff_ms(self.failures)));
                            self.drop_stream();
                            self.log(format!("认证失败：{last_err}"));
                            return Err(format!("{last_err}（可能二维码已过期，请在 CSP 中重新打开“连接智能手机”并重新配对）"));
                        }
                    }
                }
                self.drop_stream();
            }
            Err(e) => last_err = e,
        }
        let msg = if last_err.is_empty() { "无法连接 CSP".to_string() } else { last_err };
        self.note_failure(&msg);
        self.state = CspState::Disconnected;
        Err(msg)
    }

    pub fn pair_and_connect(&mut self, pair: CspPair) -> Result<Value, String> {
        validate_lan_host(&pair.host)?;
        if pair.port == 0 || pair.password.is_empty() {
            return Err("配对信息不完整".into());
        }
        self.failures = 0;
        self.next_retry_at = None;
        self.pair = Some(pair);
        let r = self.connect_stored();
        if r.is_ok() && !self.save_session() {
            self.log("配对成功，但 DPAPI 凭据保存失败：请检查数据目录写入权限");
        }
        r
    }

    pub fn disconnect(&mut self) {
        self.drop_stream();
        self.next_retry_at = None;
        self.state = if self.pair.is_some() { CspState::Disconnected } else { CspState::NotPaired };
        self.log("已断开 CSP 连接（保留配对会话）");
    }

    pub fn unpair(&mut self) {
        self.drop_stream();
        self.pair = None;
        self.state = CspState::NotPaired;
        self.failures = 0;
        self.next_retry_at = None;
        self.last_error.clear();
        let _ = std::fs::remove_file(self.session_path());
        self.log("已清除 CSP 配对会话与本地凭据");
    }

    /// Called from the polling loop when the user enabled automatic reconnect.
    /// Returns `Some(Ok/Err)` only when a connection attempt actually ran.
    pub fn auto_tick(&mut self, allow_auto: bool) -> Option<Result<Value, String>> {
        if !allow_auto || self.pair.is_none() || self.is_connected() {
            return None;
        }
        // CSP 与优动漫 PAINT 虽然同源，但进程名/Companion 服务完全独立：只有真正的
        // CLIPStudioPaint.exe 在运行时才尝试重连。只开优动漫时不要反复拨号 CSP，
        // 既避免日志/状态一直显示“正在连接 CSP”，也避免误把优动漫当成 CSP。
        if winproc::find_processes(&[CSP_EXE]).is_empty() {
            return None;
        }
        if matches!(self.state, CspState::AuthenticationFailed | CspState::ProtocolError) && self.failures >= 3 {
            // After repeated authentication failures stop silently hammering; manual action required.
            return None;
        }
        let due = self.next_retry_at.map(|t| Instant::now() >= t).unwrap_or(true);
        if !due {
            return None;
        }
        self.log("自动重连：按退避策略尝试重新连接 CSP");
        Some(self.connect_stored())
    }

    fn heartbeat_if_due(&mut self) {
        let due = self.last_hb.map(|t| t.elapsed() >= HEARTBEAT_INTERVAL).unwrap_or(true);
        if due && self.stream.is_some() {
            let reset = super::winproc::system_idle_seconds() < 15.0;
            let _ = self.send("TellHeartbeat", &json!({ "IdleTimerResetRequested": reset }));
            // 非阻塞顺带取走响应，避免写路径因心跳多等一帧
            let _ = self.drain_nonblocking();
            self.last_hb = Some(Instant::now());
        }
    }

    /// Parse one colour slot (`idx` 0 = foreground/Main, 1 = background/Sub) from a
    /// CSP state message. A single message can carry both Main and Sub groups, so the
    /// caller parses both slots instead of trusting only the active index.
    fn parse_slot(&mut self, d: &Value, idx: u8) -> Option<SlotColor> {
        let model = d.get("ColorSelectionModel").and_then(|v| v.as_str()).unwrap_or("HSV");
        let transparent = d.get("IsCurrentColorTransparent").and_then(|v| v.as_bool()).unwrap_or(false);
        let (r, g, b) = if model.eq_ignore_ascii_case("HLS") {
            let keys = if idx == 0 {
                ["HLSColorMainH", "HLSColorMainL", "HLSColorMainS"]
            } else {
                ["HLSColorSubH", "HLSColorSubL", "HLSColorSubS"]
            };
            if !keys.iter().any(|k| d.get(*k).is_some()) {
                return None;
            }
            let h = d.get(keys[0]).and_then(|v| v.as_u64()).unwrap_or(0) as f64 / MAX_U32;
            let l = d.get(keys[1]).and_then(|v| v.as_u64()).unwrap_or(0) as f64 / MAX_U32;
            let s_hls = d.get(keys[2]).and_then(|v| v.as_u64()).unwrap_or(0) as f64 / MAX_U32;
            let v_norm = l + s_hls * l.min(1.0 - l);
            let s_hsv = if v_norm > 0.0 { (2.0 * (1.0 - l / v_norm)).clamp(0.0, 1.0) } else { 0.0 };
            hsv_to_rgb((h * MAX_U32) as u32, (s_hsv * MAX_U32) as u32, (v_norm * MAX_U32) as u32)
        } else {
            let get = |k: &str| d.get(k).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let (h, s, v, present) = if idx == 0 {
                let main_present = d.get("HSVColorMainH").is_some() || d.get("HSVColorMainS").is_some() || d.get("HSVColorMainV").is_some();
                let legacy_present = d.get("HSVColorH").is_some() || d.get("HSVColorS").is_some() || d.get("HSVColorV").is_some();
                (
                    d.get("HSVColorMainH").map(|_| get("HSVColorMainH")).unwrap_or_else(|| get("HSVColorH")),
                    d.get("HSVColorMainS").map(|_| get("HSVColorMainS")).unwrap_or_else(|| get("HSVColorS")),
                    d.get("HSVColorMainV").map(|_| get("HSVColorMainV")).unwrap_or_else(|| get("HSVColorV")),
                    main_present || legacy_present,
                )
            } else {
                let sub_present = d.get("HSVColorSubH").is_some() || d.get("HSVColorSubS").is_some() || d.get("HSVColorSubV").is_some();
                let legacy_present = d.get("HSVColorH").is_some() || d.get("HSVColorS").is_some() || d.get("HSVColorV").is_some();
                (
                    d.get("HSVColorSubH").map(|_| get("HSVColorSubH")).unwrap_or_else(|| get("HSVColorH")),
                    d.get("HSVColorSubS").map(|_| get("HSVColorSubS")).unwrap_or_else(|| get("HSVColorS")),
                    d.get("HSVColorSubV").map(|_| get("HSVColorSubV")).unwrap_or_else(|| get("HSVColorV")),
                    sub_present || legacy_present,
                )
            };
            // 0/0/0 是合法黑色（H=0,S=0,V=0）；只有字段完全缺失时才视为无法解析。
            if !present {
                return None;
            }
            if s > (MAX_U32 as u32) / 200 {
                self.last_hue_u32 = h;
                self.last_sat_u32 = s;
            }
            hsv_to_rgb(h, s, v)
        };
        Some(SlotColor { r, g, b, transparent })
    }

    fn parse_color_response(&mut self, msgs: &[CspMsg]) -> Option<LinkSnapshot> {
        self.parse_color_response_matching(msgs, None)
    }

    /// 解析颜色回包；`expect_serial = Some(s)` 时只接受序号匹配或对端未带序号的老式回包，
    /// 避免上一条超时请求的迟到回应被误当成新请求的结果（尤其是最终确认校验）。
    fn parse_color_response_matching(&mut self, msgs: &[CspMsg], expect_serial: Option<u64>) -> Option<LinkSnapshot> {
        for m in msgs {
            if m.kind == TYPE_ERROR {
                continue;
            }
            if let Some(want) = expect_serial {
                if m.serial.is_some() && m.serial != Some(want) {
                    continue;
                }
            }
            if m.command != "SyncColorCircleUIState" && m.command != "SetCurrentColor" {
                continue;
            }
            let Ok(d) = serde_json::from_str::<Value>(&m.detail) else { continue };
            if d.is_null() || d.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                continue;
            }
            let idx = d.get("CurrentColorIndex").and_then(|v| v.as_i64()).unwrap_or(0).clamp(0, 1) as u8;
            let mut changed = false;
            if let Some(c) = self.parse_slot(&d, 0) {
                self.fg = c;
                changed = true;
            }
            if let Some(c) = self.parse_slot(&d, 1) {
                self.bg = c;
                changed = true;
            }
            if changed {
                self.active = idx;
                return Some(self.snapshot());
            }
        }
        None
    }

    fn snapshot(&self) -> LinkSnapshot {
        LinkSnapshot { fg: self.fg.clone(), bg: self.bg.clone(), active: self.active }
    }

    /// Request the current colour state of both slots; returns `None` on timeout.
    fn request_state(&mut self, timeout: Duration) -> Option<LinkSnapshot> {
        self.request_state_collect(timeout).0
    }

    /// Same request as `request_state`, but also returns any CSP ERROR replies observed while
    /// waiting, so the final write can report a rejected SetCurrentColor instead of assuming
    /// the optimistic "sent" state was applied.
    fn request_state_collect(&mut self, timeout: Duration) -> (Option<LinkSnapshot>, Vec<CspMsg>) {
        // 先取走已到达的迟到帧与上一轮可能残留的错误回复，再记录本轮发送水位。
        // 错误回复保留下来交给调用方按 serial 匹配，避免刚发出的 SetCurrentColor 错误在窗口内被丢弃。
        let mut errors: Vec<CspMsg> = self
            .drain_nonblocking()
            .into_iter()
            .filter(|m| m.kind == TYPE_ERROR)
            .collect();
        let serial = match self.send(
            "SyncColorCircleUIState",
            &json!({
                "IsManipulating": false,
                "HSVColorMainH": 0, "HSVColorMainS": 0, "HSVColorMainV": 0,
                "CurrentColorIndex": 0,
                "ColorSelectionModel": "HSV"
            }),
        ) {
            Ok(s) => s,
            Err(_) => return (None, Vec::new()),
        };
        self.pending_state = Some(Instant::now());
        let deadline = Instant::now() + timeout;
        loop {
            let remain = deadline.saturating_duration_since(Instant::now());
            if remain.is_zero() || self.stream.is_none() {
                // 超时必须清掉在途标记，否则下一轮 poll_read 会误以为请求仍在途而跳过刷新。
                self.pending_state = None;
                return (None, errors);
            }
            let msgs = self.recv(remain.min(Duration::from_millis(120)));
            for m in &msgs {
                if m.kind == TYPE_ERROR {
                    errors.push(m.clone());
                }
            }
            if let Some(s) = self.parse_color_response_matching(&msgs, Some(serial)) {
                self.pending_state = None;
                return (Some(s), errors);
            }
        }
    }

    /// 取色会话开始时的轻量原色快照（仅用于取消恢复），限时 180ms，不改变 verified 状态。
    pub fn preview_snapshot(&mut self) -> Option<LinkSnapshot> {
        if self.stream.is_none() || self.state != CspState::Connected {
            return None;
        }
        self.heartbeat_if_due();
        if self.stream.is_none() {
            return None;
        }
        self.request_state(Duration::from_millis(180))
    }

    /// 轮询专用轻量读取：先非阻塞取推送，再限时 35ms 请求状态；超时未回时回退缓存快照，
    /// 只有真实连接断开才报错，避免对端偶发慢响应把 software.poll 卡到 900ms。
    pub fn poll_read(&mut self) -> Result<LinkSnapshot, String> {
        if !self.is_connected() {
            return Err("CSP 未连接".into());
        }
        self.heartbeat_if_due();
        if !self.is_connected() {
            return Err("CSP 连接已断开".into());
        }
        let drained = self.drain_nonblocking();
        if let Some(s) = self.parse_color_response(&drained) {
            self.pending_state = None;
            self.verified = true;
            return Ok(s);
        }
        // 单飞：上一条 SyncColorCircleUIState 还在路上（<45ms）时只做非阻塞 drain 并立即返回缓存，
        // 下一次 fast-watch tick（5ms）会最先取到它的回应；CSP 的 UI 线程不再被重复请求淹没。
        if let Some(sent_at) = self.pending_state {
            if sent_at.elapsed() < Duration::from_millis(45) {
                return Ok(self.snapshot());
            }
        }
        // 仅当没有在途请求或上一条已超时 >45ms 才发新请求；等待上限 16ms 贴近 CSP 约 15.6ms 的 UI 帧，
        // 回应稍晚到达也会被下一次 5ms drain 立即取到。
        match self.request_state(Duration::from_millis(16)) {
            Some(s) => {
                self.pending_state = None;
                self.verified = true;
                Ok(s)
            }
            None => {
                if !self.is_connected() || self.stream.is_none() {
                    Err("CSP 连接已断开".into())
                } else {
                    Ok(self.snapshot())
                }
            }
        }
    }
    /// Read the current colour slots (stale-state request forces a full reply).
    pub fn read(&mut self) -> Result<LinkSnapshot, String> {
        if self.stream.is_none() {
            return Err("CSP 未连接".into());
        }
        self.heartbeat_if_due();
        if self.stream.is_none() {
            return Err("CSP 连接已断开".into());
        }
        match self.request_state(Duration::from_millis(900)) {
            Some(s) => {
                // Real colour state came back from CSP: this connection has completed a live round-trip.
                self.verified = true;
                Ok(s)
            }
            None => {
                if self.stream.is_none() {
                    Err("CSP 连接已断开".into())
                } else {
                    Err("CSP 未返回颜色状态".into())
                }
            }
        }
    }

    fn set_color_command(&mut self, slot: u8, rgb: Rgb, transparent: bool) -> Result<u64, String> {
        let (mut h, mut s, v) = rgb_to_hsv_u32(rgb.r, rgb.g, rgb.b);
        if (s as f64) < MAX_U32 * 0.005 {
            h = self.last_hue_u32;
        }
        if (v as f64) < MAX_U32 * 0.005 {
            s = self.last_sat_u32;
        }
        self.send(
            "SetCurrentColor",
            &json!({
                "ColorSpaceKind": "HSV",
                "IsColorTransparent": transparent,
                "HSVColorH": h, "HSVColorS": s, "HSVColorV": v,
                "ColorIndex": slot
            }),
        )
    }

    /// Write one slot with a low-latency fire-and-forget TCP write.
    /// CSP 的 SetCurrentColor 响应要等其 UI 线程下一帧（约 15ms），因此这里不阻塞等响应；
    /// 命令按 TCP 顺序送达，颜色状态由随后的 software.read / poll 回读校验。
    /// `drain_response` 为 false 时跳过每帧非阻塞读（避免 setsockopt/recv 系统调用），
    /// 响应由最终确认的 `request_state` 或周期性的 drain 统一取走。
    fn write_slot(&mut self, slot: u8, rgb: Rgb, transparent: bool, drain_response: bool, optimistic: bool) -> CspWriteAck {
        let mut ack = CspWriteAck {
            slot,
            transparent,
            sent: false,
            serial: None,
            response_received: false,
            applied: false,
            verified: false,
            read_back: None,
            error: None,
        };
        let serial = match self.set_color_command(slot, rgb, transparent) {
            Ok(s) => s,
            Err(e) => {
                ack.error = Some(e);
                return ack;
            }
        };
        ack.sent = true;
        ack.serial = Some(serial);
        if !drain_response {
            // 只有实时预览允许“仅发送成功”的乐观状态；最终确认必须等响应或回读。
            if optimistic {
                ack.applied = true;
            }
            return ack;
        }
        let msgs = self.drain_nonblocking();
        for m in &msgs {
            // 只把本次 SetCurrentColor 的错误（或协议未带序号的错误）算到本次写入；
            // 之前被覆盖的预览命令留下的错误不能误伤最终确认。
            if m.kind == TYPE_ERROR && (m.serial == Some(serial) || m.serial.is_none()) {
                ack.error = Some(format!("CSP 返回错误: {}", m.detail.chars().take(160).collect::<String>()));
                ack.applied = false;
                return ack;
            }
            if m.command == "SetCurrentColor" && m.serial == Some(serial) {
                ack.response_received = true;
                ack.applied = true;
                ack.verified = true;
                self.verified = true;
            }
        }
        if ack.error.is_none() && optimistic {
            ack.applied = true;
        }
        ack
    }

    /// 非阻塞读取当前已到达的帧（不等待下一帧），用于低延迟写入后顺手取走响应。
    fn drain_nonblocking(&mut self) -> Vec<CspMsg> {
        let mut chunk = [0u8; 16384];
        let Some(stream) = self.stream.as_mut() else { return Vec::new() };
        let was_nonblocking = stream.set_nonblocking(true).is_ok();
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    self.recv_buf.extend_from_slice(&chunk[..n]);
                    self.last_rx = Some(Instant::now());
                    if self.recv_buf.len() > MAX_RECV_BUF { break; }
                }
                Err(_) => break,
            }
        }
        if was_nonblocking {
            let _ = stream.set_nonblocking(false);
        }
        if self.recv_buf.len() > MAX_RECV_BUF {
            self.recv_buf.clear();
            return Vec::new();
        }
        let (msgs, rest) = parse_messages(&self.recv_buf);
        self.recv_buf = rest;
        self.rx_messages += msgs.len() as u64;
        msgs
    }

    /// 实时预览专用：只发送 SetCurrentColor，不等待响应/回读（TCP 非阻塞直写）。
    pub fn write_fast(&mut self, spec: &WriteSpec) -> Result<CspWriteOutcome, String> {
        self.write_impl(spec, true)
    }

    fn write_impl(&mut self, spec: &WriteSpec, preview: bool) -> Result<CspWriteOutcome, String> {
        if self.stream.is_none() || self.state != CspState::Connected {
            return Err("CSP 未连接".into());
        }
        self.heartbeat_if_due();
        if self.stream.is_none() {
            return Err("CSP 连接已断开".into());
        }
        // Drain server responses/keep-alive at most every 80ms in realtime preview; final
        // write() uses forced drain/readback. Latest-value single-slot coalescing means
        // skipped responses belong to superseded colours and are safe to drop.
        let drain_response = if preview {
            // 快速反向监听有在途的 SyncColorCircleUIState 时不要抢读并丢弃它的回应。
            self.pending_state.is_none()
                && self
                    .last_preview_drain
                    .map(|t| t.elapsed() >= Duration::from_millis(80))
                    .unwrap_or(true)
        } else {
            true
        };
        if preview && drain_response {
            self.last_preview_drain = Some(Instant::now());
        }
        let optimistic = preview;
        match spec.op.as_str() {
            "swap" => Err("CSP Companion 协议不支持交换主副色，请在 CSP 中按 X 手动交换".into()),
            "fg" => {
                let fg = self.write_slot(0, spec.rgb, spec.transparent, drain_response, optimistic);
                Ok(CspWriteOutcome { snapshot: self.snapshot(), fg: Some(fg), bg: None, readback_ms: 0.0 })
            }
            "bg" => {
                let bg = self.write_slot(1, spec.rgb, spec.transparent, drain_response, optimistic);
                Ok(CspWriteOutcome { snapshot: self.snapshot(), fg: None, bg: Some(bg), readback_ms: 0.0 })
            }
            "both" => {
                let bg_rgb = spec.bg.unwrap_or(spec.rgb);
                // Foreground first (it also activates the main slot), then the background slot.
                let fg = self.write_slot(0, spec.rgb, spec.transparent, drain_response, optimistic);
                let bg = if self.stream.is_some() {
                    self.write_slot(1, bg_rgb, false, drain_response, optimistic)
                } else {
                    CspWriteAck { slot: 1, transparent: false, sent: false, serial: None, response_received: false, applied: false, verified: false, read_back: None, error: Some("前一次写入后连接已断开".into()) }
                };
                // Leave the main slot active again.
                if self.stream.is_some() {
                    let _ = self.set_color_command(0, spec.rgb, spec.transparent);
                }
                Ok(CspWriteOutcome { snapshot: self.snapshot(), fg: Some(fg), bg: Some(bg), readback_ms: 0.0 })
            }
            other => Err(format!("未知的写入槽位: {other}")),
        }
    }

    /// 普通写入 / 最终确认：先发送，再回读状态校验；只有回读一致才 verified。
    pub fn write(&mut self, spec: &WriteSpec) -> Result<CspWriteOutcome, String> {
        let mut outcome = self.write_impl(spec, false)?;
        if outcome.all_verified() {
            return Ok(outcome);
        }
        // 若已明确收到 CSP 错误回复（例如颜色不允许），不得再用旧状态把 applied 写成 true。
        let explicit_error = outcome.fg.as_ref().and_then(|a| a.error.as_ref()).is_some()
            || outcome.bg.as_ref().and_then(|a| a.error.as_ref()).is_some();
        if explicit_error {
            return Ok(outcome);
        }
        let t_read = Instant::now();
        let (mut maybe_snap, mut errors) = self.request_state_collect(Duration::from_millis(180));
        // CSP 在高频连续写入或界面短暂繁忙时，回读可能比 180ms 窗口慢；此时命令其实已送达，
        // 直接判失败会触发保护性退避并造成后续写入连锁失败。再给一次更宽裕的回读窗口（仅超时路径）。
        if maybe_snap.is_none() && self.stream.is_some() && self.state == CspState::Connected {
            std::thread::sleep(Duration::from_millis(40));
            let (snap2, errors2) = self.request_state_collect(Duration::from_millis(700));
            if snap2.is_some() {
                maybe_snap = snap2;
            }
            errors.extend(errors2);
        }
        outcome.readback_ms = t_read.elapsed().as_secs_f64() * 1000.0;
        // 将等待回读期间收到的 SetCurrentColor 错误绑定到对应槽位，并阻止它被标成 applied。
        for err in &errors {
            if err.kind != TYPE_ERROR {
                continue;
            }
            let msg = format!("CSP 返回错误: {}", err.detail.chars().take(160).collect::<String>());
            let mut matched = false;
            if let Some(ack) = outcome.fg.as_mut() {
                if ack.serial.is_some() && (err.serial == ack.serial || err.serial.is_none()) {
                    ack.error = Some(msg.clone());
                    ack.applied = false;
                    ack.verified = false;
                    matched = true;
                }
            }
            if !matched {
                if let Some(ack) = outcome.bg.as_mut() {
                    if ack.serial.is_some() && (err.serial == ack.serial || err.serial.is_none()) {
                        ack.error = Some(msg);
                        ack.applied = false;
                        ack.verified = false;
                    }
                }
            }
        }
        if let Some(snap) = maybe_snap {
            outcome.snapshot = snap.clone();
            if let Some(ack) = outcome.fg.as_mut() {
                ack.read_back = Some(snap.fg.clone());
                if ack.error.is_none() && color_matches(&snap.fg, spec.rgb, spec.transparent) {
                    ack.response_received = true;
                    ack.applied = true;
                    ack.verified = true;
                    self.verified = true;
                }
            }
            if let Some(ack) = outcome.bg.as_mut() {
                let bg_rgb = spec.bg.unwrap_or(spec.rgb);
                ack.read_back = Some(snap.bg.clone());
                if ack.error.is_none() && color_matches(&snap.bg, bg_rgb, false) {
                    ack.response_received = true;
                    ack.applied = true;
                    ack.verified = true;
                    self.verified = true;
                }
            }
        }
        Ok(outcome)
    }

    pub fn verified(&self) -> bool {
        self.verified
    }

    pub fn status(&mut self) -> Value {
        let connected = self.is_connected();
        let paired = self.pair.is_some();
        let state = if !paired {
            CspState::NotPaired
        } else if connected {
            CspState::Connected
        } else {
            self.state
        };
        let (host, port, generation) = match &self.pair {
            Some(p) => (p.host.clone(), p.port, p.generation.clone()),
            None => (String::new(), 0, String::new()),
        };
        let install = detect_install();
        let running_procs = winproc::find_processes(&[CSP_EXE]);
        let running = !running_procs.is_empty();
        let pids: Vec<u32> = running_procs.iter().map(|(p, _)| *p).collect();
        let version = install
            .as_ref()
            .map(|i| {
                if !i.product_version.is_empty() {
                    i.product_version.clone()
                } else {
                    i.version.clone()
                }
            })
            .unwrap_or_default();
        let message = match state {
            CspState::Connected => {
                if self.verified {
                    "已连接 CSP Companion Mode，且已完成颜色状态回读验证。"
                } else {
                    "已连接 CSP Companion Mode，但尚未完成颜色状态回读验证。"
                }
            }
            CspState::PairedIdle => "已保存配对会话，但当前未连接；点击“连接”重试，或重新扫码配对。",
            CspState::Connecting => "正在连接 CSP Companion…",
            CspState::Authenticating => "正在认证配对凭据…",
            CspState::Reconnecting => "连接已断开，正在按退避策略自动重连（1s/2s/4s/8s/15s/30s）。",
            CspState::Disconnected => "CSP 连接已断开；可手动重连或等待自动重连。",
            CspState::AuthenticationFailed => "CSP 认证失败：配对二维码可能已过期，请重新扫码或粘贴新的配对链接。",
            CspState::ProtocolError => "CSP 协议异常：收到超限或无法解析的数据，已断开连接。",
            CspState::NotPaired => "未配对：在 CSP 命令栏点击“连接智能手机”显示二维码，然后点击“扫描屏幕二维码”或粘贴配对链接。",
        };
        json!({
            "id": ADAPTER_ID,
            "name": "Clip Studio Paint (Companion Mode)",
            "state": state.as_str(),
            "connected": connected,
            "paired": paired,
            "installed": install.is_some(),
            "running": running,
            "pids": pids,
            "version": version,
            "install": install,
            "host": host,
            "port": port,
            "generation": generation,
            "verified": self.verified,
            "verificationNote": "Companion Mode 协议实现基于公开资料（待实机验证）；只有在真实 CSP 上完成过颜色状态回读（或写入回读一致）后 verified 才为 true。TCP 连通 / 配对成功不代表颜色已应用。",
            "message": message,
            "lastError": if self.last_error.is_empty() { Value::Null } else { json!(self.last_error) },
            "reconnectAttempts": self.failures,
            "nextRetryMs": self.next_retry_at.map(|t| t.saturating_duration_since(Instant::now()).as_millis() as u64),
            "reconnectCount": self.reconnect_count,
            "rxMessages": self.rx_messages,
            "bufferBytes": self.recv_buf.len(),
            "credentialProtection": "dpapi",
            "snapshot": if connected || paired { Some(super::photoshop::snapshot_json(&self.snapshot())) } else { None },
            "capabilities": { "foreground": true, "background": true, "transparent": true, "swap": false, "multiInstance": false, "both": true, "method": "Companion Mode TCP + QR 配对（串行号 + 回读校验）" },
            "diagnostics": self.diag.iter().rev().take(16).cloned().collect::<Vec<_>>(),
        })
    }
}

/// Scan a captured screen image for a CSP Companion QR code. Returns the decoded pair.
pub fn scan_qr_in_rgba(width: usize, height: usize, pixel: &dyn Fn(usize, usize) -> [u8; 4]) -> Result<CspPair, String> {
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| {
        let p = pixel(x, y);
        // BT.601 luma
        ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8
    });
    let grids = prepared.detect_grids();
    let mut last_err: Option<String> = None;
    for grid in grids {
        match grid.decode() {
            Ok((_, content)) => match decode_qr_url(&content) {
                Ok(pair) => return Ok(pair),
                Err(e) => last_err = Some(e),
            },
            Err(_) => {}
        }
    }
    Err(last_err.unwrap_or_else(|| "屏幕中没有识别到 CSP 配对二维码".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg_bytes(kind: u8, command: &str, serial: u64, detail: &str) -> Vec<u8> {
        let mut v = vec![kind];
        v.extend_from_slice(format!("$command={command}\x1e$serial={serial}\x1e$detail={detail}\x1e\x00").as_bytes());
        v
    }

    #[test]
    fn qr_url_domain_and_lan_are_validated() {
        assert!(decode_qr_url("https://evil.example/rc/zh?s=00").is_err());
        assert!(decode_qr_url("https://companion.clip-studio.com/rc/zh").is_err());
        assert!(validate_lan_host("127.0.0.1").is_ok());
        assert!(validate_lan_host("192.168.1.20").is_ok());
        assert!(validate_lan_host("10.0.0.5").is_ok());
        assert!(validate_lan_host("8.8.8.8").is_err());
        assert!(validate_lan_host("not-an-ip").is_err());
    }

    #[test]
    fn qr_url_decodes_roundtrip() {
        let plain = "192.168.1.10,10.0.0.2\t52000\tsecret-pass\tG#1:2022.12";
        let s = hex::encode(xor_cycle(plain.as_bytes(), &REMOTE_KEY));
        let p = decode_qr_url(&format!("https://companion.clip-studio.com/rc/zh?s={s}")).unwrap();
        assert_eq!(p.host, "192.168.1.10");
        assert_eq!(p.port, 52000);
        assert_eq!(p.password, "secret-pass");
        assert_eq!(p.generation, "G#1:2022.12");
        // Debug must redact the password.
        assert!(!format!("{p:?}").contains("secret-pass"));
    }

    #[test]
    fn parse_messages_handles_partial_and_coalesced_packets() {
        let mut buf = Vec::new();
        buf.extend(msg_bytes(TYPE_SUCCESS, "Authenticate", 1, "{}"));
        buf.extend(msg_bytes(TYPE_SUCCESS, "TellHeartbeat", 2, "{}"));
        // two messages in one buffer
        let (msgs, rest) = parse_messages(&buf);
        assert_eq!(msgs.len(), 2);
        assert!(rest.is_empty());
        assert_eq!(msgs[0].serial, Some(1));
        assert_eq!(msgs[1].command, "TellHeartbeat");
        // split a third message in two chunks (TCP fragmentation)
        let third = msg_bytes(TYPE_SUCCESS, "SyncColorCircleUIState", 3, r#"{"HSVColorH":0}"#);
        let cut = third.len() / 2;
        let (m1, rest1) = parse_messages(&third[..cut]);
        assert!(m1.is_empty());
        assert_eq!(rest1.len(), cut);
        let mut combined = rest1;
        combined.extend_from_slice(&third[cut..]);
        let (m2, rest2) = parse_messages(&combined);
        assert_eq!(m2.len(), 1);
        assert_eq!(m2[0].command, "SyncColorCircleUIState");
        assert_eq!(m2[0].serial, Some(3));
        assert!(rest2.is_empty());
    }

    #[test]
    fn parse_messages_skips_garbage_without_panicking() {
        let mut buf = vec![0x00, 0x00, 0xFF, 0x1E, 0x00];
        buf.extend(msg_bytes(TYPE_ERROR, "", 9, "denied"));
        buf.extend_from_slice(&[0x15, 0x41, 0x42, 0x1E, 0x00]);
        let (msgs, rest) = parse_messages(&buf);
        assert!(rest.is_empty());
        assert!(msgs.iter().any(|m| m.kind == TYPE_ERROR && m.serial == Some(9)));
    }

    #[test]
    fn serials_increment_and_are_embedded() {
        let a = build_message("Authenticate", &json!([]), 1);
        let b = build_message("TellHeartbeat", &json!({}), 2);
        assert!(String::from_utf8_lossy(&a).contains("$serial=1"));
        assert!(String::from_utf8_lossy(&b).contains("$serial=2"));
    }

    #[test]
    fn backoff_follows_the_required_schedule() {
        // 第十三轮把重连退避上限从 30s 收紧到 4s，这里同步实际常量。
        assert_eq!(backoff_ms(1), 300);
        assert_eq!(backoff_ms(2), 600);
        assert_eq!(backoff_ms(3), 1_000);
        assert_eq!(backoff_ms(4), 1_500);
        assert_eq!(backoff_ms(5), 2_500);
        assert_eq!(backoff_ms(6), 4_000);
        assert_eq!(backoff_ms(99), 4_000);
    }

    #[test]
    fn color_matching_allows_hsv_rounding_but_detects_real_difference() {
        let slot = SlotColor { r: 100, g: 150, b: 200, transparent: false };
        assert!(color_matches(&slot, Rgb { r: 100, g: 150, b: 200 }, false));
        assert!(color_matches(&slot, Rgb { r: 101, g: 149, b: 200 }, false));
        assert!(!color_matches(&slot, Rgb { r: 110, g: 150, b: 200 }, false));
        assert!(!color_matches(&slot, Rgb { r: 100, g: 150, b: 200 }, true));
        let t = SlotColor { r: 0, g: 0, b: 0, transparent: true };
        assert!(color_matches(&t, Rgb { r: 1, g: 2, b: 3 }, true));
    }

    #[test]
    fn hsv_roundtrip_stays_within_tolerance() {
        for &(r, g, b) in &[(0u8, 0u8, 0u8), (255, 255, 255), (18, 52, 86), (200, 100, 50), (1, 2, 3)] {
            let (h, s, v) = rgb_to_hsv_u32(r, g, b);
            let (r2, g2, b2) = hsv_to_rgb(h, s, v);
            assert!((r as i32 - r2 as i32).abs() <= 2, "{r},{g},{b} -> {r2},{g2},{b2}");
            assert!((g as i32 - g2 as i32).abs() <= 2);
            assert!((b as i32 - b2 as i32).abs() <= 2);
        }
    }

    #[test]
    fn dpapi_roundtrip_works_for_current_user() {
        let secret = b"artkit-csp-pairing-secret";
        let blob = dpapi_protect(secret).expect("DPAPI protect available on Windows");
        assert_ne!(blob, secret);
        let back = dpapi_unprotect(&blob).expect("DPAPI unprotect");
        assert_eq!(back, secret);
    }

    #[test]
    fn session_file_never_contains_plaintext_password() {
        let dir = std::env::temp_dir().join(format!("artkit-csp-session-test-{}-{}", std::process::id(), now_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut link = CspLink::new(&dir);
        link.pair = Some(CspPair { host: "127.0.0.1".into(), port: 52000, password: "PLAINTEXT-SECRET".into(), generation: "G#1".into(), via: "test".into() });
        assert!(link.save_session());
        let text = std::fs::read_to_string(dir.join(SESSION_FILE)).unwrap();
        assert!(!text.contains("PLAINTEXT-SECRET"), "password leaked into session file");
        assert!(text.contains("passwordEnc"));
        // reload decrypts transparently
        let mut link2 = CspLink::new(&dir);
        assert!(link2.has_session());
        assert_eq!(link2.pair.as_ref().unwrap().password, "PLAINTEXT-SECRET");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn now_nanos() -> u128 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    }

    #[test]
    fn initial_state_is_not_paired() {
        let dir = std::env::temp_dir().join(format!("artkit-csp-empty-{}-{}", std::process::id(), now_nanos()));
        let link = CspLink::new(&dir);
        assert_eq!(link.state(), CspState::NotPaired);
    }

    // ---------- local mock CSP Companion server (phase 12.1 protocol tests) ----------

    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MockState {
        slots: [(u32, u32, u32); 2],
        transparent: bool,
        active: u8,
        authenticated: u32,
        set_commands: u32,
        fail_auth: bool,
        fragment: bool,
        garbage: bool,
        close_after_commands: Option<u32>,
        commands_seen: Vec<String>,
    }

    fn mock_reply(kind: u8, command: &str, serial: Option<u64>, detail: &str) -> Vec<u8> {
        let mut v = vec![kind];
        v.extend_from_slice(format!("$command={command}\x1e").as_bytes());
        if let Some(s) = serial {
            v.extend_from_slice(format!("$serial={s}\x1e").as_bytes());
        }
        v.extend_from_slice(format!("$detail={detail}\x1e\x00").as_bytes());
        v
    }

    fn spawn_mock(configure: impl FnOnce(&mut MockState)) -> (u16, Arc<Mutex<MockState>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(MockState::default()));
        configure(&mut state.lock().unwrap());
        let st = state.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(80)));
                let mut buf: Vec<u8> = Vec::new();
                let mut closed = false;
                while !closed {
                    let mut chunk = [0u8; 4096];
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        Err(e) if e.kind() == ErrorKind::TimedOut || e.kind() == ErrorKind::WouldBlock => {
                            // keep waiting for the next request, but exit if the peer is gone
                            if stream.write(&[]).is_err() {
                                break;
                            }
                            continue;
                        }
                        Err(_) => break,
                    }
                    let (msgs, rest) = parse_messages(&buf);
                    buf = rest;
                    for m in msgs {
                        let mut g = st.lock().unwrap();
                        if g.commands_seen.len() > 500 {
                            g.commands_seen.clear();
                        }
                        g.commands_seen.push(m.command.clone());
                        let out: Vec<u8> = match m.command.as_str() {
                            "Authenticate" => {
                                if g.fail_auth {
                                    mock_reply(TYPE_ERROR, "Authenticate", m.serial, "auth rejected")
                                } else {
                                    g.authenticated += 1;
                                    mock_reply(TYPE_SUCCESS, "Authenticate", m.serial, "{}")
                                }
                            }
                            "SyncColorCircleUIState" => {
                                let detail = json!({
                                    "CurrentColorIndex": g.active,
                                    "ColorSelectionModel": "HSV",
                                    "IsCurrentColorTransparent": g.transparent,
                                    "HSVColorMainH": g.slots[0].0, "HSVColorMainS": g.slots[0].1, "HSVColorMainV": g.slots[0].2,
                                    "HSVColorSubH": g.slots[1].0, "HSVColorSubS": g.slots[1].1, "HSVColorSubV": g.slots[1].2,
                                })
                                .to_string();
                                mock_reply(TYPE_SUCCESS, "SyncColorCircleUIState", m.serial, &detail)
                            }
                            "SetCurrentColor" => {
                                g.set_commands += 1;
                                if let Ok(d) = serde_json::from_str::<Value>(&m.detail) {
                                    let idx = d.get("ColorIndex").and_then(|v| v.as_u64()).unwrap_or(0).clamp(0, 1) as usize;
                                    let h = d.get("HSVColorH").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                                    let s = d.get("HSVColorS").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                                    let v = d.get("HSVColorV").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                                    let tr = d.get("IsColorTransparent").and_then(|v| v.as_bool()).unwrap_or(false);
                                    g.slots[idx] = (h, s, v);
                                    g.transparent = tr;
                                    g.active = idx as u8;
                                }
                                let mut r = mock_reply(TYPE_SUCCESS, "SetCurrentColor", m.serial, "{}");
                                if let Some(limit) = g.close_after_commands {
                                    if g.set_commands >= limit {
                                        closed = true;
                                    }
                                }
                                r
                            }
                            _ => Vec::new(),
                        };
                        if !out.is_empty() {
                            let mut payload = Vec::new();
                            if g.garbage && g.authenticated > 0 && g.set_commands == 0 {
                                // a stray malformed frame must be skipped, not crash the client
                                payload.extend_from_slice(&[0x00, 0xFF, 0x1E, 0x00]);
                            }
                            payload.extend_from_slice(&out);
                            if g.fragment && payload.len() > 3 {
                                let cut = payload.len() / 2;
                                let _ = stream.write_all(&payload[..cut]);
                                let _ = stream.flush();
                                std::thread::sleep(Duration::from_millis(8));
                                let _ = stream.write_all(&payload[cut..]);
                            } else {
                                let _ = stream.write_all(&payload);
                            }
                            let _ = stream.flush();
                        }
                        if closed {
                            break;
                        }
                    }
                }
            }
        });
        (port, state)
    }

    fn test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("artkit-csp-{tag}-{}-{}", std::process::id(), now_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn pair_for(port: u16) -> CspPair {
        CspPair { host: "127.0.0.1".into(), port, password: "test-pair-password".into(), generation: "G#1:2022.12".into(), via: "test".into() }
    }

    #[test]
    fn mock_protocol_auth_write_fg_bg_both_transparent_and_restore() {
        let (port, state) = spawn_mock(|s| {
            s.fragment = true;
            s.garbage = true;
        });
        let dir = test_dir("mock-full");
        let mut link = CspLink::new(&dir);
        let r = link.pair_and_connect(pair_for(port)).expect("connect against mock server");
        assert_eq!(r["connected"], true);
        assert_eq!(link.state(), CspState::Connected);
        assert_eq!(link.status()["state"], "connected");

        // fg write, HSV read-back verified
        let spec = WriteSpec { op: "fg".into(), rgb: Rgb { r: 18, g: 52, b: 86 }, bg: None, transparent: false };
        let out = link.write(&spec).unwrap();
        let fg = out.fg.clone().unwrap();
        assert!(fg.sent && fg.applied && fg.verified, "fg ack: {fg:?}");
        assert!(out.all_verified());
        assert!(color_matches(fg.read_back.as_ref().unwrap(), spec.rgb, false));

        // both: foreground AND background are actually written and verified separately
        let both = WriteSpec { op: "both".into(), rgb: Rgb { r: 200, g: 100, b: 50 }, bg: Some(Rgb { r: 10, g: 220, b: 30 }), transparent: false };
        let out = link.write(&both).unwrap();
        assert!(out.fg.as_ref().unwrap().verified, "both fg: {:?}", out.fg);
        assert!(out.bg.as_ref().unwrap().verified, "both bg: {:?}", out.bg);
        assert!(out.all_verified());
        {
            let g = state.lock().unwrap();
            assert!(g.set_commands >= 3, "both must issue separate SetCurrentColor commands (got {})", g.set_commands);
            let (h0, s0, v0) = g.slots[0];
            let (r0, g0, b0) = hsv_to_rgb(h0, s0, v0);
            assert!(color_matches(&SlotColor { r: r0, g: g0, b: b0, transparent: false }, both.rgb, false));
            let (h1, s1, v1) = g.slots[1];
            let (r1, g1, b1) = hsv_to_rgb(h1, s1, v1);
            assert!(color_matches(&SlotColor { r: r1, g: g1, b: b1, transparent: false }, both.bg.unwrap(), false));
            // active slot restored to main after a "both" write
            assert_eq!(g.active, 0);
        }

        // bg-only write
        let bg = WriteSpec { op: "bg".into(), rgb: Rgb { r: 1, g: 2, b: 3 }, bg: None, transparent: false };
        let out = link.write(&bg).unwrap();
        assert!(out.fg.is_none());
        assert!(out.bg.as_ref().unwrap().verified);

        // transparent fg, then restore opaque
        let tr = WriteSpec { op: "fg".into(), rgb: Rgb { r: 255, g: 255, b: 255 }, bg: None, transparent: true };
        let out = link.write(&tr).unwrap();
        let fg = out.fg.clone().unwrap();
        assert!(fg.verified && fg.read_back.as_ref().unwrap().transparent, "transparent: {fg:?}");
        let restore = WriteSpec { op: "fg".into(), rgb: Rgb { r: 240, g: 240, b: 240 }, bg: None, transparent: false };
        let out = link.write(&restore).unwrap();
        let fg = out.fg.clone().unwrap();
        assert!(fg.verified && !fg.read_back.as_ref().unwrap().transparent, "restore: {fg:?}");

        // read returns mock state
        let snap = link.read().unwrap();
        assert!(color_matches(&snap.fg, restore.rgb, false));

        // session persisted with DPAPI and reloads
        let mut link2 = CspLink::new(&dir);
        assert!(link2.has_session());
        assert_eq!(link2.state(), CspState::PairedIdle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_protocol_auth_failure_is_reported() {
        let (port, _state) = spawn_mock(|s| s.fail_auth = true);
        let dir = test_dir("mock-authfail");
        let mut link = CspLink::new(&dir);
        let err = link.pair_and_connect(pair_for(port)).unwrap_err();
        assert!(err.contains("拒绝认证"), "unexpected error: {err}");
        assert_eq!(link.state(), CspState::AuthenticationFailed);
        assert!(!link.is_connected());
        // no session file saved on failed pairing
        assert!(!dir.join(SESSION_FILE).exists());
        // unauthorized / non-LAN hosts are refused before any socket is opened
        let mut bad = pair_for(port);
        bad.host = "8.8.8.8".into();
        assert!(link.pair_and_connect(bad).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_protocol_eof_triggers_reconnect_state_and_backoff() {
        let (port, _state) = spawn_mock(|s| s.close_after_commands = Some(1));
        let dir = test_dir("mock-eof");
        let mut link = CspLink::new(&dir);
        link.pair_and_connect(pair_for(port)).unwrap();
        let spec = WriteSpec { op: "fg".into(), rgb: Rgb { r: 5, g: 6, b: 7 }, bg: None, transparent: false };
        // The mock closes after acking SetCurrentColor, so the read-back hits EOF.
        let out = link.write(&spec);
        if let Ok(o) = &out {
            assert!(!o.all_verified(), "EOF before read-back must not count as verified");
        }
        // Drive the reader until EOF is observed (allow the mock server thread time to close the socket).
        let wait_deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < wait_deadline {
            let _ = link.read();
            if !link.is_connected() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!link.is_connected());
        assert!(matches!(link.state(), CspState::Reconnecting | CspState::Disconnected | CspState::ProtocolError), "state: {:?}", link.state());
        let st = link.status();
        assert!(st["reconnectAttempts"].as_u64().unwrap() >= 1, "state={:?} st={st}", link.state());
        assert!(st["nextRetryMs"].as_u64().is_some(), "backoff timer must be armed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_protocol_malformed_set_reply_is_not_verified() {
        // A server that accepts the auth but replies with an error to SetCurrentColor.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        Err(_) => continue,
                    }
                    let (msgs, rest) = parse_messages(&buf);
                    buf = rest;
                    for m in msgs {
                        let out = if m.command == "SetCurrentColor" {
                            mock_reply(TYPE_ERROR, "SetCurrentColor", m.serial, "color not allowed")
                        } else if m.command == "Authenticate" {
                            mock_reply(TYPE_SUCCESS, "Authenticate", m.serial, "{}")
                        } else {
                            mock_reply(TYPE_SUCCESS, "SyncColorCircleUIState", m.serial, r#"{"CurrentColorIndex":0,"ColorSelectionModel":"HSV","HSVColorMainH":0,"HSVColorMainS":0,"HSVColorMainV":0}"#)
                        };
                        let _ = stream.write_all(&out);
                        let _ = stream.flush();
                    }
                }
            }
        });
        let dir = test_dir("mock-seterr");
        let mut link = CspLink::new(&dir);
        link.pair_and_connect(pair_for(port)).unwrap();
        let spec = WriteSpec { op: "fg".into(), rgb: Rgb { r: 9, g: 9, b: 9 }, bg: None, transparent: false };
        let out = link.write(&spec).unwrap();
        let fg = out.fg.clone().unwrap();
        assert!(fg.sent);
        assert!(!fg.applied && !fg.verified, "error reply must not be applied: {fg:?}");
        assert!(fg.error.is_some());
        assert!(!out.all_verified());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 使用本机 ArtKit 真实数据目录中已有的 CSP 配对会话做一次真实读取/写入/还原。
    /// 需要 CSP 正在运行且当前会话仍然有效；不打印会话内容或密码。
    #[test]
    #[ignore = "requires real CSP running and an existing ArtKit CSP pairing session"]
    fn csp_stored_session_real_live() {
        let appdata = std::env::var("APPDATA").expect("APPDATA");
        let src = PathBuf::from(appdata)
            .join("com.artkit.desktop")
            .join("plugin-data")
            .join("com.artkit.color-picker")
            .join(SESSION_FILE);
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("artkit-csp-live-{}-{}", std::process::id(), stamp));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(&src, dir.join(SESSION_FILE)).expect("copy real CSP session");
        let mut link = CspLink::new(&dir);
        println!("csp state before: {}", link.state().as_str());
        match link.connect_stored() {
            Ok(v) => println!("csp connect_stored ok: {v}"),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                panic!("CSP 真实会话连接失败: {e}");
            }
        }
        let before = link.read().expect("CSP read before");
        println!("csp before fg={:?} bg={:?} active={}", before.fg, before.bg, before.active);
        let spec = WriteSpec { op: "fg".into(), rgb: Rgb { r: 51, g: 136, b: 204 }, bg: None, transparent: false };
        let t = Instant::now();
        let out = link.write(&spec).expect("CSP write fg");
        println!("csp write fg took {:?} verified={} fg={:?}", t.elapsed(), out.all_verified(), out.fg);
        let after = link.read().expect("CSP read after");
        println!("csp after fg={:?} bg={:?} active={}", after.fg, after.bg, after.active);
        assert_eq!((after.fg.r, after.fg.g, after.fg.b), (51, 136, 204));
        let restore = WriteSpec { op: "fg".into(), rgb: Rgb { r: before.fg.r, g: before.fg.g, b: before.fg.b }, bg: None, transparent: false };
        let back = link.write(&restore).expect("CSP restore fg");
        println!("csp restore ok={}", back.all_verified());
        let _ = std::fs::remove_dir_all(&dir);
    }
}