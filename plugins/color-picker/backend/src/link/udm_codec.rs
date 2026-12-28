// 优动漫调色槽位颜色编解码与字节校验（纯函数，不访问进程/窗口）。

use super::{
    read_u32, UdmLayout, ACTIVE_INDEX_OFFSET, CMYK_OFFSET, HLS_OFFSET, HSV_OFFSET, RGB_OFFSET,
};
pub(super) fn dec_channel(raw: u32) -> u8 {
    (((raw as f64) / 4294967295.0) * 255.0).round().clamp(0.0, 255.0) as u8
}

pub(super) fn enc_channel(v: f64, max: f64) -> u32 {
    (((v.clamp(0.0, max)) / max) * 4294967295.0).round() as u32
}

pub(super) fn enc_rgb(r: u8, g: u8, b: u8) -> [u32; 3] {
    [enc_channel(r as f64, 255.0), enc_channel(g as f64, 255.0), enc_channel(b as f64, 255.0)]
}

/// Textbook CMYK conversion (K = 1 - max, chroma scaled by 1 - K), encoded as u32 ×4.
pub(super) fn rgb_to_cmyk_u32(r: u8, g: u8, b: u8) -> [u32; 4] {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let kmax = rf.max(gf).max(bf);
    let k = 1.0 - kmax;
    let (c, m, y) = if k >= 1.0 - 1e-9 {
        (0.0, 0.0, 0.0)
    } else {
        ((1.0 - rf - k) / (1.0 - k), (1.0 - gf - k) / (1.0 - k), (1.0 - bf - k) / (1.0 - k))
    };
    [enc_channel(c * 100.0, 100.0), enc_channel(m * 100.0, 100.0), enc_channel(y * 100.0, 100.0), enc_channel(k * 100.0, 100.0)]
}

pub(super) fn dec_scaled(raw: u32, max: f64) -> f64 {
    (raw as f64) / 4294967295.0 * max
}

pub(super) fn unit_to_u8(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Decode one colour struct (relative layout: RGB 3×u32, CMYK 4×u32, HSV 3×u32, HLS 3×u32)
/// into RGB. The host keeps only the space that was last edited populated; pick the first
/// populated space in RGB → CMYK → HSV → HLS order (same heuristic as common
/// `resolve_active_rgb`, re-implemented here).
pub(super) fn decode_slot_rgb(snap: &[u8], base_off: usize) -> (u8, u8, u8) {
    let word = |rel: usize| read_u32(snap, base_off + rel).unwrap_or(0);
    let any = |rels: &[usize]| rels.iter().any(|r| word(*r) != 0);
    let rgb_rels = [0usize, 4, 8];
    let cmyk_rels = [12usize, 16, 20, 24];
    let hsv_rels = [28usize, 32, 36];
    let hls_rels = [40usize, 44, 48];
    if any(&rgb_rels) {
        (dec_channel(word(0)), dec_channel(word(4)), dec_channel(word(8)))
    } else if any(&cmyk_rels) {
        cmyk_to_rgb(word(12), word(16), word(20), word(24))
    } else if any(&hsv_rels) {
        hsv_raws_to_rgb(word(28), word(32), word(36))
    } else if any(&hls_rels) {
        hls_raws_to_rgb(word(40), word(44), word(48))
    } else {
        (0, 0, 0)
    }
}

pub(super) fn cmyk_to_rgb(c: u32, m: u32, y: u32, k: u32) -> (u8, u8, u8) {
    let cf = dec_scaled(c, 100.0) / 100.0;
    let mf = dec_scaled(m, 100.0) / 100.0;
    let yf = dec_scaled(y, 100.0) / 100.0;
    let kf = dec_scaled(k, 100.0) / 100.0;
    (
        unit_to_u8((1.0 - cf) * (1.0 - kf)),
        unit_to_u8((1.0 - mf) * (1.0 - kf)),
        unit_to_u8((1.0 - yf) * (1.0 - kf)),
    )
}

pub(super) fn hsv_raws_to_rgb(h: u32, s: u32, v: u32) -> (u8, u8, u8) {
    let hf = dec_scaled(h, 360.0);
    let sf = dec_scaled(s, 100.0) / 100.0;
    let vf = dec_scaled(v, 100.0) / 100.0;
    let c = vf * sf;
    let hp = (hf / 60.0).rem_euclid(6.0);
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = vf - c;
    (unit_to_u8(r1 + m), unit_to_u8(g1 + m), unit_to_u8(b1 + m))
}

pub(super) fn hls_raws_to_rgb(h: u32, l: u32, s: u32) -> (u8, u8, u8) {
    let hf = dec_scaled(h, 360.0);
    let lf = dec_scaled(l, 100.0) / 100.0;
    let sf = dec_scaled(s, 100.0) / 100.0;
    let c = (1.0 - (2.0 * lf - 1.0).abs()) * sf;
    let hp = (hf / 60.0).rem_euclid(6.0);
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = lf - c / 2.0;
    (unit_to_u8(r1 + m), unit_to_u8(g1 + m), unit_to_u8(b1 + m))
}
pub(super) fn rgb_to_hsv_u32(r: u8, g: u8, b: u8) -> [u32; 3] {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let cmax = rf.max(gf).max(bf);
    let cmin = rf.min(gf).min(bf);
    let d = cmax - cmin;
    let mut h = if d < 1e-9 {
        0.0
    } else if cmax == rf {
        60.0 * (((gf - bf) / d) % 6.0)
    } else if cmax == gf {
        60.0 * (((bf - rf) / d) + 2.0)
    } else {
        60.0 * (((rf - gf) / d) + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    let s = if cmax < 1e-9 { 0.0 } else { d / cmax };
    [enc_channel(h, 360.0), enc_channel(s * 100.0, 100.0), enc_channel(cmax * 100.0, 100.0)]
}

pub(super) fn rgb_to_hls_u32(r: u8, g: u8, b: u8) -> [u32; 3] {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let cmax = rf.max(gf).max(bf);
    let cmin = rf.min(gf).min(bf);
    let l = (cmax + cmin) / 2.0;
    let d = cmax - cmin;
    let mut h = if d < 1e-9 {
        0.0
    } else if cmax == rf {
        60.0 * (((gf - bf) / d) % 6.0)
    } else if cmax == gf {
        60.0 * (((bf - rf) / d) + 2.0)
    } else {
        60.0 * (((rf - gf) / d) + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    let s = if d < 1e-9 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    [enc_channel(h, 360.0), enc_channel(l * 100.0, 100.0), enc_channel(s * 100.0, 100.0)]
}

// ---------- pure write/verify helpers (unit-tested, no Win32 involved) ----------

pub(super) fn slot_field_regions(layout: &UdmLayout, slot: usize) -> [(usize, usize); 4] {
    let sb = slot * layout.sub_stride;
    [
        (sb + RGB_OFFSET, 12),
        (sb + CMYK_OFFSET, 16),
        (sb + HSV_OFFSET, 12),
        (sb + HLS_OFFSET, 12),
    ]
}

pub(super) fn expected_slot_words(rgb: (u8, u8, u8)) -> [(usize, Vec<u32>); 4] {
    let (r, g, b) = rgb;
    [
        (0usize, enc_rgb(r, g, b).to_vec()),
        (CMYK_OFFSET - RGB_OFFSET, rgb_to_cmyk_u32(r, g, b).to_vec()),
        (HSV_OFFSET - RGB_OFFSET, rgb_to_hsv_u32(r, g, b).to_vec()),
        (HLS_OFFSET - RGB_OFFSET, rgb_to_hls_u32(r, g, b).to_vec()),
    ]
}

/// Read-back verification of a single colour slot: every RGB/CMYK/HSV/HLS word must
/// equal what was written, the decoded RGB must match, and the active index must be
/// what the caller expects (when given). Transparent writes expect `0xFFFFFFFF`.
pub(super) fn verify_slot_bytes(snap: &[u8], layout: &UdmLayout, slot: usize, rgb: (u8, u8, u8), transparent: bool, expect_active: Option<u32>) -> bool {
    if transparent {
        // A transparent write only touches the active-slot marker; RGB words are untouched.
        return match expect_active {
            Some(a) => read_u32(snap, ACTIVE_INDEX_OFFSET) == Some(a),
            None => true,
        };
    }
    let sb = slot * layout.sub_stride;
    let words = expected_slot_words(rgb);
    let rgb_off = RGB_OFFSET;
    for (rel, vals) in &words {
        for (i, v) in vals.iter().enumerate() {
            let off = sb + rgb_off + rel + i * 4;
            if read_u32(snap, off) != Some(*v) {
                return false;
            }
        }
    }
    if decode_slot_rgb(snap, sb + RGB_OFFSET) != rgb {
        return false;
    }
    let _ = transparent;
    if let Some(a) = expect_active {
        if read_u32(snap, ACTIVE_INDEX_OFFSET) != Some(a) {
            return false;
        }
    }
    true
}

pub(super) fn pick_process_index(procs: &[(u32, bool)], preferred: Option<u32>) -> Result<usize, String> {
    if procs.is_empty() {
        return Err("未检测到正在运行的优动漫 PAINT".into());
    }
    if let Some(pid) = preferred {
        if let Some(i) = procs.iter().position(|(p, _)| *p == pid) {
            return Ok(i);
        }
        return Err(format!("指定的优动漫 PAINT 实例（PID {pid}）已退出，请重新选择实例"));
    }
    if procs.len() == 1 {
        return Ok(0);
    }
    if let Some(i) = procs.iter().position(|(_, fg)| *fg) {
        return Ok(i);
    }
    Err("检测到多个优动漫 PAINT 实例，未自动附加；请选择目标实例（PID）".into())
}

pub(super) fn hue_dist(a: f64, b: f64) -> f64 {
    let d = (a - b).abs() % 360.0;
    d.min(360.0 - d)
}

pub(super) fn rgb_to_hsv_f(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let cmax = rf.max(gf).max(bf);
    let cmin = rf.min(gf).min(bf);
    let d = cmax - cmin;
    let mut h = if d < 1e-9 {
        0.0
    } else if cmax == rf {
        60.0 * (((gf - bf) / d) % 6.0)
    } else if cmax == gf {
        60.0 * (((bf - rf) / d) + 2.0)
    } else {
        60.0 * (((rf - gf) / d) + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    let s = if cmax < 1e-9 { 0.0 } else { d / cmax };
    (h, s, cmax)
}

pub(super) fn channel_diff(a: (u8, u8, u8), b: (u8, u8, u8)) -> i32 {
    (a.0 as i32 - b.0 as i32).abs().max((a.1 as i32 - b.1 as i32).abs()).max((a.2 as i32 - b.2 as i32).abs())
}


