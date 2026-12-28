//! PaintTool SAI 2 adapter — memory colour sync + compatibility metadata.
//!
//! SAI 2 has no scripting or IPC interface; colour sync is done by locating the
//! global active-colour slot inside the running `sai2.exe` process:
//!
//! - the slot is found by scanning the executable's `.text` section for one of the
//!   three known "write current colour into the global slot" instruction patterns
//!   (pre-2024 / after-2024 / after-2026 builds), then resolving the RIP-relative
//!   operand to an RVA and adding the module base;
//! - a candidate slot is only accepted when the process memory is readable and the
//!   two opacity bytes adjacent to the FG/BG triples are plausible (0x00 or 0xFF);
//! - the slot layout is `[B,G,R,A][B,G,R,A]`: main brush colour at `+0`, sub colour
//!   at `+4`, opacity byte `0x00` = transparent (native transparent-colour eraser).
//!
//! Writes are verified by reading the slot back; after a successful write the
//! paint-tool colour swatch / stroke-preview child windows of SAI are invalidated
//! so they repaint from the new slot value (SAI keeps painting with the slot value
//! immediately; only its widgets are stale until repainted).
//!
//! The version fingerprint database (`sai2_compat.json`) and manual test records
//! from 2.x are kept for diagnostics.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::pe::PeImage;
use super::winproc::{self, ProcessMem};
use super::{LinkSnapshot, SlotColor, WriteSpec};

pub const ADAPTER_ID: &str = "sai2";
const EXE: &str = "sai2.exe";
const DB_FILE: &str = "sai2_compat.json";

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Sai2VersionEntry {
    pub version: String,
    pub exe_sha256: String,
    pub text_sha256: String,
    pub text_fnv1a64: String,
    pub arch: String,
    pub identified: bool,
    pub structure_validated: bool,
    pub read_ok: bool,
    pub write_ok: bool,
    pub ui_refresh_ok: bool,
    pub verified: bool,
    pub verified_at: Option<String>,
    pub notes: String,
    #[serde(default)]
    pub exe_path: String,
    #[serde(default)]
    pub test_env: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sai2ExeInfo {
    pub path: String,
    pub version: String,
    pub product_version: String,
    pub product_name: String,
    pub arch: String,
    pub file_sha256: String,
    pub text_sha256: String,
    pub text_fnv1a64: String,
    pub text_len: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Sai2Db {
    #[serde(default)]
    entries: Vec<Sai2VersionEntry>,
}

/// One signature that writes the active colour into the global slot.
struct Sig {
    name: &'static str,
    pattern: &'static [Option<u8>],
    disp_offset: usize,
    next_rip_offset: usize,
}

const SIGS: &[Sig] = &[
    // after-2026:  mov eax,ecx ; shr eax,10h ; mov edx,ecx ; mov [rip+disp],cl
    Sig {
        name: "after-2026",
        pattern: &[
            Some(0x8B), Some(0xC1), Some(0xC1), Some(0xE8), Some(0x10), Some(0x8B), Some(0xD1), Some(0x88), Some(0x0D),
            None, None, None, None,
        ],
        disp_offset: 9,
        next_rip_offset: 13,
    },
    // after-2024: call ... ; mov ecx,1 ; mov [rip+disp],al
    Sig {
        name: "after-2024",
        pattern: &[
            Some(0xE8), None, None, None, None, Some(0xB9), Some(0x01), Some(0x00), Some(0x00), Some(0x00), Some(0x88), Some(0x05),
            None, None, None, None,
        ],
        disp_offset: 12,
        next_rip_offset: 16,
    },
    // pre-2024: mov ecx,3 ; mov [rip+disp],al
    Sig {
        name: "pre-2024",
        pattern: &[
            Some(0xB9), Some(0x03), Some(0x00), Some(0x00), Some(0x00), Some(0x88), Some(0x05),
            None, None, None, None,
        ],
        disp_offset: 7,
        next_rip_offset: 11,
    },
];

/// Resolve the colour-slot RVA from `.text`. Pure function (unit-tested).
pub fn resolve_color_rva(pe: &PeImage) -> Option<(u32, &'static str)> {
    if !pe.is_x64() {
        return None; // 32-bit SAI2 builds use absolute addressing; not supported here.
    }
    let text = &pe.text;
    for sig in SIGS {
        let plen = sig.pattern.len();
        if text.len() <= plen + sig.next_rip_offset {
            continue;
        }
        let mut i = 0usize;
        while i + plen <= text.len() {
            let mut ok = true;
            for (j, p) in sig.pattern.iter().enumerate() {
                if let Some(b) = p {
                    if text[i + j] != *b {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                let d = i + sig.disp_offset;
                let disp = i32::from_le_bytes([text[d], text[d + 1], text[d + 2], text[d + 3]]) as i64;
                let insn_rva = pe.text_rva as i64 + i as i64;
                let target = insn_rva + sig.next_rip_offset as i64 + disp;
                if target > 0 && target < pe.size_of_image as i64 {
                    return Some((target as u32, sig.name));
                }
            }
            i += 1;
        }
    }
    None
}

fn bgr(rgb: (u8, u8, u8)) -> [u8; 3] {
    [rgb.2, rgb.1, rgb.0]
}
fn rgb_from(b: &[u8]) -> (u8, u8, u8) {
    (b[2], b[1], b[0])
}

/// Decode an 8-byte colour block into a snapshot.
fn decode_block(d: &[u8]) -> LinkSnapshot {
    let (fr, fg, fb) = rgb_from(&d[0..3]);
    let (br, bg, bb) = rgb_from(&d[4..7]);
    LinkSnapshot {
        fg: SlotColor { r: fr, g: fg, b: fb, transparent: d[3] == 0x00 },
        bg: SlotColor { r: br, g: bg, b: bb, transparent: d[7] == 0x00 },
        active: 0,
    }
}

fn plausible_block(d: &[u8]) -> bool {
    d.len() >= 8 && (d[3] == 0x00 || d[3] == 0xFF) && (d[7] == 0x00 || d[7] == 0xFF)
}

/// SAI 2 的颜色面板是自绘控件：直接写色槽后，再把当前前景色写入面板的 HSV/VHSV/HSL
/// 选择器字段，并同步滑块数值、数字读数和色轮重绘，界面与画笔颜色同时精确跟随。
/// 不移动真实光标、不注入鼠标点击；无法解析控件时仅返回错误并保持画笔颜色精确。
fn sync_native_color_ui(
    _pid: u32,
    mem: &ProcessMem,
    addr: usize,
    rgb: (u8, u8, u8),
    transparent: bool,
    mode: u8,
    controls: &SaiControls,
) -> Result<u64, String> {
    let t0 = Instant::now();
    let picker_addr = addr.checked_sub(0x20).ok_or("SAI2 色盘字段地址异常")?;
    let old = mem.read(picker_addr, 12).ok_or("未找到 SAI2 色盘字段")?;
    if old.len() < 12 {
        return Err("未找到 SAI2 色盘字段".into());
    }
    let old_f3 = f32::from_le_bytes([old[8], old[9], old[10], old[11]]) as f64;
    let (f1, f2, f3) = picker_values(mode, rgb, old_f3);
    let mut payload = [0u8; 16];
    payload[0..4].copy_from_slice(&(f1 as f32).to_le_bytes());
    payload[4..8].copy_from_slice(&(f2 as f32).to_le_bytes());
    payload[8..12].copy_from_slice(&(f3 as f32).to_le_bytes());
    payload[12..16].copy_from_slice(&(if transparent { 0.0f32 } else { 1.0f32 }).to_le_bytes());
    if !mem.write_checked(picker_addr, &payload) {
        return Err("写入 SAI2 色盘字段失败".into());
    }

    let h_num = ((f3 * 60.0).round() as i64).rem_euclid(360) as i32;
    let s_num = (f2 * 100.0).round().clamp(0.0, 100.0) as i32;
    let third_num = (f1 * 100.0).round().clamp(0.0, 100.0) as i32;
    for (ch, track, readout) in &controls.rows {
        let (value, max): (i32, i32) = match ch {
            'R' => (rgb.0 as i32, 255),
            'G' => (rgb.1 as i32, 255),
            'B' => (rgb.2 as i32, 255),
            'H' => (h_num, 359),
            'S' => (s_num, 100),
            'V' | 'L' => (third_num, 100),
            _ => continue,
        };
        sync_sai_slider(mem, *track, *readout, *ch, value.clamp(0, max) as u8, max)?;
    }
    repaint_sai_color_controls(controls);
    Ok(t0.elapsed().as_millis() as u64)
}

fn picker_values(mode: u8, rgb: (u8, u8, u8), old_f3: f64) -> (f64, f64, f64) {
    let rf = rgb.0 as f64 / 255.0;
    let gf = rgb.1 as f64 / 255.0;
    let bf = rgb.2 as f64 / 255.0;
    let mx = rf.max(gf).max(bf);
    let mn = rf.min(gf).min(bf);
    let delta = mx - mn;
    let l = (mx + mn) * 0.5;
    let h_deg = if delta <= 1e-9 {
        0.0
    } else if (mx - rf).abs() <= 1e-9 {
        60.0 * (((gf - bf) / delta) % 6.0)
    } else if (mx - gf).abs() <= 1e-9 {
        60.0 * ((bf - rf) / delta + 2.0)
    } else {
        60.0 * ((rf - gf) / delta + 4.0)
    };
    let h_deg = h_deg.rem_euclid(360.0);
    let f3 = if delta <= 1e-9 && old_f3.is_finite() && (0.0..6.1).contains(&old_f3) {
        old_f3
    } else {
        h_deg / 60.0
    };
    let s_hex = if mx <= 1e-9 { 0.0 } else { delta / mx };
    let s_hsl = if delta <= 1e-9 { 0.0 } else { delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-9) };
    let s_vhsv = if delta <= 1e-9 || mx <= 1e-9 {
        0.0
    } else {
        let k = 0.5 * (mx - 1.0);
        if k.abs() < 1e-9 {
            delta
        } else {
            let disc = (0.25 + k * delta).max(0.0);
            ((disc.sqrt() - 0.5) / k).clamp(0.0, 1.0)
        }
    };
    match mode {
        1 => (mx, s_hex, f3),
        2 => (l, s_hsl, f3),
        _ => (mx, s_vhsv, f3),
    }
}

fn detect_picker_mode(mem: &ProcessMem, addr: usize, slot_rgb: (u8, u8, u8), fallback: u8) -> u8 {
    let Some(addr) = addr.checked_sub(0x20) else { return fallback };
    let Some(d) = mem.read(addr, 12) else { return fallback };
    if d.len() < 12 {
        return fallback;
    }
    let f1 = f32::from_le_bytes([d[0], d[1], d[2], d[3]]) as f64;
    let f2 = f32::from_le_bytes([d[4], d[5], d[6], d[7]]) as f64;
    let f3 = f32::from_le_bytes([d[8], d[9], d[10], d[11]]) as f64;
    if !f1.is_finite() || !f2.is_finite() || !f3.is_finite() || f3 < 0.0 || f3 > 6.2 {
        return fallback;
    }
    let mut best = (fallback, f64::MAX);
    let h3 = picker_values(0, slot_rgb, f3).2;
    if (f3 - h3).abs() > 0.12 {
        return fallback;
    }
    for mode in 0u8..=2 {
        let (a, b, c) = picker_values(mode, slot_rgb, f3);
        let err = (a - f1).abs().max((b - f2).abs()).max((c - f3).abs());
        if err < best.1 {
            best = (mode, err);
        }
    }
    if best.1 <= 0.025 { best.0 } else { fallback }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SaiRect { left: i32, top: i32, right: i32, bottom: i32 }

#[derive(Clone)]
struct SaiChildInfo {
    hwnd: isize,
    parent: isize,
    text: String,
    rect: SaiRect,
    cw: i32,
    ch: i32,
}

#[derive(Clone)]
struct SaiControls {
    wheel: isize,
    rows: Vec<(char, isize, isize)>,
}

mod sai_native {
    use super::SaiRect;
    extern "system" {
        pub fn EnumWindows(cb: unsafe extern "system" fn(isize, isize) -> i32, lp: isize) -> i32;
        pub fn EnumChildWindows(hwnd: isize, cb: unsafe extern "system" fn(isize, isize) -> i32, lp: isize) -> i32;
        pub fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        pub fn IsWindowVisible(hwnd: isize) -> i32;
        pub fn IsIconic(hwnd: isize) -> i32;
        pub fn GetWindowRect(hwnd: isize, rc: *mut SaiRect) -> i32;
        pub fn GetClientRect(hwnd: isize, rc: *mut SaiRect) -> i32;
        pub fn GetParent(hwnd: isize) -> isize;
        pub fn GetWindowTextW(hwnd: isize, buf: *mut u16, n: i32) -> i32;
        pub fn GetPropW(hwnd: isize, name: *const u16) -> isize;
        pub fn SendMessageTimeoutW(hwnd: isize, msg: u32, wparam: usize, lparam: isize, flags: u32, timeout: u32, result: *mut usize) -> isize;
        pub fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
        pub fn InvalidateRect(hwnd: isize, rect: *const std::ffi::c_void, erase: i32) -> i32;
        pub fn UpdateWindow(hwnd: isize) -> i32;
    }
}

fn find_sai_controls(pid: u32) -> Option<SaiControls> {
    use sai_native::*;
    struct TopCtx { pid: u32, best: isize, best_area: i64 }
    unsafe extern "system" fn top_cb(hwnd: isize, lp: isize) -> i32 {
        let ctx = &mut *(lp as *mut TopCtx);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut wpid);
        if wpid == ctx.pid && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 {
            let mut r = SaiRect::default();
            if GetWindowRect(hwnd, &mut r) != 0 {
                let area = (r.right - r.left) as i64 * (r.bottom - r.top) as i64;
                if area > ctx.best_area {
                    ctx.best_area = area;
                    ctx.best = hwnd;
                }
            }
        }
        1
    }
    struct ChildCtx { rows: Vec<SaiChildInfo> }
    unsafe extern "system" fn child_cb(hwnd: isize, lp: isize) -> i32 {
        let ctx = &mut *(lp as *mut ChildCtx);
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut text_buf = [0u16; 32];
        let n = GetWindowTextW(hwnd, text_buf.as_mut_ptr(), 32).max(0) as usize;
        let mut r = SaiRect::default();
        let mut c = SaiRect::default();
        if GetWindowRect(hwnd, &mut r) != 0 && GetClientRect(hwnd, &mut c) != 0 {
            ctx.rows.push(SaiChildInfo {
                hwnd,
                parent: GetParent(hwnd),
                text: String::from_utf16_lossy(&text_buf[..n]).trim().to_string(),
                rect: r,
                cw: c.right - c.left,
                ch: c.bottom - c.top,
            });
        }
        1
    }
    unsafe {
        let mut top = TopCtx { pid, best: 0, best_area: 0 };
        let _ = EnumWindows(top_cb, &mut top as *mut TopCtx as isize);
        if top.best == 0 {
            return None;
        }
        let mut ctx = ChildCtx { rows: Vec::new() };
        let _ = EnumChildWindows(top.best, child_cb, &mut ctx as *mut ChildCtx as isize);
        let all = ctx.rows;
        let find_label = |want: &str| -> Option<&SaiChildInfo> {
            all.iter().find(|x| x.text == want && x.cw >= 4 && x.cw <= 48 && x.ch >= 4 && x.ch <= 36)
        };
        let r_lbl = find_label("R")?;
        let g_lbl = find_label("G")?;
        let b_lbl = find_label("B")?;
        let parent = r_lbl.parent;
        if g_lbl.parent != parent || b_lbl.parent != parent {
            return None;
        }
        let h_lbl = all.iter().find(|x| x.parent == parent && x.text == "H" && x.cw <= 48 && x.ch <= 36)?;
        let s_lbl = all.iter().find(|x| x.parent == parent && x.text == "S" && x.cw <= 48 && x.ch <= 36)?;
        let third_lbl = all.iter().find(|x| x.parent == parent && (x.text == "V" || x.text == "L") && x.cw <= 48 && x.ch <= 36)?;
        let third_ch = if third_lbl.text == "L" { 'L' } else { 'V' };
        let labels: Vec<(char, &SaiChildInfo)> = vec![
            ('R', r_lbl), ('G', g_lbl), ('B', b_lbl), ('H', h_lbl), ('S', s_lbl), (third_ch, third_lbl),
        ];
        let mut rows = Vec::with_capacity(6);
        for (ch, lbl) in &labels {
            let label_cy = (lbl.rect.top + lbl.rect.bottom) / 2;
            let label_right = lbl.rect.right;
            let mut track: Option<&SaiChildInfo> = None;
            for x in all.iter().filter(|x| x.parent == parent) {
                if x.hwnd == lbl.hwnd || !x.text.is_empty() || x.cw < 60 || x.cw > 460 || x.ch < 10 || x.ch > 42 {
                    continue;
                }
                let cy = (x.rect.top + x.rect.bottom) / 2;
                if (cy - label_cy).abs() <= 7 && x.rect.left >= label_right - 3 && x.rect.left <= lbl.rect.left + 120 {
                    if track.map_or(true, |t| x.rect.left < t.rect.left) {
                        track = Some(x);
                    }
                }
            }
            let track = track?;
            let mut readout: Option<&SaiChildInfo> = None;
            for x in all.iter().filter(|x| x.parent == parent) {
                if x.hwnd == track.hwnd || x.cw < 8 || x.cw > 64 || x.ch < 8 || x.ch > 30 {
                    continue;
                }
                let cy = (x.rect.top + x.rect.bottom) / 2;
                if (cy - label_cy).abs() <= 7 && x.rect.left >= track.rect.right - 4 && x.rect.left <= track.rect.right + 60 {
                    if readout.map_or(true, |r| x.rect.left < r.rect.left) {
                        readout = Some(x);
                    }
                }
            }
            let readout = readout?;
            rows.push((*ch, track.hwnd, readout.hwnd));
        }
        let first_label_top = labels.iter().map(|(_, l)| l.rect.top).min()?;
        // 色轮窗口与滑块区可能位于同一父容器的不同分支（或直接挂在更大面板容器下），
        // 因此在整个主窗口子树里按“位于滑块上方、接近正方形、面积最大”定位。
        let wheel = all
            .iter()
            .filter(|x| {
                x.text.is_empty()
                    && x.cw >= 130
                    && x.cw <= 480
                    && x.ch >= 110
                    && x.ch <= 480
                    && (x.cw as f64 / x.ch.max(1) as f64) >= 0.8
                    && (x.cw as f64 / x.ch.max(1) as f64) <= 1.35
                    && x.rect.top < first_label_top
                    && x.rect.bottom <= first_label_top + 12
                    && x.rect.bottom >= first_label_top - 160
            })
            .max_by_key(|x| x.cw * x.ch)?;
        Some(SaiControls { wheel: wheel.hwnd, rows })
    }
}

fn sync_sai_slider(
    mem: &ProcessMem,
    track: isize,
    readout: isize,
    ch: char,
    value: u8,
    expected_max: i32,
) -> Result<(), String> {
    use sai_native::*;
    let prop: Vec<u16> = "SYSTEMAX-WININFO\0".encode_utf16().collect();
    let wi = unsafe { GetPropW(track, prop.as_ptr()) } as usize;
    if wi == 0 {
        return Err(format!("未找到 SAI2 滑块 {ch} 窗口信息"));
    }
    let Some(wi_mem) = mem.read(wi, 0x80) else {
        return Err(format!("无法读取 SAI2 滑块 {ch} 窗口信息"));
    };
    let mut obj: Option<usize> = None;
    for off in [0x68usize, 0x70usize] {
        if off + 8 > wi_mem.len() {
            continue;
        }
        let p = u64::from_le_bytes(wi_mem[off..off + 8].try_into().ok().unwrap()) as usize;
        if p == 0 {
            continue;
        }
        let Some(buf) = mem.read(p, 0x200) else { continue };
        if buf.len() >= 0x20
            && &buf[0..8] == b"-iu-rabc"
            && u64::from_le_bytes(buf[8..16].try_into().unwrap()) as isize == track
            && u64::from_le_bytes(buf[16..24].try_into().unwrap()) as usize == wi
        {
            obj = Some(p);
            break;
        }
    }
    let obj = obj.ok_or_else(|| format!("未找到 SAI2 滑块 {ch} 数值对象"))?;
    let Some(buf) = mem.read(obj, 0x200) else {
        return Err(format!("无法读取 SAI2 滑块 {ch} 数值对象"));
    };
    // 用窗口当前读到的数字做辅助校验（窗口刚创建时可能为空，忽略即可）。
    let mut cur_text = [0u16; 16];
    let n = unsafe { GetWindowTextW(readout, cur_text.as_mut_ptr(), 16) }.max(0) as usize;
    let old_val = String::from_utf16_lossy(&cur_text[..n]).trim().parse::<i32>().ok();
    let want = value as i32;
    let cur_at = |off: usize| -> Option<i32> {
        if off + 4 > buf.len() { return None; }
        Some(i32::from_le_bytes(buf[off..off + 4].try_into().unwrap()))
    };
    let mut candidates: Vec<usize> = Vec::new();
    // 先检查已验证的两种对象布局：max 字段始终在 cur 前 0x0C 字节。
    for cur_off in [0x138usize, 0x8Cusize] {
        if cur_off < 0x0C || cur_off + 4 > buf.len() {
            continue;
        }
        let mx = i32::from_le_bytes(buf[cur_off - 0x0C..cur_off - 0x08].try_into().unwrap());
        if mx == expected_max {
            if let Some(cur) = cur_at(cur_off) {
                if (0..=expected_max).contains(&cur) {
                    candidates.push(cur_off);
                }
            }
        }
    }
    // 未知布局时在对象缓冲区内搜索 (max == expected_max, cur 紧随 +0x0C) 的结构。
    for off in (0x1C..=0x1f0).step_by(4) {
        if off + 4 > buf.len() || candidates.contains(&off) {
            continue;
        }
        let mx = i32::from_le_bytes(buf[off - 0x0C..off - 0x08].try_into().unwrap());
        if mx == expected_max {
            if let Some(cur) = cur_at(off) {
                if (0..=expected_max).contains(&cur) {
                    candidates.push(off);
                }
            }
        }
    }
    let cur_off = candidates
        .iter()
        .copied()
        .find(|off| old_val.is_some() && cur_at(*off) == old_val)
        .or_else(|| candidates.first().copied())
        .ok_or_else(|| format!("未解析到 SAI2 滑块 {ch} 数值偏移"))?;
    let val_bytes = want.clamp(0, expected_max).to_le_bytes();
    if !mem.write_checked(obj + cur_off, &val_bytes) {
        return Err(format!("写入 SAI2 滑块 {ch} 数值失败"));
    }
    let text = format!("{:03}", value);
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let mut out = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(readout, 0x000C, 0, wide.as_ptr() as isize, 0x0002, 80, &mut out);
        InvalidateRect(track, std::ptr::null(), 0);
        InvalidateRect(readout, std::ptr::null(), 0);
        UpdateWindow(track);
    }
    Ok(())
}

fn repaint_sai_color_controls(controls: &SaiControls) {
    use sai_native::*;
    unsafe {
        for (_, track, _) in &controls.rows {
            InvalidateRect(*track, std::ptr::null(), 0);
            UpdateWindow(*track);
        }
        InvalidateRect(controls.wheel, std::ptr::null(), 1);
        UpdateWindow(controls.wheel);
    }
    for i in 0..4 {
        let x = 100 + (i % 2);
        let lp = (100usize << 16) | x;
        unsafe {
            PostMessageW(controls.wheel, 0x0200, 0, lp as isize);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    unsafe {
        InvalidateRect(controls.wheel, std::ptr::null(), 1);
    }
}

pub struct Sai2Link {
    data_dir: PathBuf,
    diag: Vec<String>,
    cached: Option<(String, u64, u128, Sai2ExeInfo)>,
    pe: Option<PeImage>,
    mem: Option<ProcessMem>,
    /// Attached process id (None when not connected).
    pub pid: Option<u32>,
    color_addr: Option<usize>,
    /// Attached process creation time + module base, used to detect PID reuse / restart
    /// before every fast realtime preview write.
    attached_creation: Option<u64>,
    attached_base: Option<usize>,
    /// 实时预览周期性校验：避免每帧枚举进程/模块；句柄写入失败仍会立即断开。
    last_identity_check: Option<Instant>,
    preview_writes_since_check: u32,
    method: String,
    preferred_pid: Option<u32>,
    /// 是否允许写色后同步 SAI 色轮/滑块面板（与优动漫相同的开关；默认开启）。
    wheel_sync_enabled: bool,
    /// 找不到滑块控件时只记录一次日志，避免连续写入刷屏。
    ui_sync_missing_logged: bool,
    /// 已定位的 SAI2 颜色滑块/色轮控件句柄缓存：控件在窗口存续期间稳定，避免每次写入
    /// 枚举顶层窗口+全部子窗口（实测可省 5–15ms/次）；失败时清空重新定位。
    controls_cache: Option<(u32, SaiControls)>,
    /// 原生色板滑块同步的节流与延后状态：最近一次同步时间、冷却截止、上次同步颜色与挂起目标。
    last_ui_sync_at: Option<Instant>,
    ui_sync_cooldown_until: Option<Instant>,
    last_ui_synced_rgb: Option<(u8, u8, u8)>,
    pending_ui_sync: Option<(u8, u8, u8)>,
    /// SAI 色盘模式：0=VHSV（默认），1=HSV，2=HSL；按当前色盘字段自动识别。
    picker_mode: u8,
}

fn candidate_paths() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for (pid, path) in winproc::find_processes(&[EXE]) {
        let _ = pid;
        if !path.is_empty() {
            out.push(PathBuf::from(path));
        }
    }
    for e in winproc::registry_uninstall_entries() {
        let dn = e.display_name.to_ascii_lowercase();
        if !dn.contains("sai") {
            continue;
        }
        if !e.install_location.is_empty() {
            out.push(PathBuf::from(&e.install_location).join(EXE));
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "LOCALAPPDATA"] {
        if let Some(v) = std::env::var_os(var) {
            roots.push(PathBuf::from(v));
        }
    }
    let rels = [
        "SYSTEMAX Software Development\\SAI2\\sai2.exe",
        "SYSTEMAX Software Development\\PaintTool SAI Ver.2\\sai2.exe",
        "SYSTEMAX Software Development\\sai2\\sai2.exe",
        "SYSTEMAX Software Development\\SAI\\sai2.exe",
        "PaintTool SAI Ver.2\\sai2.exe",
    ];
    for r in &roots {
        for rel in rels {
            out.push(r.join(rel));
        }
        let sysdir = r.join("SYSTEMAX Software Development");
        if let Ok(rd) = std::fs::read_dir(&sysdir) {
            for e in rd.flatten() {
                let d = e.path();
                if d.is_dir() {
                    let p = d.join("sai2.exe");
                    if p.is_file() {
                        out.push(p);
                    }
                    if let Ok(rd2) = std::fs::read_dir(&d) {
                        for e2 in rd2.flatten() {
                            let p2 = e2.path().join("sai2.exe");
                            if p2.is_file() {
                                out.push(p2);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut drive_roots: Vec<PathBuf> = Vec::new();
    if let Ok(system_drive) = std::env::var("SystemDrive") {
        drive_roots.push(PathBuf::from(format!("{system_drive}\\")));
    } else {
        drive_roots.push(PathBuf::from("C:\\"));
    }
    for root in drive_roots {
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        for d in rd.flatten() {
            let p = d.path();
            if !p.is_dir() {
                continue;
            }
            let name = d.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.contains("sai") && !name.contains("pivink") {
                continue;
            }
            let exe = p.join(EXE);
            if exe.is_file() {
                out.push(exe);
            }
            if let Ok(sub) = std::fs::read_dir(&p) {
                for s in sub.flatten() {
                    let e2 = s.path().join(EXE);
                    if e2.is_file() {
                        out.push(e2);
                    }
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| p.is_file() && seen.insert(p.to_string_lossy().to_ascii_lowercase()));
    out
}

impl Sai2Link {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            diag: Vec::new(),
            cached: None,
            pe: None,
            mem: None,
            pid: None,
            color_addr: None,
            attached_creation: None,
            attached_base: None,
            last_identity_check: None,
            preview_writes_since_check: 0,
            method: String::new(),
            preferred_pid: None,
            wheel_sync_enabled: true,
            ui_sync_missing_logged: false,
            controls_cache: None,
            last_ui_sync_at: None,
            ui_sync_cooldown_until: None,
            last_ui_synced_rgb: None,
            pending_ui_sync: None,
            picker_mode: 0,
        }
    }

    pub fn set_preferred_pid(&mut self, pid: Option<u32>) {
        self.preferred_pid = pid;
    }

    pub fn set_wheel_sync(&mut self, enabled: bool) {
        self.wheel_sync_enabled = enabled;
        if !enabled {
            self.pending_ui_sync = None;
            self.last_ui_synced_rgb = None;
        }
    }

    fn db_path(&self) -> PathBuf {
        self.data_dir.join(DB_FILE)
    }
    fn load_db(&self) -> Sai2Db {
        std::fs::read_to_string(self.db_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    fn save_db(&self, db: &Sai2Db) -> Result<(), String> {
        let text = serde_json::to_string_pretty(db).map_err(|e| e.to_string())?;
        std::fs::write(self.db_path(), text).map_err(|e| format!("保存 SAI2 兼容性数据库失败: {e}"))
    }

    pub fn diagnostics(&self) -> Vec<String> {
        self.diag.clone()
    }
    pub fn clear_diagnostics(&mut self) {
        self.diag.clear();
    }

    fn log(&mut self, s: String) {
        self.diag.push(format!("[sai2] {s}"));
        if self.diag.len() > 64 {
            let drop = self.diag.len() - 64;
            self.diag.drain(0..drop);
        }
    }

    fn inspect(&mut self, path: &Path) -> Option<Sai2ExeInfo> {
        let p = path.to_string_lossy().to_string();
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis()).unwrap_or(0);
        if let Some((cp, len, mt, info)) = &self.cached {
            if *cp == p && *len == meta.len() && *mt == mtime {
                return Some(info.clone());
            }
        }
        let pe = match PeImage::load(path) {
            Ok(v) => v,
            Err(e) => {
                self.log(format!("PE 解析失败 {p}: {e}"));
                return None;
            }
        };
        let info = Sai2ExeInfo {
            path: p.clone(),
            version: winproc::file_version(&p),
            product_version: winproc::file_product_version(&p),
            product_name: winproc::file_product_name(&p),
            arch: pe.arch().to_string(),
            file_sha256: pe.file_sha256(),
            text_sha256: pe.text_sha256(),
            text_fnv1a64: format!("{:016x}", pe.text_fnv1a64()),
            text_len: pe.text.len(),
        };
        self.cached = Some((p, meta.len(), mtime, info.clone()));
        Some(info)
    }

    fn detect_installed(&mut self) -> Option<Sai2ExeInfo> {
        for p in candidate_paths() {
            if let Some(info) = self.inspect(&p) {
                return Some(info);
            }
        }
        None
    }

    fn drop_mem(&mut self) {
        self.mem = None;
        self.pid = None;
        self.color_addr = None;
        self.attached_creation = None;
        self.attached_base = None;
        self.last_identity_check = None;
        self.preview_writes_since_check = 0;
        self.method.clear();
        self.pe = None;
        self.controls_cache = None;
        self.last_ui_sync_at = None;
        self.ui_sync_cooldown_until = None;
        self.last_ui_synced_rgb = None;
        self.pending_ui_sync = None;
        self.picker_mode = 0;
    }

    /// Attach to a running SAI2 process and resolve its colour slot.
    pub fn connect(&mut self, want_pid: Option<u32>) -> Result<Value, String> {
        let procs = winproc::find_processes(&[EXE]);
        if procs.is_empty() {
            self.drop_mem();
            return Err("未检测到正在运行的 PaintTool SAI 2".into());
        }
        let pinned = want_pid.or(self.preferred_pid);
        let target = if let Some(want) = pinned {
            procs
                .iter()
                .find(|(pid, _)| *pid == want)
                .cloned()
                .ok_or_else(|| format!("目标 PaintTool SAI 2 实例（PID {want}）已退出，未改写到其他实例"))?
        } else {
            procs.first().cloned().ok_or("未找到可附加的 SAI 2 进程")?
        };
        let (pid, path) = target;
        if self.pid == Some(pid) && self.mem.is_some() && self.color_addr.is_some() {
            let snap = self.read()?;
            return Ok(json!({ "ok": true, "connected": true, "pid": pid, "snapshot": super::photoshop::snapshot_json(&snap) }));
        }
        self.drop_mem();
        let pe = match PeImage::load(Path::new(&path)) {
            Ok(p) => p,
            Err(e) => {
                self.log(format!("无法读取 sai2.exe：{e}"));
                return Err(format!("无法读取 SAI2 可执行文件：{e}"));
            }
        };
        let (rva, method) = match resolve_color_rva(&pe) {
            Some(v) => v,
            None => {
                self.log(format!("SAI2 特征码未命中（arch={} text_len={}）", pe.arch(), pe.text.len()));
                return Err("该 SAI2 版本未能通过特征码定位颜色槽，无法读取/写入（安全降级：复制 HEX）".into());
            }
        };
        let mem = match ProcessMem::open(pid, true) {
            Ok(m) => m,
            Err(e) => {
                self.log(format!("打开 SAI2 进程失败：{e}"));
                return Err(format!("{e}。请确认 SAI2 未以管理员身份运行，或以管理员身份运行 ArtKit"));
            }
        };
        let base = match winproc::module_base(pid, EXE) {
            Some(b) => b,
            None => {
                self.log("未能取得 sai2.exe 模块基址".into());
                return Err("未能取得 SAI2 模块基址".into());
            }
        };
        let addr = base + rva as usize;
        match mem.read(addr, 8) {
            Some(d) if plausible_block(&d) => {
                self.log(format!("已定位 SAI2 颜色槽 0x{addr:X}（signature:{method}, rva=0x{rva:X}）原始字节={:02X?}", d));
                self.pe = Some(pe);
                self.mem = Some(mem);
                self.pid = Some(pid);
                self.color_addr = Some(addr);
                self.attached_creation = winproc::process_creation_time(pid);
                self.attached_base = Some(base);
                self.method = format!("signature:{method}");
                let snap = self.read()?;
                Ok(json!({ "ok": true, "connected": true, "pid": pid, "method": self.method, "snapshot": super::photoshop::snapshot_json(&snap) }))
            }
            Some(d) => {
                self.log(format!("候选颜色槽不可信（0x{addr:X} 字节 {:02X?}）", d));
                Err("已定位到候选地址，但内容不像 SAI2 颜色槽；已放弃读写".into())
            }
            None => {
                self.log(format!("读取候选颜色槽失败 0x{addr:X}"));
                Err("无法读取 SAI2 颜色槽内存".into())
            }
        }
    }

    pub fn disconnect(&mut self) {
        self.drop_mem();
    }

    fn ensure(&mut self) -> Result<(), String> {
        if self.mem.is_some() && self.color_addr.is_some() && self.pid.is_some() {
            return Ok(());
        }
        self.connect(None).map(|_| ())
    }

    pub fn read(&mut self) -> Result<LinkSnapshot, String> {
        self.ensure()?;
        self.maybe_flush_ui_sync();
        let (Some(mem), Some(addr)) = (&self.mem, self.color_addr) else {
            return Err("SAI2 未连接".into());
        };
        match mem.read(addr, 8) {
            Some(d) if plausible_block(&d) => Ok(decode_block(&d)),
            _ => {
                self.drop_mem();
                Err("读取 SAI2 颜色槽失败（SAI2 可能已退出），已断开连接".into())
            }
        }
    }

    /// 滑块同步/失败后把前景色精确字节写回颜色槽（保留当前背景色与透明度字节）。
    fn restore_exact_fg(&mut self, rgb: (u8, u8, u8)) -> bool {
        let (Some(mem), Some(addr)) = (self.mem.as_ref(), self.color_addr) else { return false };
        let Some(cur) = mem.read(addr, 8) else {
            self.drop_mem();
            return false;
        };
        if cur.len() < 8 || !plausible_block(&cur) {
            self.drop_mem();
            return false;
        }
        let mut next = [0u8; 8];
        next.copy_from_slice(&cur[..8]);
        next[0..3].copy_from_slice(&bgr(rgb));
        next[3] = 0xFF;
        mem.write_checked(addr, &next)
    }

    fn cached_controls(&mut self, pid: u32) -> Option<SaiControls> {
        if let Some((p, c)) = &self.controls_cache {
            if *p == pid {
                return Some(c.clone());
            }
        }
        match find_sai_controls(pid) {
            Some(c) => {
                self.controls_cache = Some((pid, c.clone()));
                Some(c)
            }
            None => None,
        }
    }

    fn invalidate_controls_cache(&mut self) {
        self.controls_cache = None;
    }

    /// 高频写入被节流/超时延后的色轮同步：在后续 read/poll 空闲窗口里补发一次，
    /// 完成后回写精确颜色槽，避免界面色轮停留在旧色或把精确画笔色覆盖成量化值。
    fn maybe_flush_ui_sync(&mut self) {
        if !self.wheel_sync_enabled {
            self.pending_ui_sync = None;
            return;
        }
        let Some(target) = self.pending_ui_sync else { return };
        if self.last_ui_synced_rgb == Some(target) {
            self.pending_ui_sync = None;
            return;
        }
        if self.ui_sync_cooldown_until.map_or(false, |t| Instant::now() < t) {
            return;
        }
        if self.last_ui_sync_at.map_or(false, |t| t.elapsed() < Duration::from_millis(90)) {
            return;
        }
        let Some(pid) = self.pid else { return };
        let Some(addr) = self.color_addr else { return };
        let Some(controls) = self.cached_controls(pid) else {
            self.ui_sync_cooldown_until = Some(Instant::now() + Duration::from_millis(2000));
            return;
        };
        let Some(mem) = self.mem.as_ref() else { return };
        let mode = self.picker_mode;
        let result = sync_native_color_ui(pid, mem, addr, target, false, mode, &controls);
        match result {
            Ok(ui_ms) => {
                self.last_ui_sync_at = Some(Instant::now());
                self.last_ui_synced_rgb = Some(target);
                self.pending_ui_sync = None;
                self.ui_sync_cooldown_until = None;
                self.ui_sync_missing_logged = false;
                self.restore_exact_fg(target);
                self.log(format!(
                    "SAI2 延后色轮同步（#{:02X}{:02X}{:02X}）完成，耗时 {ui_ms}ms，色槽保持精确值",
                    target.0, target.1, target.2
                ));
            }
            Err(e) => {
                self.restore_exact_fg(target);
                self.controls_cache = None;
                if e.contains("未找到") {
                    self.pending_ui_sync = None;
                }
                self.ui_sync_cooldown_until = Some(Instant::now() + Duration::from_millis(2000));
                if !self.ui_sync_missing_logged {
                    self.ui_sync_missing_logged = true;
                    self.log(format!("SAI2 延后色轮同步暂不可用，颜色保持精确值：{e}"));
                }
            }
        }
    }

    /// Fast realtime foreground preview: reuses the verified process handle and colour-slot
    /// address, writes only the 4 foreground bytes, and skips window invalidation and
    /// post-write read-back. PID reuse / restart / module-base change immediately disconnects.
    /// Full `write()` remains the only path for final confirmation (read-back + repaint).
    pub fn write_preview_fast(&mut self, spec: &WriteSpec) -> Result<(), String> {
        if spec.op != "fg" || spec.transparent {
            return Err("SAI2 快速预览仅支持不透明前景色".into());
        }
        let (Some(pid), Some(mem), Some(addr), Some(base)) = (self.pid, self.mem.as_ref(), self.color_addr, self.attached_base) else {
            return Err("SAI2 未连接".into());
        };
        // 完整进程身份/模块基址校验按时间与写入次数节流（500ms 或 64 次），
        // 避免每帧枚举进程/模块；句柄失效或进程退出时 WriteProcessMemory 失败会立即断开。
        let identity_due = self
            .last_identity_check
            .map(|t| t.elapsed() >= Duration::from_millis(500))
            .unwrap_or(true)
            || self.preview_writes_since_check >= 64;
        if identity_due {
            if !winproc::process_exists(pid)
                || self.attached_creation.map(|ct| winproc::process_creation_time(pid) != Some(ct)).unwrap_or(true)
                || winproc::module_base(pid, EXE) != Some(base)
            {
                self.drop_mem();
                return Err("SAI2 进程已退出/重启或模块基址变化，已断开连接并停止实时预览".into());
            }
            self.last_identity_check = Some(Instant::now());
            self.preview_writes_since_check = 0;
        }
        self.preview_writes_since_check = self.preview_writes_since_check.saturating_add(1);
        let bytes = bgr((spec.rgb.r, spec.rgb.g, spec.rgb.b));
        // Only the 4-byte foreground colour block (BGR + alpha); background untouched.
        let mut fg = [0u8; 4];
        fg[0..3].copy_from_slice(&bytes);
        fg[3] = 0xFF;
        if !mem.write_checked(addr, &fg) {
            self.drop_mem();
            return Err("写入 SAI2 前景色槽失败，已断开连接".into());
        }
        Ok(())
    }

    /// Write `spec` into the colour block, read it back, and nudge SAI's swatch windows
    /// to repaint. Returns `(snapshot_after_write, verified)`.
    pub fn write(&mut self, spec: &WriteSpec) -> Result<(LinkSnapshot, bool), String> {
        self.ensure()?;
        let pid = self.pid.ok_or("SAI2 未连接")?;
        let cached_controls = if self.wheel_sync_enabled { self.cached_controls(pid) } else { None };
        let (Some(mem), Some(addr)) = (&self.mem, self.color_addr) else {
            return Err("SAI2 未连接".into());
        };
        let cur = mem.read(addr, 8).ok_or("读取 SAI2 颜色槽失败")?;
        if cur.len() < 8 || !plausible_block(&cur) {
            self.drop_mem();
            return Err("SAI2 颜色槽内容异常，已断开连接".into());
        }
        let mut next = [0u8; 8];
        next.copy_from_slice(&cur[..8]);
        let alpha = |transparent: bool| if transparent { 0x00 } else { 0xFF };
        match spec.op.as_str() {
            "fg" => {
                next[0..3].copy_from_slice(&bgr((spec.rgb.r, spec.rgb.g, spec.rgb.b)));
                next[3] = alpha(spec.transparent);
            }
            "bg" => {
                next[4..7].copy_from_slice(&bgr((spec.rgb.r, spec.rgb.g, spec.rgb.b)));
                next[7] = alpha(spec.transparent);
            }
            "both" => {
                next[0..3].copy_from_slice(&bgr((spec.rgb.r, spec.rgb.g, spec.rgb.b)));
                next[3] = alpha(spec.transparent);
                if let Some(bgc) = spec.bg {
                    next[4..7].copy_from_slice(&bgr((bgc.r, bgc.g, bgc.b)));
                    next[7] = 0xFF;
                }
            }
            "swap" => {
                let (a, b) = next.split_at_mut(4);
                a.swap_with_slice(b);
            }
            other => return Err(format!("不支持的写入操作: {other}")),
        }
        // SAI 色盘模式与当前色槽/色盘字段匹配，写色前先识别，避免把 VHSV 字段写进 HSV/HSL 模式。
        let mut mode = self.picker_mode;
        if self.wheel_sync_enabled && matches!(spec.op.as_str(), "fg" | "both" | "swap") && next[3] != 0 {
            mode = detect_picker_mode(mem, addr, (cur[2], cur[1], cur[0]), mode);
        }
        if !mem.write_checked(addr, &next) {
            return Err("写入 SAI2 颜色槽失败".into());
        }
        // 写后让 SAI 色块重绘；开启色轮同步时直接更新色盘字段、滑块数值、读数与色轮重绘。
        let mut repainted = winproc::invalidate_small_windows(pid);
        let mut ui_ok_this_time = false;
        let mut controls_failed = false;
        let mut ui_note: Option<String> = None;
        let mut ui_warn: Option<String> = None;
        let mut last_ui_at = self.last_ui_sync_at;
        let mut cooldown = self.ui_sync_cooldown_until;
        let mut last_synced = self.last_ui_synced_rgb;
        let mut pending = self.pending_ui_sync;
        let mut missing_logged = self.ui_sync_missing_logged;
        if self.wheel_sync_enabled {
            let affects_fg = matches!(spec.op.as_str(), "fg" | "both" | "swap") && next[3] != 0;
            if affects_fg {
                let target_ui = (next[2], next[1], next[0]);
                if last_synced == Some(target_ui) && pending.is_none() {
                    // 界面上已经显示同一颜色，无需重复更新。
                } else {
                    let recent = last_ui_at.map_or(false, |t| t.elapsed() < Duration::from_millis(80));
                    let cooling = cooldown.map_or(false, |t| Instant::now() < t);
                    if recent || cooling {
                        // 高频连续最终写入时节流：颜色仍逐位精确写入，界面同步挂起后补发。
                        pending = Some(target_ui);
                    } else {
                        match cached_controls
                            .as_ref()
                            .ok_or_else(|| "未找到 SAI2 颜色滑块控件".to_string())
                            .and_then(|controls| sync_native_color_ui(pid, mem, addr, target_ui, next[3] == 0, mode, controls))
                        {
                            Ok(ui_ms) => {
                                ui_ok_this_time = true;
                                last_ui_at = Some(Instant::now());
                                last_synced = Some(target_ui);
                                pending = None;
                                cooldown = None;
                                if self.diag.len() < 128 {
                                    ui_note = Some(format!(
                                        "SAI2 原生气盘同步完成，耗时 {ui_ms}ms（{}）：色轮/滑块/读数已跟随目标，色槽保持精确值",
                                        format!("#{:02X}{:02X}{:02X}", target_ui.0, target_ui.1, target_ui.2)
                                    ));
                                }
                            }
                            Err(e) => {
                                repainted |= winproc::invalidate_panel_windows(pid);
                                let _ = mem.write_checked(addr, &next);
                                controls_failed = true;
                                cooldown = Some(Instant::now() + Duration::from_millis(2000));
                                pending = if e.contains("未找到") { None } else { Some(target_ui) };
                                if !missing_logged {
                                    missing_logged = true;
                                    ui_warn = Some(format!("SAI2 原生气盘同步暂不可用，颜色已写入精确值并延后重试：{e}"));
                                }
                            }
                        }
                    }
                }
            } else {
                repainted |= winproc::invalidate_panel_windows(pid);
            }
        } else {
            pending = None;
            last_synced = None;
        }
        let after = match mem.read(addr, 8) {
            Some(d) if d.len() >= 8 && plausible_block(&d) => decode_block(&d),
            _ => {
                self.drop_mem();
                return Err("写入后回读 SAI2 颜色槽失败".into());
            }
        };
        if controls_failed {
            self.controls_cache = None;
        }
        self.picker_mode = mode;
        self.last_ui_sync_at = last_ui_at;
        self.ui_sync_cooldown_until = cooldown;
        self.last_ui_synced_rgb = last_synced;
        self.pending_ui_sync = pending;
        if ui_ok_this_time {
            self.ui_sync_missing_logged = false;
        } else if ui_warn.is_some() {
            self.ui_sync_missing_logged = missing_logged;
        }
        if let Some(msg) = ui_note {
            self.log(msg);
        }
        if let Some(msg) = ui_warn {
            self.log(msg);
        }
        let verified = after.fg.r == next[2] && after.fg.g == next[1] && after.fg.b == next[0] && after.bg.r == next[6] && after.bg.g == next[5] && after.bg.b == next[4] && after.fg.transparent == (next[3] == 0);
        let _ = (repainted, missing_logged);
        Ok((after, verified))
    }

    pub fn record_test(&mut self, params: &Value) -> Result<Value, String> {
        let Some(info) = self.detect_installed() else {
            return Err("本机未发现 sai2.exe，无法记录测试".into());
        };
        let b = |k: &str| params.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        let identified = b("identified");
        let structure_validated = b("structureValidated");
        let read_ok = b("readOk");
        let write_ok = b("writeOk");
        let ui_refresh_ok = b("uiRefreshOk");
        let notes = params.get("notes").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let date = params
            .get("date")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string());
        let all_ok = identified && structure_validated && read_ok && write_ok;
        let entry = Sai2VersionEntry {
            version: if !info.product_version.is_empty() { info.product_version.clone() } else { info.version.clone() },
            exe_sha256: info.file_sha256.clone(),
            text_sha256: info.text_sha256.clone(),
            text_fnv1a64: info.text_fnv1a64.clone(),
            arch: info.arch.clone(),
            identified,
            structure_validated,
            read_ok,
            write_ok,
            ui_refresh_ok,
            verified: all_ok,
            verified_at: Some(date),
            notes,
            exe_path: info.path.clone(),
            test_env: params
                .get("testEnv")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("Windows {} / {}", std::env::consts::OS, info.arch)),
        };
        let mut db = self.load_db();
        db.entries.retain(|e| e.text_fnv1a64 != entry.text_fnv1a64);
        db.entries.push(entry.clone());
        self.save_db(&db)?;
        Ok(json!({ "ok": true, "entry": entry, "note": "测试记录已保存。" }))
    }

    pub fn status(&mut self) -> Value {
        let running = winproc::find_processes(&[EXE]);
        let info = self.detect_installed();
        let db = self.load_db();
        let is_running = !running.is_empty();
        let (state, message) = if info.is_none() {
            ("not_installed", "本机未安装 SAI 2（或未在常见安装目录中发现 sai2.exe）。".to_string())
        } else if !is_running {
            // Drop a stale attach when the process went away.
            if self.mem.is_some() {
                self.drop_mem();
            }
            ("not_running", "已安装 SAI 2，但当前未运行。启动 SAI 2 后会自动连接并显示为已连接。".to_string())
        } else if self.pid.map(|p| running.iter().any(|(rp, _)| *rp == p)).unwrap_or(false) && self.mem.is_some() {
            let pid = self.pid.unwrap_or(0);
            ("connected", format!("已连接 SAI 2（pid {pid}，{}）：可写入主/副前景色并回读校验。", self.method))
        } else {
            match self.connect(None) {
                Ok(_) => {
                    let pid = self.pid.unwrap_or(0);
                    ("connected", format!("已连接 SAI 2（pid {pid}，{}）：可写入主/副前景色并回读校验。", self.method))
                }
                Err(e) => ("unsupported_version", format!("检测到 SAI 2，但暂时无法连接：{e}")),
            }
        };
        let connected = state == "connected";
        json!({
            "id": ADAPTER_ID,
            "name": "PaintTool SAI 2",
            "state": state,
            "verificationState": if connected { "verified" } else { "untested" },
            "connected": connected,
            "installed": info.is_some(),
            "running": is_running,
            "pid": self.pid,
            "pids": running.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
            "version": info.as_ref().map(|i| if i.product_version.is_empty() { i.version.clone() } else { i.product_version.clone() }),
            "exe": info,
            "compatEntry": Value::Null,
            "database": db.entries,
            "driverAvailable": true,
            "supportedFeatures": if connected { json!(["foreground", "background", "transparent", "swap", "copy-hex"]) } else { json!(["copy-hex", "clipboard"]) },
            "unsupportedReason": if connected { Value::Null } else if is_running { json!("未能定位 SAI2 颜色槽（版本特征码未命中或权限不足）") } else { Value::Null },
            "message": message,
            "capabilities": {
                "foreground": connected, "background": connected, "transparent": connected, "swap": connected,
                "multiInstance": running.len() > 1,
                "method": "内存颜色槽（.text 特征码定位，BGR + 透明度字节，写后回读校验并通知色块重绘）"
            },
            "fallback": "copy-hex",
            "diagnostics": self.diag.iter().rev().take(8).cloned().collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(r: u8, g: u8, b: u8) -> [u8; 8] {
        [b, g, r, 0xFF, 0, 0, 0, 0xFF]
    }

    #[test]
    fn decode_and_plausibility() {
        let mut d = block(0x12, 0x34, 0x56);
        d[4] = 0xAA;
        d[5] = 0xBB;
        d[6] = 0xCC;
        assert!(plausible_block(&d));
        let s = decode_block(&d);
        assert_eq!((s.fg.r, s.fg.g, s.fg.b, s.fg.transparent), (0x12, 0x34, 0x56, false));
        assert_eq!((s.bg.r, s.bg.g, s.bg.b, s.bg.transparent), (0xCC, 0xBB, 0xAA, false));
        d[3] = 0x00;
        assert!(decode_block(&d).fg.transparent);
        d[3] = 0x77;
        assert!(!plausible_block(&d));
    }

    #[test]
    fn bgr_roundtrip() {
        assert_eq!(bgr((0x11, 0x22, 0x33)), [0x33, 0x22, 0x11]);
        assert_eq!(rgb_from(&[0x33, 0x22, 0x11]), (0x11, 0x22, 0x33));
    }
}