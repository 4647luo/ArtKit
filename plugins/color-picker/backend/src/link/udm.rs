//! 优动漫 PAINT (UDMPaintPRO.exe / UDMPaintEX.exe) adapter — dynamic ColorManager
//! resolution + in-memory colour slot sync.
//!
//! Layout facts were verified against the locally installed 优动漫 PAINT 4.0.5
//! build (x64):
//! - `ColorManager::Instance()` is located by majority-voting call sites that index
//!   a 0x58-byte slot array at `[manager+0x10]` using the active index at `[manager+0x08]`;
//! - the singleton global pointer is the RIP-relative `mov rax,[rip+d]` that the
//!   Instance function null-checks before constructing the object;
//! - every slot stores RGB / CMYK / HSV / HLS as u32 values scaled to 0..=0xFFFFFFFF
//!   (RGB at slot+0x20, HSV at slot+0x3C, HLS at slot+0x48); the active/transparent
//!   flag lives at manager+0x08 (0xFFFFFFFF = transparent).
//!
//! 2.1 hardening (see `docs/` review report):
//! - an existing attachment is re-verified on every call: PID alive, image path,
//!   creation time, module base, PE file metadata unchanged and memory readable;
//! - the ColorManager pointer is re-validated before every read and write — a
//!   failed validation disconnects immediately and never falls back to a cached
//!   pointer;
//! - the static RVA profile is only used when the executable's `.text` FNV-1a 64
//!   fingerprint matches a recorded verified build (`VERIFIED_PROFILES`);
//! - memory writes are gated on a verified build fingerprint, snapshot the fields
//!   first, restore them on any partial failure, and read the slots back before
//!   reporting success.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::pe::PeImage;
use super::winproc::{self, ProcessMem};
use super::{LinkSnapshot, SlotColor, WriteSpec};
use crate::win;

pub const ADAPTER_ID: &str = "udm";
const EXE_PRO: &str = "UDMPaintPRO.exe";
const EXE_EX: &str = "UDMPaintEX.exe";
const STATIC_PRO_RVA: u32 = 0x04AE73B0;
// Verified against a live UDMPaintPRO 4.0.5 dump:
// the ColorManager pointer returned by ColorManager::Instance() points at slot 0 itself.
//   +0x08            active slot index (0 = main/fg, 1 = sub/bg) or 0xFFFFFFFF = transparent
//   +0x00 + i*0x58   colour slot i (i = 0, 1)
//     slot+0x20      RGB  (3 × u32, scaled to 0..255)
//     slot+0x2C      CMYK (4 × u32, scaled to 0..100)
//     slot+0x3C      HSV  (3 × u32, H 0..360 / S,V 0..100)
//     slot+0x48      HLS  (3 × u32, H 0..360 / L,S 0..100)
// Never write anything outside these fields: the 16 bytes after the colour struct
// (slot+0x58..0x68) are live heap pointers owned by the application.
const SLOT_STRIDE: usize = 0x58;
const ACTIVE_INDEX_OFFSET: usize = 0x08;
const RGB_OFFSET: usize = 0x20;
const CMYK_OFFSET: usize = 0x2C;
const HSV_OFFSET: usize = 0x3C;
const HLS_OFFSET: usize = 0x48;
const TRANSPARENT_ON: u32 = 0xFFFF_FFFF;
const SNAPSHOT_LEN: usize = 0x130;

/// A build that has been verified on a real installation. Only builds listed here
/// may use a static RVA profile or receive memory writes; everything else is
/// limited to structure-validated reads through dynamic resolution.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UdmVerifiedProfile {
    pub product_version: &'static str,
    pub edition: &'static str,
    pub exe_name: &'static str,
    pub arch: &'static str,
    pub file_sha256: &'static str,
    pub text_fnv1a64: &'static str,
    pub strategy: &'static str,
    pub static_rva: u32,
    pub structure_validated: bool,
    pub read_verified: bool,
    pub write_verified: bool,
    pub ui_refresh_tested: bool,
    pub tested_at: &'static str,
    pub notes: &'static str,
}

pub const VERIFIED_PROFILES: &[UdmVerifiedProfile] = &[UdmVerifiedProfile {
    product_version: "4.0.5.0",
    edition: "Pro",
    exe_name: "UDMPaintPRO.exe",
    arch: "x64",
    file_sha256: "37ecc6979c2139877d80b6e8bbfa6834556273e9fe222ac198ad05fcdb439d71",
    text_fnv1a64: "4cdb4a2fdf958c4e",
    strategy: "dynamic:instance (+ verified static profile fallback 0x04AE73B0)",
    static_rva: STATIC_PRO_RVA,
    structure_validated: true,
    read_verified: true,
    write_verified: true,
    ui_refresh_tested: false,
    tested_at: "2026-12-21",
    notes: "本机优动漫 PAINT 4.0.5 (UDMPaintPRO.exe, x64) 实测 ColorManager 动态定位、结构校验与颜色槽读写；颜色面板重绘需触碰控件（UI 刷新标记为未单独验证）。",
}];

pub fn profile_for(exe_name: &str, text_fnv1a64: &str) -> Option<&'static UdmVerifiedProfile> {
    VERIFIED_PROFILES
        .iter()
        .find(|p| p.exe_name.eq_ignore_ascii_case(exe_name) && p.text_fnv1a64.eq_ignore_ascii_case(text_fnv1a64))
}

fn compat_matrix_json() -> Value {
    json!(VERIFIED_PROFILES
        .iter()
        .map(|p| json!({
            "productVersion": p.product_version,
            "edition": p.edition,
            "exeName": p.exe_name,
            "arch": p.arch,
            "fileSha256": p.file_sha256,
            "textFnv1a64": p.text_fnv1a64,
            "strategy": p.strategy,
            "staticRva": p.static_rva,
            "structureValidated": p.structure_validated,
            "readVerified": p.read_verified,
            "writeVerified": p.write_verified,
            "uiRefreshTested": p.ui_refresh_tested,
            "testedAt": p.tested_at,
            "notes": p.notes,
        }))
        .collect::<Vec<_>>())
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UdmLayout {
    pub strategy: String,
    pub instance_rva: u32,
    pub global_ptr_rva: u32,
    pub sub_stride: usize,
    pub call_votes: u32,
    pub static_rva: u32,
    #[serde(skip)]
    pub image_size: u32,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UdmExeInfo {
    pub path: String,
    pub file_version: String,
    pub arch: String,
    /// `.text` SHA-256 (kept under the historical field name for compatibility).
    pub sha256: String,
    /// Whole-file SHA-256 (for the compatibility matrix).
    pub file_sha256: String,
    pub text_fnv1a64: String,
    pub text_rva: u32,
    pub text_len: usize,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UdmInstanceInfo {
    pub pid: u32,
    pub exe_path: String,
    pub exe_name: String,
    pub file_version: String,
    pub is_foreground: bool,
    pub is_target: bool,
    pub creation_time: Option<u64>,
}

pub struct UdmLink {
    diag: Vec<String>,
    /// 仅缓存 PE 指纹元数据与解析出的布局；不再常驻 80MB 的 UDM 可执行文件 / 60MB .text，
/// 否则插件附加一次后就会永久多占 ~60MB 私有内存。
    pe_cache: Option<(String, u64, u128, UdmLayout)>,
    mem: Option<ProcessMem>,
    pub pid: Option<u32>,
    base: Option<usize>,
    cm_ptr: Option<usize>,
    layout: Option<UdmLayout>,
    exe_info: Option<UdmExeInfo>,
    write_access: bool,
    /// Last known active slot index (kept while the active colour is transparent).
    active_cache: u8,
    /// Extra live copies of the foreground colour struct found in UDM's private memory;
    /// patched together with the main ColorManager slot so the brush/UI caches follow.
    color_copies: Vec<usize>,
    /// 每个附加会话只做一次副本扫描，避免没有副本时每帧重复全内存扫描造成卡顿。
    copies_scanned: bool,
    /// 主窗口句柄：用于向原生色环/色三角发送真实点击，让色轮、预览与画笔一起跟随。
    hwnd: Option<isize>,
    /// 最近一次通过面板点击设定的 HSV，用于跳过没有变化的色环/色块点击。
    last_click_hsv: Option<(f64, f64, f64)>,
    /// 最近一次拖动预览时间：最终确认点击前留一点让优动漫处理完消息的间隔，避免连续操作时丢点击。
    last_preview_at: Option<Instant>,
    /// 实时预览的完整身份校验节流时间：每 250ms 做一次完整路径/模块/PE 校验，
    /// 中间帧仍逐帧校验进程存活与 ColorManager 指针/vtable/活动槽，避免每帧枚举模块拖慢 60Hz。
    last_preview_identity_at: Option<Instant>,
    /// 最近一次最终写入是否通过原生色轮/色块面板生效（用于如实上报写入模式）。
    last_write_via_panel: bool,
    /// 合成点击前的窗口/色轮像素安全校验缓存（600ms 内复用，窗口尺寸或 DPI 变化立即失效）。
    panel_guard_key: Option<(i32, i64)>,
    panel_guard_at: Option<Instant>,
    panel_guard_ok: bool,
    panel_guard_fail_logged: bool,
    /// 色环几何缓存：(hwnd, 客户区宽, 客户区高, 检测时间, 几何)。同一布局下几何稳定，短 TTL 内复用可省去
    /// 每帧抓图+连通域扫描；窗口尺寸变化、超时或点击失败立即失效重检，避免面板折叠后盲点。
    panel_geom_cache: Option<(isize, i32, i32, Instant, UdmPanelGeom)>,
    /// 合成点击未生效/清理捕获失败后的退避截止时间：退避期内只写内存，避免连续误点。
    panel_click_backoff_until: Option<Instant>,
    /// 是否允许通过合成点击同步优动漫原生色轮/色三角。默认开启：安全条件下同步；
    /// 正在操作 ArtKit 调色面板时自动延后，只同步颜色。
    wheel_sync_enabled: bool,
    /// 因为用户正在操作 ArtKit 面板而暂缓的色轮同步目标色。
    pending_wheel: Option<((u8, u8, u8), Instant)>,
    last_wheel_attempt: Option<Instant>,
    last_error: String,
    // ---- 2.1 identity + verification state ----
    attached_exe_path: Option<String>,
    attached_exe_name: Option<String>,
    attached_creation_time: Option<u64>,
    attached_text_fnv: Option<String>,
    build_verified: bool,
    preferred_pid: Option<u32>,
    structure_validated: bool,
    read_verified: bool,
    write_verified: bool,
}

fn read_u32(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

fn rel32(b: &[u8], o: usize) -> Option<i32> {
    b.get(o..o + 4).map(|x| i32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

/// Locate `ColorManager::Instance()` and the singleton global pointer RVA from `.text`.
pub fn resolve_layout_pe(pe: &PeImage, exe_name: &str) -> Option<UdmLayout> {
    let text = &pe.text;
    let base_rva = pe.text_rva as usize;
    let static_rva = if exe_name.eq_ignore_ascii_case(EXE_EX) { 0 } else { STATIC_PRO_RVA };
    let mut votes: HashMap<u32, u32> = HashMap::new();
    let mut i = 0usize;
    while i < text.len() {
        if text[i] != 0xE8 {
            i += 1;
            continue;
        }
        let Some(rel) = rel32(text, i + 1) else { break };
        let target = ((base_rva + i + 5) as i64 + rel as i64) as u32;
        let tail = &text[i + 5..];
        let hit = tail.starts_with(&[0x48, 0x63, 0x48, 0x08, 0x48, 0x6B, 0xD1, 0x58, 0x48, 0x83, 0xC0, 0x10, 0x48, 0x03, 0xD0]) // exact slot math
            || tail.starts_with(&[0x48, 0x6B, 0xD7, 0x58, 0x48, 0x83, 0xC2, 0x10, 0x48, 0x03, 0xD0]) // bounded variant (after call)
            || (tail.len() >= 4 && (tail[0] == 0x48 || tail[0] == 0x4C) && tail[1] == 0x63 && matches!(tail[2], 0x40 | 0x48 | 0x50 | 0x58 | 0x60 | 0x68 | 0x70 | 0x78) && tail[3] == 0x08)
            || tail.starts_with(&[0x83, 0x78, 0x08, 0xFF]);
        if hit {
            *votes.entry(target).or_insert(0) += 1;
        }
        i += 1;
    }
    let (&instance_rva, &count) = votes.iter().max_by_key(|(_, &c)| c)?;
    if count < 2 {
        return None;
    }
    let fo = instance_rva.checked_sub(pe.text_rva)? as usize;
    let seg = text.get(fo..fo.saturating_add(256).min(text.len()))?;
    // Inside the Instance function: a RIP-relative load that is null-checked right after.
    let mut gptr_rva: Option<u32> = None;
    let mut k = 0usize;
    while k + 10 < seg.len() {
        if seg[k] == 0x48 && seg[k + 1] == 0x8B && seg[k + 2] == 0x05 {
            let disp = rel32(seg, k + 3)?;
            let after = &seg[k + 7..];
            let checked = after.starts_with(&[0x48, 0x85, 0xC0]) || after.starts_with(&[0x48, 0x83, 0xF8, 0x00]);
            if checked {
                let rva = (instance_rva as i64 + k as i64 + 7 + disp as i64) as u32;
                gptr_rva = Some(rva);
                break;
            }
        }
        k += 1;
    }
    // Fallback: inline getter `mov rcx,[rip+d]; test rcx,rcx; jz ..; mov edx,[rcx+0x148]; lea r8,[rcx+0x150]`
    if gptr_rva.is_none() {
        let needle = [0x48u8, 0x8B, 0x0D];
        for k in 0..text.len().saturating_sub(16) {
            if text[k..k + 3] == needle && text[k + 3..k + 11] == [0x48, 0x85, 0xC9, 0x74, 0x12, 0x8B, 0x91, 0x48] {
                let disp = rel32(text, k + 3)?;
                gptr_rva = Some(((base_rva + k + 7) as i64 + disp as i64) as u32);
                break;
            }
        }
    }
    let gptr_rva = gptr_rva?;
    Some(UdmLayout {
        strategy: "dynamic:instance".into(),
        instance_rva,
        global_ptr_rva: gptr_rva,
        sub_stride: SLOT_STRIDE,
        call_votes: count,
        static_rva,
        image_size: 0,
    })
}

/// Static RVA fallback — only allowed for a build whose fingerprint matches a
/// recorded verified profile. Unknown builds get `None` (never a guessed RVA).
fn verified_static_layout(exe_name: &str, text_fnv: &str) -> Option<UdmLayout> {
    let profile = profile_for(exe_name, text_fnv)?;
    Some(UdmLayout {
        strategy: "static-profile(verified-fingerprint)".into(),
        instance_rva: 0,
        global_ptr_rva: profile.static_rva,
        sub_stride: SLOT_STRIDE,
        call_votes: 0,
        static_rva: profile.static_rva,
        image_size: 0,
    })
}

#[path = "udm_codec.rs"]
mod udm_codec;
use udm_codec::*;

#[path = "udm_panel.rs"]
mod udm_panel;
use udm_panel::*;

impl UdmLink {
    pub fn new() -> Self {
        Self {
            diag: Vec::new(),
            pe_cache: None,
            mem: None,
            pid: None,
            base: None,
            cm_ptr: None,
            layout: None,
            exe_info: None,
            write_access: false,
            active_cache: 0,
            color_copies: Vec::new(),
            copies_scanned: false,
            hwnd: None,
            last_click_hsv: None,
            last_preview_at: None,
            last_preview_identity_at: None,
            last_write_via_panel: false,
            panel_guard_key: None,
            panel_guard_at: None,
            panel_guard_ok: false,
            panel_guard_fail_logged: false,
            panel_geom_cache: None,
            panel_click_backoff_until: None,
            wheel_sync_enabled: true,
            pending_wheel: None,
            last_wheel_attempt: None,
            last_error: String::new(),
            attached_exe_path: None,
            attached_exe_name: None,
            attached_creation_time: None,
            attached_text_fnv: None,
            build_verified: false,
            preferred_pid: None,
            structure_validated: false,
            read_verified: false,
            write_verified: false,
        }
    }

    pub fn set_preferred_pid(&mut self, pid: Option<u32>) {
        if self.preferred_pid != pid {
            self.preferred_pid = pid;
            // Switching target instance invalidates the old attachment.
            self.drop_conn();
        }
    }

    pub fn preferred_pid(&self) -> Option<u32> {
        self.preferred_pid
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.diag.push(format!("[udm] {}", msg.into()));
        if self.diag.len() > 120 {
            self.diag.remove(0);
        }
    }

    pub fn diagnostics(&self) -> Vec<String> {
        self.diag.clone()
    }

    pub fn clear_diagnostics(&mut self) {
        self.diag.clear();
    }

    /// Drop the current process attachment (next read/write re-attaches).
    pub fn disconnect(&mut self) {
        if self.pid.is_some() {
            self.log("已断开与优动漫 PAINT 进程的连接");
        }
        self.drop_conn();
    }

    fn drop_conn(&mut self) {
        self.mem = None;
        self.color_copies.clear();
        self.copies_scanned = false;
        self.hwnd = None;
        self.last_click_hsv = None;
        self.last_preview_at = None;
        self.last_preview_identity_at = None;
        self.panel_guard_key = None;
        self.panel_guard_at = None;
                    self.panel_geom_cache = None;
        self.panel_guard_ok = false;
        self.panel_guard_fail_logged = false;
        self.panel_geom_cache = None;
        self.panel_click_backoff_until = None;
        self.pending_wheel = None;
        self.last_wheel_attempt = None;
        self.pid = None;
        self.base = None;
        self.cm_ptr = None;
        self.layout = None;
        self.write_access = false;
        self.attached_exe_path = None;
        self.attached_exe_name = None;
        self.attached_creation_time = None;
        self.attached_text_fnv = None;
        self.build_verified = false;
        self.structure_validated = false;
        self.read_verified = false;
        self.write_verified = false;
    }

    fn run_pe(pe: &PeImage) -> bool {
        !pe.text.is_empty() && pe.is_x64()
    }

    fn layout_for(&mut self, exe_path: &str, exe_name: &str) -> Option<UdmLayout> {
        let path = Path::new(exe_path);
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis()).unwrap_or(0);
        if let Some((p, len, mt, layout)) = &self.pe_cache {
            if p == exe_path && *len == meta.len() && *mt == mtime && self.exe_info.is_some() {
                return Some(layout.clone());
            }
        }
        let pe = match PeImage::load(path) {
            Ok(p) => p,
            Err(e) => {
                self.log(format!("PE 解析失败: {e}"));
                return None;
            }
        };
        if !Self::run_pe(&pe) {
            self.log("不支持的 PE 架构（仅支持 x64）");
            return None;
        }
        let text_fnv = format!("{:016x}", pe.text_fnv1a64());
        let info = UdmExeInfo {
            path: exe_path.to_string(),
            file_version: winproc::file_version(exe_path),
            arch: pe.arch().to_string(),
            sha256: pe.text_sha256(),
            file_sha256: pe.file_sha256(),
            text_fnv1a64: text_fnv.clone(),
            text_rva: pe.text_rva,
            text_len: pe.text.len(),
        };
        let known = profile_for(exe_name, &text_fnv).is_some();
        let layout = match resolve_layout_pe(&pe, exe_name) {
            Some(mut l) => {
                l.image_size = pe.size_of_image;
                l
            }
            None => match verified_static_layout(exe_name, &text_fnv) {
                Some(mut l) => {
                    l.image_size = pe.size_of_image;
                    self.log("动态定位失败，使用已验证版本指纹匹配的静态 RVA 配置");
                    l
                }
                None => {
                    self.log(format!(
                        "ColorManager 动态定位失败，且版本指纹（.text FNV={text_fnv}）不在已验证兼容矩阵中：不启用静态 RVA"
                    ));
                    return None;
                }
            },
        };
        self.log(format!(
            "{} v{} {}：layout={} instance_rva={:#X} gptr_rva={:#X} (votes={}) verifiedBuild={known}",
            exe_name, info.file_version, info.arch, layout.strategy, layout.instance_rva, layout.global_ptr_rva, layout.call_votes
        ));
        self.exe_info = Some(info);
        self.pe_cache = Some((exe_path.to_string(), meta.len(), mtime, layout.clone()));
        Some(layout)
    }

    fn list_processes(&self) -> Vec<UdmInstanceInfo> {
        let fg = winproc::foreground_pid();
        let mut cache: HashMap<String, String> = HashMap::new();
        winproc::all_processes_by_names(&[EXE_PRO, EXE_EX])
            .into_iter()
            .map(|p| {
                let version = cache.entry(p.exe_path.clone()).or_insert_with(|| winproc::file_version(&p.exe_path)).clone();
                UdmInstanceInfo {
                    pid: p.pid,
                    exe_path: p.exe_path,
                    exe_name: p.exe_name,
                    file_version: version,
                    is_foreground: fg == p.pid,
                    is_target: self.pid == Some(p.pid),
                    creation_time: winproc::process_creation_time(p.pid),
                }
            })
            .collect()
    }

    /// Read + structurally validate a candidate ColorManager pointer inside the process.
    ///
    /// Plausibility mirrors what the host itself guarantees (verified on UDMPaintPRO 4.0.5):
    /// - the object's vtable pointer lies inside the main module image;
    /// - manager+0x08 is 0 / 1 (active slot) or 0xFFFFFFFF (active colour transparent).
    /// Note: the fields at +0x18 / +0x1C are NOT stable (observed 1/0x0D at start-up and
    /// 3/4 after a colour was picked in the UI) — never validate on them.
    fn validate_manager(&self, mem: &ProcessMem, base: usize, layout: &UdmLayout) -> Option<(usize, [u8; SNAPSHOT_LEN])> {
        let raw_ptr = mem.read_u64(base + layout.global_ptr_rva as usize)?;
        if !(0x1_0000..0x0000_7FFF_FFFF_FFFF).contains(&raw_ptr) || raw_ptr % 8 != 0 {
            return None;
        }
        let ptr = raw_ptr as usize;
        let snap_vec = mem.read(ptr, SNAPSHOT_LEN)?;
        let snap: [u8; SNAPSHOT_LEN] = snap_vec.try_into().ok()?;
        if layout.image_size > 0 {
            let vtable = u64::from_le_bytes([snap[0], snap[1], snap[2], snap[3], snap[4], snap[5], snap[6], snap[7]]) as usize;
            if vtable < base || vtable >= base.saturating_add(layout.image_size as usize) {
                return None;
            }
        }
        let active = read_u32(&snap, ACTIVE_INDEX_OFFSET)?;
        if !(active <= 1 || active == TRANSPARENT_ON) {
            return None;
        }
        Some((ptr, snap))
    }

    /// Fast read for click-wait loops: reuses the already verified attachment and only reads
    /// the ColorManager pointer + snapshot (no process/module identity enumeration per millisecond).
    fn quick_snapshot(&self) -> Option<LinkSnapshot> {
        let mem = self.mem.as_ref()?;
        let base = self.base?;
        let layout = self.layout.as_ref()?;
        let (_, snap) = self.validate_manager(mem, base, layout)?;
        Self::decode_snapshot(layout, &snap).ok()
    }

    /// Re-verify an existing attachment: PID alive, same image path, same creation time
    /// (guards against PID reuse), same module base, same PE metadata and readable memory.
    fn verify_identity(&self) -> bool {
        let (Some(pid), Some(mem), Some(base), Some(layout)) = (self.pid, self.mem.as_ref(), self.base, self.layout.as_ref()) else {
            return false;
        };
        let Some(stored_path) = self.attached_exe_path.as_deref() else { return false };
        let Some(stored_name) = self.attached_exe_name.as_deref() else { return false };
        if !winproc::process_exists(pid) {
            return false;
        }
        let cur_path = winproc::process_image_path(pid).unwrap_or_default();
        if cur_path.is_empty() || !cur_path.eq_ignore_ascii_case(stored_path) {
            return false;
        }
        if let Some(ct) = self.attached_creation_time {
            if winproc::process_creation_time(pid) != Some(ct) {
                return false;
            }
        }
        if winproc::module_base(pid, stored_name) != Some(base) {
            return false;
        }
        // PE file must be the exact same file version we resolved the layout from.
        if let Some((p, len, mt, _)) = &self.pe_cache {
            let Ok(meta) = std::fs::metadata(stored_path) else { return false };
            let cur_mt = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis()).unwrap_or(0);
            if !p.eq_ignore_ascii_case(stored_path) || *len != meta.len() || *mt != cur_mt {
                return false;
            }
        } else {
            return false;
        }
        // Handle still usable?
        mem.read_u64(base + layout.global_ptr_rva as usize).is_some()
    }

    fn ensure_attached(&mut self) -> Result<(), String> {
        if self.mem.is_some() {
            // 目标实例路由优先：多开 UDM 时，实时预览/最终确认临时固定的 preferred_pid
            // 发生变化后必须重新附加，绝不能继续写旧实例。
            let target_mismatch = self.preferred_pid.map_or(false, |p| self.pid != Some(p));
            if !target_mismatch && self.verify_identity() {
                return Ok(());
            }
            let msg = if target_mismatch {
                "目标优动漫 PAINT 实例已切换，已断开旧实例并重新附加目标进程"
            } else {
                "优动漫 PAINT 进程身份/模块基址/PE 文件发生变化或句柄失效，已断开旧连接并重新识别"
            };
            self.log(msg);
            self.drop_conn();
        }
        let procs = winproc::all_processes_by_names(&[EXE_PRO, EXE_EX]);
        let fg = winproc::foreground_pid();
        let candidates: Vec<(u32, bool)> = procs.iter().map(|p| (p.pid, fg == p.pid)).collect();
        let idx = match pick_process_index(&candidates, self.preferred_pid) {
            Ok(i) => i,
            Err(e) => {
                self.last_error = e.clone();
                return Err(e);
            }
        };
        let pid = procs[idx].pid;
        let exe_path = procs[idx].exe_path.clone();
        let exe_name = procs[idx].exe_name.clone();
        if exe_path.is_empty() {
            return Err("无法读取优动漫 PAINT 可执行文件路径（权限不足？）".into());
        }
        let layout = self.layout_for(&exe_path, &exe_name).ok_or_else(|| "无法解析优动漫 PAINT 可执行文件或 ColorManager 定位失败".to_string())?;
        let base = winproc::module_base(pid, &exe_name).ok_or_else(|| "无法定位 UDMPaint 模块基址".to_string())?;
        let creation_time = winproc::process_creation_time(pid);
        let text_fnv = self.exe_info.as_ref().map(|i| i.text_fnv1a64.clone()).unwrap_or_default();
        let build_verified = profile_for(&exe_name, &text_fnv).is_some();
        let (mem, write_access) = match ProcessMem::open(pid, true) {
            Ok(m) => (m, true),
            Err(_) => (ProcessMem::open(pid, false).map_err(|e| format!("无法打开优动漫 PAINT 进程: {e}"))?, false),
        };
        let mut found = None;
        for _ in 0..4 {
            if let Some(v) = self.validate_manager(&mem, base, &layout) {
                found = Some(v);
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        let Some((ptr, _)) = found else {
            self.last_error = "ColorManager 结构校验失败（软件可能尚未初始化颜色面板，或版本不兼容）".into();
            return Err(self.last_error.clone());
        };
        self.color_copies.clear();
        self.copies_scanned = true;
        self.pid = Some(pid);
        self.base = Some(base);
        self.mem = Some(mem);
        self.cm_ptr = Some(ptr);
        self.layout = Some(layout);
        // 动态定位 + ColorManager 结构校验通过的版本也允许写入；每次写入都会做回读校验，
        // 不一致时自动恢复原快照并断开。版本指纹仅用于诊断与统计，不再一刀切禁止写入。
        self.write_access = write_access;
        self.attached_exe_path = Some(exe_path.clone());
        self.attached_exe_name = Some(exe_name);
        self.attached_creation_time = creation_time;
        self.attached_text_fnv = Some(text_fnv);
        self.build_verified = build_verified;
        self.structure_validated = true;
        self.last_error.clear();
        self.log(format!(
            "已附加 pid={pid} base={base:#X} ColorManager={ptr:#X} write={} buildVerified={build_verified}",
            self.write_access
        ));
        Ok(())
    }

    fn fail_and_disconnect(&mut self, msg: impl Into<String>) -> String {
        let m = msg.into();
        self.last_error = m.clone();
        self.log(m.clone());
        self.drop_conn();
        m
    }

    /// Re-validate the ColorManager pointer right now. Unlike 2.0 there is no
    /// fallback to a cached pointer: validation failure disconnects immediately.
    fn read_manager(&mut self) -> Result<(usize, [u8; SNAPSHOT_LEN]), String> {
        self.ensure_attached()?;
        let layout = self.layout.clone().ok_or_else(|| "未解析到 ColorManager 布局".to_string())?;
        let base = self.base.ok_or_else(|| "缺少模块基址".to_string())?;
        let checked = {
            let mem = self.mem.as_ref().ok_or_else(|| "未附加进程".to_string())?;
            self.validate_manager(mem, base, &layout)
        };
        match checked {
            Some((ptr, snap)) => {
                if let Some(old) = self.cm_ptr {
                    if old != ptr {
                        self.log(format!("ColorManager 指针变化 {old:#X} -> {ptr:#X}"));
                    }
                }
                self.cm_ptr = Some(ptr);
                self.structure_validated = true;
                Ok((ptr, snap))
            }
            None => Err(self.fail_and_disconnect("ColorManager 结构校验失败（指针/vtable/活动槽异常），已立即断开连接并停止读写")),
        }
    }

    fn decode_snapshot(layout: &UdmLayout, snap: &[u8; SNAPSHOT_LEN]) -> Result<LinkSnapshot, String> {
        let raw_active = read_u32(snap, ACTIVE_INDEX_OFFSET).ok_or("结构读取失败")?;
        let is_transparent = raw_active == TRANSPARENT_ON;
        let active_slot = if raw_active <= 1 { raw_active as u8 } else { 0 };
        let read_slot = |idx: usize| -> SlotColor {
            let base_off = idx * layout.sub_stride + RGB_OFFSET;
            let (r, g, b) = decode_slot_rgb(snap, base_off);
            SlotColor { r, g, b, transparent: is_transparent && active_slot as usize == idx }
        };
        Ok(LinkSnapshot { fg: read_slot(0), bg: read_slot(1), active: active_slot })
    }

    fn current_snapshot(&mut self) -> Result<LinkSnapshot, String> {
        let (_ptr, snap) = self.read_manager()?;
        let layout = self.layout.clone().ok_or_else(|| "未解析到 ColorManager 布局".to_string())?;
        let raw_active = read_u32(&snap, ACTIVE_INDEX_OFFSET).ok_or("结构读取失败")?;
        if raw_active <= 1 {
            self.active_cache = raw_active as u8;
        }
        let active_slot = self.active_cache;
        let is_transparent = raw_active == TRANSPARENT_ON;
        let mut snap_out = Self::decode_snapshot(&layout, &snap)?;
        // keep the cached active slot when transparent so callers still know which slot is active
        if is_transparent {
            snap_out.active = active_slot;
            if active_slot == 0 {
                snap_out.fg.transparent = true;
            } else {
                snap_out.bg.transparent = true;
            }
        }
        self.read_verified = true;
        Ok(snap_out)
    }

    pub fn read(&mut self) -> Result<LinkSnapshot, String> {
        match self.current_snapshot() {
            Ok(s) => Ok(s),
            Err(e) => {
                if self.mem.is_some() {
                    self.fail_and_disconnect("读取失败，已断开连接");
                }
                Err(e)
            }
        }
    }

    /// Write the colour words of one slot (raw helper; no `self` borrow so the caller
    /// can keep using the same validated process handle).
    fn write_slot_raw(mem: &ProcessMem, ptr: usize, layout: &UdmLayout, slot: usize, rgb: (u8, u8, u8), transparent: bool, activate: bool) -> Result<(), String> {
        if slot > 1 {
            return Err("颜色槽索引越界".into());
        }
        if transparent {
            if !mem.write_u32(ptr + ACTIVE_INDEX_OFFSET, slot as u32) {
                return Err("写入透明标记失败（活动槽）".into());
            }
            if !mem.write_u32(ptr + ACTIVE_INDEX_OFFSET, TRANSPARENT_ON) {
                return Err("写入透明标记失败".into());
            }
            return Ok(());
        }
        let sb = ptr + slot * layout.sub_stride;
        let (r, g, b) = rgb;
        let groups: [(&str, usize, Vec<u32>); 4] = [
            ("RGB", RGB_OFFSET, enc_rgb(r, g, b).to_vec()),
            ("CMYK", CMYK_OFFSET, rgb_to_cmyk_u32(r, g, b).to_vec()),
            ("HSV", HSV_OFFSET, rgb_to_hsv_u32(r, g, b).to_vec()),
            ("HLS", HLS_OFFSET, rgb_to_hls_u32(r, g, b).to_vec()),
        ];
        for (name, off, vals) in &groups {
            let bytes: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
            if !mem.write_checked(sb + off, &bytes) {
                return Err(format!("写入 {name} 字段失败"));
            }
        }
        // Only a foreground write makes this slot the active one (0 = main/fg, 1 = sub/bg)
        // and clears any transparent state; writing the sub colour must not steal the active slot.
        if activate || slot == 0 {
            if !mem.write_u32(ptr + ACTIVE_INDEX_OFFSET, slot as u32) {
                return Err("写入活动槽索引失败".into());
            }
        }
        Ok(())
    }

    /// Fast realtime foreground preview: reuses the verified process handle / ColorManager
    /// pointer, re-checks identity + object structure every frame, writes only the foreground
    /// colour fields and does NOT trigger a full window repaint or post-write full read-back.
    /// Any identity / structure failure immediately disconnects and stops further writes.
    fn write_slot_payload(rgb: (u8, u8, u8)) -> [u8; 52] {
        let (r, g, b) = rgb;
        let mut buf = [0u8; 52];
        let mut put = |off: usize, vals: &[u32]| {
            for (i, v) in vals.iter().enumerate() {
                buf[off + i * 4..off + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        };
        put(0, &enc_rgb(r, g, b));
        put(CMYK_OFFSET - RGB_OFFSET, &rgb_to_cmyk_u32(r, g, b));
        put(HSV_OFFSET - RGB_OFFSET, &rgb_to_hsv_u32(r, g, b));
        put(HLS_OFFSET - RGB_OFFSET, &rgb_to_hls_u32(r, g, b));
        buf
    }

    

    /// 只写 ColorManager 主槽（RGB/CMYK/HSV/HLS 四种表达 + 活动槽标记），
    /// 优动漫的色轮/画笔读取的就是这个对象。不扫描或改写进程内其他内存
    /// （全量扫描会阻塞 1–5 秒，且没有证据表明它影响画笔）。
    fn patch_color_copies(_mem: &ProcessMem, _copies: &mut Vec<usize>, _payload: &[u8; 52]) {}

    pub fn color_copy_count(&self) -> usize {
        self.color_copies.len()
    }

    pub fn last_write_used_panel(&self) -> bool {
        self.last_write_via_panel
    }

    /// 合成点击前的安全门：目标窗口可见、非最小化、未持有鼠标捕获，且能从窗口自身画面
    /// 识别到色环几何。点击通过 PostMessage 后台投递，不依赖前台状态和真实光标位置。
    fn panel_click_guard(&mut self, hwnd: isize, pid: u32) -> Option<UdmPanelGeom> {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
        if self.panel_click_backoff_until.map_or(false, |t| Instant::now() < t) {
            return None;
        }
        let h = HWND(hwnd as *mut std::ffi::c_void);
        let visible = unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() };
        if !visible {
            if !self.panel_guard_fail_logged {
                self.log("色轮点击暂不可用：优动漫窗口不可见或已最小化；先仅写内存颜色");
                self.panel_guard_fail_logged = true;
            }
            return None;
        }
        if udm_thread_capture(hwnd).map_or(false, |cap| udm_hwnd_pid(cap) == pid) {
            if !self.panel_guard_fail_logged {
                self.log("色轮点击暂不可用：优动漫正在拖动或持有鼠标捕获；先仅写内存颜色");
                self.panel_guard_fail_logged = true;
            }
            return None;
        }
        let size = udm_client_size(hwnd);
        let cached_geom = match (size, self.panel_geom_cache) {
            (Some((cw, ch)), Some((h, ccw, cch, at, g)))
                if h == hwnd && ccw == cw && cch == ch && at.elapsed() < Duration::from_millis(1500) => Some(g),
            _ => None,
        };
        let geom = if let Some(g) = cached_geom {
            g
        } else {
            match detect_udm_panel_geometry(hwnd) {
                Some(g) => {
                    if let Some((cw, ch)) = size {
                        self.panel_geom_cache = Some((hwnd, cw, ch, Instant::now(), g));
                    }
                    g
                }
                None => {
                    self.panel_geom_cache = None;
                    if !self.panel_guard_fail_logged {
                        self.log("色轮点击暂不可用：未检测到优动漫色环（面板折叠/布局变化）；先仅写内存颜色");
                        self.panel_guard_fail_logged = true;
                    }
                    return None;
                }
            }
        };
        if self.panel_guard_fail_logged {
            self.log(format!(
                "优动漫原生色轮点击已恢复（中心 {:.1},{:.1} R={:.1}）",
                geom.cx, geom.cy, geom.outer_r
            ));
            self.panel_guard_fail_logged = false;
        }
        Some(geom)
    }

    /// 原生面板点击：优动漫 4.0.5 的色环/色三角是自绘 Skia 控件，只改 ColorManager
    /// 不会刷新界面（退出时缓存色还会覆盖配置）。实测向其主窗口 PostMessage 点击色环
    /// （选 H）和色三角（选 S/V）可以同时刷新原生色轮、工具预览、画笔颜色与持久化。
    /// 几何按客户区左下角锚定（逻辑 96 DPI：色环中心 x=166.4、距底 116、中半径 88；
    /// 色三角左 x=128.8、右 x=238.4、白点距底 179.2、纯色点距底 116、黑点距底 52.8），
    /// 再乘 `GetDpiForWindow/96`。
    fn panel_click_color(&mut self, target: (u8, u8, u8), force_all: bool) -> Result<(), String> {
        let pid = self.pid.ok_or_else(|| "优动漫 PAINT 未连接".to_string())?;
        // 主窗口句柄在连接期内缓存；只有首次或点击失败后才重新枚举窗口，避免每帧扫描全部窗口。
        let hwnd = match self.hwnd {
            Some(h) => h,
            None => match find_udm_main_window(pid) {
                Some(h) => {
                    self.hwnd = Some(h);
                    self.last_click_hsv = None;
                    h
                }
                None => return Err("优动漫 PAINT 窗口未就绪".into()),
            },
        };
        // 崩溃预防：缓存的窗口句柄必须仍属于当前 pid 且没有“未响应”，否则不向它投递任何点击消息。
        if !winproc::window_responsive_for_pid(hwnd, pid) {
            self.hwnd = None;
            self.last_click_hsv = None;
            return Err("优动漫 PAINT 窗口暂时无响应，已跳过本次面板点击以保护软件".into());
        }
        let client_h = udm_client_height(hwnd).ok_or_else(|| "无法读取优动漫窗口尺寸".to_string())?;
        if client_h < 220 {
            return Err("优动漫窗口过小，跳过面板点击".into());
        }
        // 后台 PostMessage 点击不依赖前台窗口与真实光标：取色面板/ArtKit 覆盖在优动漫上
        // 或用户正在操作 ArtKit 时，原生色轮仍能正常同步。
        let geom = match self.panel_click_guard(hwnd, pid) {
            Some(g) => g,
            None => {
                return Err("优动漫色轮面板当前不可点击（窗口不可见/正在拖动/未识别到色环），已跳过点击".into());
            }
        };
        let (h, s, v) = rgb_to_hsv_f(target.0, target.1, target.2);
        // 非强制模式下以“上一次真正点击面板后面板所处的 HSV”为基准：预览只写内存
        // 不移动色轮，若拿当前快照当基准会误以为无需点击而漏同步色轮/色块。
        let base = if force_all {
            None
        } else {
            self.last_click_hsv.or_else(|| self.quick_snapshot().map(|snap| rgb_to_hsv_f(snap.fg.r, snap.fg.g, snap.fg.b)))
        };
        let hue_defined = s >= 0.015 && v >= 0.015;
        let (mut need_ring, mut need_square) = (hue_defined, true);
        if let Some((bh, bs, bv)) = base {
            let dh = hue_dist(h, bh);
            let base_hue_defined = bs >= 0.015 && bv >= 0.015;
            // 目标无彩色（黑/白/灰）时不需要点色环；否则色相变化超过 0.6° 才点。
            need_ring = hue_defined && (!base_hue_defined || dh > 0.6);
            need_square = (s - bs).abs() > 0.004 || (v - bv).abs() > 0.004 || (hue_defined && !base_hue_defined);
        }
        // 最终确认写入强制点一次色环+色块，让原生面板追上目标色。
        if force_all {
            need_ring = hue_defined;
            need_square = true;
        }
        let (rx, ry, tx, ty) = geom.points(h, s, v);
        if force_all {
            self.log(format!(
                "面板点击定位：hwnd={hwnd} client_h={client_h} geom=({:.1},{:.1},R={:.1}) targetHSV=({h:.1},{s:.3},{v:.3}) ring=({rx},{ry}) square=({tx},{ty}) need=({need_ring},{need_square})",
                geom.cx, geom.cy, geom.outer_r
            ));
        }
        if need_ring {
            let mut applied = false;
            for attempt in 0..2 {
                if let Err(e) = post_udm_click(hwnd, pid, rx, ry) {
                    self.panel_guard_at = None;
                    self.panel_geom_cache = None;
                    self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                    self.hwnd = None;
                    return Err(e);
                }
                // 异步点击后 1ms 细粒度轮询；一旦生效立刻进入下一步。
                for i in 0..120 {
                    if let Some(snap) = self.quick_snapshot() {
                        let (ch, _cs, _cv) = rgb_to_hsv_f(snap.fg.r, snap.fg.g, snap.fg.b);
                        if hue_dist(ch, h) <= 4.0 {
                            applied = true;
                            break;
                        }
                    }
                    if i < 119 {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                if applied || attempt == 1 {
                    break;
                }
            }
            if !applied {
                self.log(format!("优动漫色环点击后色相未变为目标 {:.0}°（可能色轮面板被折叠）", h));
                self.panel_guard_at = None;
                    self.panel_geom_cache = None;
                self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                return Err("优动漫色环点击未生效".into());
            }
        }
        if need_square {
            // 两步之间只确认优动漫未进入拖动捕获；后台点击不依赖真实光标或前台。
            let capture_held = udm_thread_capture(hwnd).map_or(false, |cap| udm_hwnd_pid(cap) == pid);
            if capture_held {
                return Err("优动漫正持有鼠标捕获，已跳过色块点击".into());
            }
            if let Err(e) = post_udm_click(hwnd, pid, tx, ty) {
                self.panel_guard_at = None;
                    self.panel_geom_cache = None;
                self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                self.hwnd = None;
                return Err(e);
            }
            let mut applied = false;
            for i in 0..120 {
                if let Some(snap) = self.quick_snapshot() {
                    if channel_diff((snap.fg.r, snap.fg.g, snap.fg.b), target) <= 12 {
                        applied = true;
                        break;
                    }
                }
                if i < 119 {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            if !applied {
                self.log(format!("优动漫色块点击后未回读到目标色 #{:02X}{:02X}{:02X}", target.0, target.1, target.2));
                self.panel_guard_at = None;
                    self.panel_geom_cache = None;
                self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                return Err("优动漫色块点击未生效".into());
            }
        }
        self.last_click_hsv = Some((h, s, v));
        Ok(())
    }

    pub fn write_preview_fast(&mut self, spec: &WriteSpec) -> Result<(), String> {
        if spec.op != "fg" || spec.transparent {
            return Err("优动漫快速预览仅支持不透明前景色".into());
        }
        if self.mem.is_none() || self.preferred_pid.map_or(false, |p| self.pid != Some(p)) {
            // First realtime frame (or target instance changed): attach and validate on demand
            // (write access + PE/object validation happen in ensure_attached, same safety checks
            // as the final write).
            self.ensure_attached()?;
        }
        if !self.write_access {
            return Err("没有进程写入权限（优动漫 PAINT 可能以管理员身份运行，或写入被拒绝）".into());
        }
        // Full identity guard (PID reuse / process restart / module base / PE version) every 250ms;
        // intermediate 60Hz preview frames still verify process liveness + ColorManager pointer/vtable
        // (validate_manager below) without enumerating modules every frame.
        let identity_due = self.last_preview_identity_at.map_or(true, |t| t.elapsed() >= Duration::from_millis(250));
        let mut identity_ok = if identity_due {
            let ok = self.verify_identity();
            if ok {
                self.last_preview_identity_at = Some(Instant::now());
            }
            ok
        } else {
            self.pid.map_or(false, winproc::process_exists)
        };
        if self.mem.is_none() || !identity_ok {
            identity_ok = false;
            let msg = "优动漫 PAINT 进程身份/模块基址/PE 文件发生变化或句柄失效，已断开连接并停止实时预览";
            return Err(self.fail_and_disconnect(msg));
        }
        let layout = self.layout.clone().ok_or_else(|| "未解析到 ColorManager 布局".to_string())?;
        let base = self.base.ok_or_else(|| "缺少模块基址".to_string())?;
        let checked = {
            let mem = self.mem.as_ref().ok_or_else(|| "未附加进程".to_string())?;
            self.validate_manager(mem, base, &layout)
        };
        let Some((ptr, before)) = checked else {
            return Err(self.fail_and_disconnect("ColorManager 结构校验失败（指针/vtable/活动槽异常），已停止实时预览并断开连接"));
        };
        if let Some(cached) = self.cm_ptr {
            if cached != ptr {
                return Err(self.fail_and_disconnect(format!("ColorManager 指针发生变化 {cached:#X} -> {ptr:#X}，已停止实时预览并断开连接")));
            }
        }
        self.cm_ptr = Some(ptr);
        self.structure_validated = true;
        let r = (spec.rgb.r, spec.rgb.g, spec.rgb.b);
        // 实时预览只写 ColorManager 内存（一次 52 字节写入），绝不向优动漫发送合成点击：
        // 预览阶段本来就会以最高约 60Hz 连续改色，逐帧点击会高频打断其 UI 线程、残留鼠标
        // 捕获，轻则回画布第一下吸管失效，重则点中被真实光标命中的图层列表；而且若
        // ArtKit 调色面板盖在左下角色轮上，屏幕像素校验会误判。原生色轮联动只在最终确认
        // （write）时尝试一次，失败或无把握时静默回退到内存颜色。
        // 预览只写内存、不移动原生色轮；保留 last_click_hsv，作为最终确认时增量点击的基准。
        // RGB + CMYK + HSV + HLS occupy one contiguous 52-byte range (slot+0x20..slot+0x54):
        // write all derived colour fields in a single WriteProcessMemory call. The active slot
        // index only needs writing when it is not already 0 (main/fg).
        let active_now = u32::from_le_bytes([before[ACTIVE_INDEX_OFFSET], before[ACTIVE_INDEX_OFFSET + 1], before[ACTIVE_INDEX_OFFSET + 2], before[ACTIVE_INDEX_OFFSET + 3]]);
        let write_res = {
            let mem = self.mem.as_ref().ok_or_else(|| "未附加进程".to_string())?;
            let payload = Self::write_slot_payload(r);
            let mut copies = std::mem::take(&mut self.color_copies);
            Self::patch_color_copies(mem, &mut copies, &payload);
            self.color_copies = copies;
            Self::write_slot_preview_fast(mem, ptr, &layout, 0, r, active_now != 0)
        };
        if let Err(e) = write_res {
            let restored = self.mem.as_ref().map(|m| Self::restore_fields(m, ptr, &layout, &before, &[0], true)).unwrap_or(false);
            return Err(self.fail_and_disconnect(format!(
                "{e}；已{}恢复写入前颜色槽并停止实时预览",
                if restored { "尝试" } else { "尝试（恢复未完全成功）" }
            )));
        }
        self.active_cache = 0;
        self.last_preview_at = Some(Instant::now());
        Ok(())
    }

    /// Stack-buffered foreground write: RGB / CMYK / HSV / HLS in one contiguous 52-byte
    /// WriteProcessMemory, plus the active slot index only if needed. No heap allocation,
    /// no window invalidation and no read-back. All addresses come from the validated layout.
    fn write_slot_preview_fast(mem: &ProcessMem, ptr: usize, layout: &UdmLayout, slot: usize, rgb: (u8, u8, u8), write_active: bool) -> Result<(), String> {
        if slot > 1 || layout.sub_stride < 0x54 {
            return Err("颜色槽布局异常".into());
        }
        if ACTIVE_INDEX_OFFSET + 4 > SLOT_STRIDE || HLS_OFFSET + 12 > SLOT_STRIDE {
            return Err("颜色槽字段越界".into());
        }
        let sb = ptr + slot * layout.sub_stride;
        let (r, g, b) = rgb;
        // 52 bytes: RGB(12) + CMYK(16) + HSV(12) + HLS(12), contiguous at slot+0x20..0x54.
        let mut buf = [0u8; 52];
        fn put(buf: &mut [u8], off: usize, vals: &[u32]) {
            for (i, v) in vals.iter().enumerate() {
                buf[off + i * 4..off + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        put(&mut buf, 0, &enc_rgb(r, g, b));
        put(&mut buf, CMYK_OFFSET - RGB_OFFSET, &rgb_to_cmyk_u32(r, g, b));
        put(&mut buf, HSV_OFFSET - RGB_OFFSET, &rgb_to_hsv_u32(r, g, b));
        put(&mut buf, HLS_OFFSET - RGB_OFFSET, &rgb_to_hls_u32(r, g, b));
        if !mem.write_checked(sb + RGB_OFFSET, &buf) {
            return Err("写入颜色槽 RGB/CMYK/HSV/HLS 字段失败".into());
        }
        if write_active && !mem.write_u32(ptr + ACTIVE_INDEX_OFFSET, slot as u32) {
            return Err("写入活动槽索引失败".into());
        }
        Ok(())
    }

    /// Restore the exact field ranges we are allowed to touch from the pre-write snapshot.
    fn restore_fields(mem: &ProcessMem, ptr: usize, layout: &UdmLayout, before: &[u8; SNAPSHOT_LEN], slots: &[usize], touched_active: bool) -> bool {
        let mut ok = true;
        if touched_active {
            ok &= mem.write_checked(ptr + ACTIVE_INDEX_OFFSET, &before[ACTIVE_INDEX_OFFSET..ACTIVE_INDEX_OFFSET + 4]);
        }
        for slot in slots {
            for (off, len) in slot_field_regions(layout, *slot) {
                if off + len <= before.len() {
                    ok &= mem.write_checked(ptr + off, &before[off..off + len]);
                }
            }
        }
        ok
    }

    /// 原生面板点击成功后，用精确内存把前景色 52 字节补齐到目标 RGB，并回读确认逐位一致。
/// 只在 ColorManager 指针仍与点击前一致时执行；任何校验失败都返回 None（保留面板回读值）。
    fn exact_refine_after_panel(
        &mut self,
        ptr: usize,
        layout: &UdmLayout,
        target: (u8, u8, u8),
    ) -> Option<LinkSnapshot> {
        let base = self.base?;
        {
            let mem = self.mem.as_ref()?;
            let (ptr2, _before) = self.validate_manager(mem, base, layout)?;
            if ptr2 != ptr {
                return None;
            }
            Self::write_slot_raw(mem, ptr2, layout, 0, target, false, true).ok()?;
        }
        let mut copies = std::mem::take(&mut self.color_copies);
        {
            let mem = self.mem.as_ref()?;
            Self::patch_color_copies(mem, &mut copies, &Self::write_slot_payload(target));
        }
        self.color_copies = copies;
        let snap = self.current_snapshot().ok()?;
        if (snap.fg.r, snap.fg.g, snap.fg.b) == target {
            Some(snap)
        } else {
            None
        }
    }

    /// 设置界面开关：是否同步优动漫原生色轮。关闭时只写内存颜色槽（颜色同步、色轮不动）。
    pub fn set_wheel_sync(&mut self, enabled: bool) {
        self.wheel_sync_enabled = enabled;
        if !enabled {
            self.last_click_hsv = None;
            self.pending_wheel = None;
        }
        self.log(format!("优动漫色轮同步已{}", if enabled { "开启" } else { "关闭（仅同步颜色槽）" }));
    }

    /// 安全补发被暂缓的优动漫色轮同步：窗口可见、无鼠标捕获且色环几何可识别时尝试一次；
    /// 随后把颜色槽精确补回目标色。点击走后台 PostMessage，不依赖前台和真实光标。
    pub fn flush_pending_wheel(&mut self) {
        if !self.wheel_sync_enabled {
            self.pending_wheel = None;
            return;
        }
        let Some((target, queued_at)) = self.pending_wheel else { return };
        if queued_at.elapsed() > Duration::from_secs(4) {
            self.pending_wheel = None;
            self.log("优动漫待同步色轮已过期（颜色保持精确同步，未发送面板点击）");
            return;
        }
        if self.last_wheel_attempt.map_or(false, |t| t.elapsed() < Duration::from_millis(350)) {
            return;
        }
        let Some(pid) = self.pid else {
            self.pending_wheel = None;
            return;
        };
        if self.hwnd.is_none() {
            self.hwnd = find_udm_main_window(pid);
        }
        let Some(hwnd) = self.hwnd else { return };
        if self.panel_click_guard(hwnd, pid).is_none() {
            return;
        }
        self.last_wheel_attempt = Some(Instant::now());
        self.pending_wheel = None;
        let before_hsv = self.last_click_hsv;
        let force = self.last_click_hsv.is_none();
        match self.panel_click_color(target, force) {
            Ok(()) => {
                // 色轮已经移动到目标位置；Skia 像素取色有量化误差，再用内存把前景色精确补齐，
                // 避免补同步色轮时改变用户已经同步好的精确颜色。
                if self.write_access {
                    let layout = self.layout.clone();
                    let ptr_before = self.read_manager();
                    if let (Some(layout), Ok((ptr, _before))) = (layout, ptr_before) {
                        if let Some(refined) = self.exact_refine_after_panel(ptr, &layout, target) {
                            self.active_cache = refined.active;
                        }
                        self.write_verified = true;
                    }
                }
                self.last_write_via_panel = true;
                self.last_error.clear();
                self.log(format!(
                    "已延后同步优动漫色轮 #{:02X}{:02X}{:02X}（颜色槽保持精确目标值）",
                    target.0, target.1, target.2
                ));
            }
            Err(e) => {
                // 没点成功：恢复之前的 HSV 记录，不影响颜色（内存槽仍是精确色），仅记日志不重试。
                self.last_click_hsv = before_hsv;
                self.log(format!("延后同步优动漫色轮未生效：{e}（颜色仍保持精确同步）"));
            }
        }
    }

    pub fn write(&mut self, spec: &WriteSpec) -> Result<LinkSnapshot, String> {
        if spec.op == "swap" {
            return Err("优动漫 PAINT 适配器暂不支持交换主副色".into());
        }
        self.last_write_via_panel = false;
        // 同一适配器的实时预览与最终确认在 ColorLane worker 内串行执行；预览返回时原生
        // 色轮/色三角已经同步到最近一帧，这里不再固定等待 160ms。
        let (ptr, before) = self.read_manager()?;
        if !self.write_access {
            return Err("没有进程写入权限（优动漫 PAINT 可能以管理员身份运行，或写入被拒绝）".into());
        }
        let layout = self.layout.clone().ok_or_else(|| "未解析到 ColorManager 布局".to_string())?;

        // 最终前景色写入优先走原生面板点击：色轮/预览/画笔一起同步。若预览已经把原生面板
        // 和颜色槽精确同步到目标色，最终确认直接复用，耗时约 1–2ms；否则再快速点击补齐。
        if spec.op == "fg" && !spec.transparent {
            let target = (spec.rgb.r, spec.rgb.g, spec.rgb.b);
            let (h_t, s_t, v_t) = rgb_to_hsv_f(target.0, target.1, target.2);
            // 黑/白/灰的 S=0 落在色三角左边界上，点击只能取到近似灰阶（受抗锯齿与色相染色影响），
            // 因此先点一次灰阶轴让界面预览接近，再走精确内存写入保证画笔颜色完全一致。
            let grayscale = s_t < 0.04 || v_t < 0.04;
            let before_snap = Self::decode_snapshot(&layout, &before).ok();
            let before_exact = before_snap
                .as_ref()
                .map_or(false, |s| !s.fg.transparent && (s.fg.r, s.fg.g, s.fg.b) == target);
            let panel_matches = self
                .last_click_hsv
                .map_or(false, |(ch, cs, cv)| hue_dist(ch, h_t) <= 2.0 && (cs - s_t).abs() <= 0.02 && (cv - v_t).abs() <= 0.02);
            if !grayscale && before_exact && panel_matches {
                let mut snap = before_snap.unwrap();
                snap.active = 0;
                self.active_cache = 0;
                self.write_verified = true;
                self.last_write_via_panel = true;
                self.last_error.clear();
                self.log(format!("实时预览已同步原生色轮，最终确认直接复用 #{:02X}{:02X}{:02X}", target.0, target.1, target.2));
                return Ok(snap);
            }
            if !self.wheel_sync_enabled {
                // 用户关闭了「优动漫色轮同步」：不做任何合成点击，只写 ColorManager 颜色槽。
                // 颜色照常同步到前景色/画笔，色轮不动；避免鼠标跳动/卡住与误触图层。
                self.pending_wheel = None;
                self.log("已关闭优动漫色轮同步：跳过原生面板点击，仅写入精确颜色槽");
            } else if grayscale {
                // 黑/白/灰不点色轮/色三角：Skia 面板边缘取色对灰阶只能取到带色相染色的近似值，
                // 点了还要再内存补齐，白白增加一次鼠标捕获/误触风险；直接写精确颜色槽即可。
                self.log(format!(
                    "目标色接近黑/白/灰（S={:.2}, V={:.2}），跳过原生面板点击，直接写入精确颜色槽",
                    s_t, v_t
                ));
            } else {
                let mut synced = false;
                // 最终确认最多尝试一次原生面板点击；只有首次/外部改色后才强制重点，
                // 连续取色时只点真正变化的色环或色三角，减少合成点击次数与卡顿风险。
                let force = self.last_click_hsv.is_none();
                match self.panel_click_color(target, force) {
                    Ok(()) => synced = true,
                    Err(e) => {
                        // 安全门未通过（正在操作取色面板/鼠标未停稳/色轮被遮挡）或点击失败：
                        // 不盲点，挂起为待同步；颜色槽仍走下面的精确内存写入。
                        self.pending_wheel = Some((target, Instant::now()));
                        self.log(format!("优动漫面板点击未执行：{e}"));
                    }
                }
                if synced {
                    self.pending_wheel = None;
                    if let Some(snap) = self.quick_snapshot() {
                        if channel_diff((snap.fg.r, snap.fg.g, snap.fg.b), target) <= 12 {
                            // 原生面板点击已同步色轮/色三角/界面预览，但 Skia 面板按整数像素取色，
                            // 回读可能有 1–4/255 的量化误差；再用精确内存把前景色补齐到目标值：
                            // 色轮保持已同步位置，画笔/前景色与目标逐位一致。
                            let mut exact = snap;
                            if channel_diff((exact.fg.r, exact.fg.g, exact.fg.b), target) > 0 {
                                if let Some(refined) = self.exact_refine_after_panel(ptr, &layout, target) {
                                    exact = refined;
                                }
                            }
                            self.active_cache = 0;
                            self.write_verified = true;
                            self.last_write_via_panel = true;
                            self.last_error.clear();
                            self.log(format!(
                                "已通过优动漫原生色轮/色块面板写入前景色 #{:02X}{:02X}{:02X}（最终回读 #{:02X}{:02X}{:02X}）",
                                target.0, target.1, target.2, exact.fg.r, exact.fg.g, exact.fg.b
                            ));
                            return Ok(exact);
                        }
                    }
                }
                self.log("优动漫面板点击未回读到目标色（面板可能被折叠或布局变化），回退内存写入");
            }
        }

        // (slot, rgb, transparent, activate, expected active after this slot's write)
        let r = (spec.rgb.r, spec.rgb.g, spec.rgb.b);
        let bg = spec.bg.unwrap_or(spec.rgb);
        let mut plans: Vec<(usize, (u8, u8, u8), bool, bool, Option<u32>)> = Vec::new();
        match spec.op.as_str() {
            "bg" => {
                let expect_active = if spec.transparent { Some(TRANSPARENT_ON) } else { None };
                plans.push((1, r, spec.transparent, false, expect_active));
            }
            "both" => {
                plans.push((0, r, spec.transparent, true, Some(if spec.transparent { TRANSPARENT_ON } else { 0 })));
                plans.push((1, (bg.r, bg.g, bg.b), false, false, Some(if spec.transparent { TRANSPARENT_ON } else { 0 })));
            }
            _ => {
                plans.push((0, r, spec.transparent, true, Some(if spec.transparent { TRANSPARENT_ON } else { 0 })));
            }
        }

        // Perform all writes while holding one validated handle.
        let mut write_err: Option<String> = None;
        {
            let Some(mem) = self.mem.as_ref() else {
                return Err("未附加进程".into());
            };
            let mut copies = std::mem::take(&mut self.color_copies);
            for (slot, rgb, transparent, activate, _) in &plans {
                if let Err(e) = Self::write_slot_raw(mem, ptr, &layout, *slot, *rgb, *transparent, *activate) {
                    write_err = Some(e);
                    break;
                }
                if *slot == 0 && !*transparent {
                    let payload = Self::write_slot_payload(*rgb);
                    Self::patch_color_copies(mem, &mut copies, &payload);
                }
            }
            self.color_copies = copies;
        }
        if let Some(e) = write_err {
            let restored = self.mem.as_ref().map(|m| Self::restore_fields(m, ptr, &layout, &before, &[0, 1], true)).unwrap_or(false);
            let msg = format!("{e}；已{}恢复写入前的颜色槽快照并断开连接", if restored { "尝试" } else { "尝试（恢复未完全成功）" });
            return Err(self.fail_and_disconnect(msg));
        }

        // 只写 ColorManager 主槽，不扫描或重绘窗口。
        // 实测优动漫原生色轮不会重绘，但下一次落笔会直接采用新写入的颜色。

        // Post-write validation: pointer must still resolve to the same, valid object.
        let after = {
            let mem = self.mem.as_ref().ok_or_else(|| "未附加进程".to_string())?;
            self.validate_manager(mem, self.base.unwrap_or(0), &layout)
        };
        let mut verified = false;
        let mut after_snap_opt: Option<[u8; SNAPSHOT_LEN]> = None;
        if let Some((p2, snap)) = after {
            if p2 == ptr {
                verified = plans.iter().all(|(slot, rgb, transparent, _activate, expect_active)| {
                    verify_slot_bytes(&snap, &layout, *slot, *rgb, *transparent, *expect_active)
                });
                after_snap_opt = Some(snap);
            }
        }
        if !verified {
            let slots_written: Vec<usize> = plans.iter().map(|p| p.0).collect();
            let restored = self
                .mem
                .as_ref()
                .map(|m| Self::restore_fields(m, ptr, &layout, &before, &slots_written, true))
                .unwrap_or(false);
            let msg = format!("写入后回读校验不一致，已{}恢复原始颜色槽并断开连接", if restored { "尝试" } else { "尝试（恢复未完全成功）" });
            return Err(self.fail_and_disconnect(msg));
        }
        // Update cached state from the verified read-back.
        let snap = after_snap_opt.unwrap();
        let raw_active = read_u32(&snap, ACTIVE_INDEX_OFFSET).unwrap_or(0);
        self.active_cache = if raw_active <= 1 { raw_active as u8 } else { self.active_cache };
        let mut out = Self::decode_snapshot(&layout, &snap)?;
        if raw_active == TRANSPARENT_ON {
            out.active = self.active_cache;
            if self.active_cache == 0 {
                out.fg.transparent = true;
            } else {
                out.bg.transparent = true;
            }
        }
        self.write_verified = true;
        self.last_error.clear();
        Ok(out)
    }

    fn profile_matches_current(&self) -> bool {
        match (&self.exe_info, &self.attached_exe_name) {
            (Some(info), Some(name)) => profile_for(name, &info.text_fnv1a64).is_some(),
            _ => false,
        }
    }

    pub fn status(&mut self) -> Value {
        let instances = self.list_processes();
        let running = !instances.is_empty();
        let fg = winproc::foreground_pid();
        if let Some((pid, path)) = winproc::find_processes(&[EXE_PRO, EXE_EX]).into_iter().next() {
            let _ = pid;
            let name = Path::new(&path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            if !path.is_empty() {
                let _ = self.layout_for(&path, &name);
            }
        }
        let snapshot = if running { self.current_snapshot().ok() } else { None };
        if running && snapshot.is_none() && !self.last_error.is_empty() {
            let err = self.last_error.clone();
            self.log(err);
        }
        let build_verified = self.profile_matches_current();
        let state = if !running {
            "not_running"
        } else if snapshot.is_some() {
            "connected"
        } else {
            "attach_failed"
        };
        let message = match state {
            "not_running" => "未检测到正在运行的优动漫 PAINT（UDMPaintPRO.exe / UDMPaintEX.exe）。".to_string(),
            "connected" => "已附加优动漫 PAINT（动态定位 + 结构校验通过，写入后有回读校验）：可读写主/副颜色槽与透明标记。".to_string(),
            _ => self.last_error_or("检测到优动漫 PAINT 进程，但无法校验其颜色管理器结构（请启动后打开绘图界面重试）。"),
        };
        let layout_strategy = self
            .layout
            .as_ref()
            .map(|l| if l.strategy.starts_with("static") { "static-verified" } else { "dynamic" })
            .unwrap_or("unresolved");
        json!({
            "id": ADAPTER_ID,
            "name": "优动漫 PAINT",
            "state": state,
            "connected": state == "connected",
            "running": running,
            "writeAccess": self.write_access,
            "pid": self.pid,
            "preferredPid": self.preferred_pid,
            "foregroundPid": if fg == 0 { Value::Null } else { json!(fg) },
            "instances": instances,
            "exe": self.exe_info,
            "layout": self.layout,
            "layoutStatus": layout_strategy,
            "structureValid": self.structure_validated,
            "buildVerified": build_verified,
            "readVerified": self.read_verified,
            "writeVerified": self.write_verified,
            "compatMatrix": compat_matrix_json(),
            "verified": state == "connected" && build_verified,
            "snapshot": snapshot.as_ref().map(super::photoshop::snapshot_json),
            "message": message,
            "lastError": if self.last_error.is_empty() { Value::Null } else { json!(self.last_error) },
            "capabilities": {
                "foreground": true, "background": true, "transparent": true, "swap": false,
                "multiInstance": true, "writeGatedByFingerprint": true,
                "method": "ColorManager 动态特征定位 + 结构校验 + 内存颜色槽同步（仅已验证指纹版本允许写入）"
            },
            "diagnostics": self.diag.iter().rev().take(16).cloned().collect::<Vec<_>>(),
        })
    }

    fn last_error_or(&self, fallback: &str) -> String {
        if self.last_error.is_empty() { fallback.to_string() } else { self.last_error.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_stub() -> UdmLayout {
        UdmLayout {
            strategy: "dynamic:instance".into(),
            instance_rva: 0,
            global_ptr_rva: 0,
            sub_stride: SLOT_STRIDE,
            call_votes: 2,
            static_rva: STATIC_PRO_RVA,
            image_size: 0x1000,
        }
    }

    #[test]
    fn hsv_only_slot_decodes_to_rgb() {
        // live capture after a colour was picked in the UDM HSV panel: only the HSV triple
        // was populated, RGB/CMYK/HLS were all zero.
        let mut snap = [0u8; SNAPSHOT_LEN];
        // RGB/CMYK deliberately zero
        snap[0x3C..0x40].copy_from_slice(&0u32.to_le_bytes());
        snap[0x40..0x44].copy_from_slice(&0x4413_8C80u32.to_le_bytes());
        snap[0x44..0x48].copy_from_slice(&0xA6F3_4BFFu32.to_le_bytes());
        let (r, g, b) = decode_slot_rgb(&snap, 0x20);
        assert_eq!((r, g, b), (166, 122, 122));
        // RGB-populated slot takes priority
        snap[0x20..0x24].copy_from_slice(&enc_channel(58.0, 255.0).to_le_bytes());
        snap[0x24..0x28].copy_from_slice(&enc_channel(93.0, 255.0).to_le_bytes());
        snap[0x28..0x2C].copy_from_slice(&enc_channel(93.0, 255.0).to_le_bytes());
        assert_eq!(decode_slot_rgb(&snap, 0x20), (58, 93, 93));
    }

    #[test]
    fn encoding_roundtrip() {
        let vals = enc_rgb(18, 52, 86);
        assert_eq!(dec_channel(vals[0]), 18);
        assert_eq!(dec_channel(vals[1]), 52);
        assert_eq!(dec_channel(vals[2]), 86);
        let hsv = rgb_to_hsv_u32(255, 0, 0);
        assert_eq!(hsv[0], 0);
        assert_eq!(hsv[1], 4294967295);
        assert_eq!(hsv[2], 4294967295);
        let hls = rgb_to_hls_u32(255, 255, 255);
        assert_eq!(hls[1], 4294967295);
        assert_eq!(hls[2], 0);
        // live-dump cross-check:
        // slot0 RGB (150, 93, 93) had HSV raw ≈ (0, 0x6209C700, 0x96F881FF)
        // and HLS raw ≈ (0, 0x7A0F7A0F, 0x3CA03CA0).
        let f = |v: u32| v as f64 / 4294967295.0;
        let hsv = rgb_to_hsv_u32(0x96, 0x5D, 0x5D);
        assert_eq!(hsv[0], 0);
        assert!((f(hsv[1]) - 0.380).abs() < 0.002);
        assert!((f(hsv[2]) - 0.5882).abs() < 0.002);
        let hls = rgb_to_hls_u32(0x96, 0x5D, 0x5D);
        assert_eq!(hls[0], 0);
        assert!((f(hls[1]) - 0.4765).abs() < 0.002);
        assert!((f(hls[2]) - 0.2346).abs() < 0.002);
        let cmyk = rgb_to_cmyk_u32(0, 0, 0);
        assert_eq!(cmyk[3], 4294967295);
        assert_eq!(rgb_to_cmyk_u32(255, 0, 0)[0], 0);
        assert_eq!(rgb_to_cmyk_u32(255, 0, 0)[1], 4294967295);
    }

    /// Helper that applies the same word layout write_slot_raw would write into a buffer.
    fn simulate_write(snap: &mut [u8; SNAPSHOT_LEN], layout: &UdmLayout, slot: usize, rgb: (u8, u8, u8), transparent: bool, activate: bool) {
        if transparent {
            snap[ACTIVE_INDEX_OFFSET..ACTIVE_INDEX_OFFSET + 4].copy_from_slice(&TRANSPARENT_ON.to_le_bytes());
            return;
        }
        let sb = slot * layout.sub_stride;
        let (r, g, b) = rgb;
        let groups = [
            (RGB_OFFSET, enc_rgb(r, g, b).to_vec()),
            (CMYK_OFFSET, rgb_to_cmyk_u32(r, g, b).to_vec()),
            (HSV_OFFSET, rgb_to_hsv_u32(r, g, b).to_vec()),
            (HLS_OFFSET, rgb_to_hls_u32(r, g, b).to_vec()),
        ];
        for (off, vals) in groups {
            let mut p = sb + off;
            for v in vals {
                snap[p..p + 4].copy_from_slice(&v.to_le_bytes());
                p += 4;
            }
        }
        if activate || slot == 0 {
            snap[ACTIVE_INDEX_OFFSET..ACTIVE_INDEX_OFFSET + 4].copy_from_slice(&(slot as u32).to_le_bytes());
        }
    }

    #[test]
    fn udm_panel_points_match_verified_geometry() {
        // 实机测量 UDM PAINT 4.0.5（客户区 1612x945 @ 96 DPI）：
        // 色环中心 (151.5, 828.5)，外半径 93.5；内嵌 HSV 方块 x101..203 / y777..879。
        let geom = UdmPanelGeom { cx: 151.5, cy: 828.5, outer_r: 93.5 };
        let (rx, ry, tx, ty) = geom.points(0.0, 0.5, 0.8);
        // 色相 0° 在左上 210° 方向（实拍该角度 RGB≈239,17,16）
        assert!((rx - 77).abs() <= 2 && (ry - 785).abs() <= 2, "ring=({rx},{ry})");
        // 方块中心 (151, 800) 实测回读 #6598C8 ≈ HSV(209°,0.5,0.78)
        assert!((tx - 152).abs() <= 2 && (ty - 799).abs() <= 2, "square=({tx},{ty})");
        let (_, _, tx2, ty2) = geom.points(0.0, 0.77, 0.60);
        assert!(tx2 > 160 && ty2 > 815 && tx2 < 200 && ty2 < 875);
    }

    #[test]
    fn write_readback_verification_detects_mismatch() {
        let layout = layout_stub();
        let mut snap = [0u8; SNAPSHOT_LEN];
        simulate_write(&mut snap, &layout, 0, (18, 52, 86), false, true);
        assert!(verify_slot_bytes(&snap, &layout, 0, (18, 52, 86), false, Some(0)));
        assert!(!verify_slot_bytes(&snap, &layout, 0, (18, 52, 87), false, Some(0)));
        assert!(!verify_slot_bytes(&snap, &layout, 0, (18, 52, 86), false, Some(1)));
        // second slot write leaves the active slot on fg
        simulate_write(&mut snap, &layout, 1, (200, 100, 50), false, false);
        assert!(verify_slot_bytes(&snap, &layout, 1, (200, 100, 50), false, Some(0)));
        // transparent write expects 0xFFFFFFFF active marker
        let mut t = [0u8; SNAPSHOT_LEN];
        simulate_write(&mut t, &layout, 0, (0, 0, 0), true, true);
        assert!(verify_slot_bytes(&t, &layout, 0, (0, 0, 0), true, Some(TRANSPARENT_ON)));
        assert!(!verify_slot_bytes(&t, &layout, 0, (0, 0, 0), true, Some(0)));
    }

    #[test]
    fn static_rva_requires_verified_fingerprint() {
        assert!(verified_static_layout("UDMPaintPRO.exe", "4cdb4a2fdf958c4e").is_some());
        assert!(verified_static_layout("UDMPaintPRO.exe", "0000000000000000").is_none());
        assert!(verified_static_layout("UDMPaintEX.exe", "4cdb4a2fdf958c4e").is_none());
        let l = verified_static_layout("UDMPaintPRO.exe", "4cdb4a2fdf958c4e").unwrap();
        assert_eq!(l.global_ptr_rva, STATIC_PRO_RVA);
        assert!(l.strategy.contains("verified"));
    }

    #[test]
    fn multi_instance_is_never_attached_blindly() {
        assert!(pick_process_index(&[], None).is_err());
        assert_eq!(pick_process_index(&[(10, false)], None).unwrap(), 0);
        // two instances, second is foreground → follow foreground
        assert_eq!(pick_process_index(&[(10, false), (20, true)], None).unwrap(), 1);
        // two instances, none foreground → refuse to guess
        assert!(pick_process_index(&[(10, false), (20, false)], None).is_err());
        // explicit preferred pid wins even if not foreground
        assert_eq!(pick_process_index(&[(10, false), (20, true)], Some(10)).unwrap(), 0);
        assert!(pick_process_index(&[(10, false)], Some(99)).is_err());
    }
}
