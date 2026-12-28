// 画世界 Pro 调色面板 INI/QColor 编解码、HSV 换算与几何角点（纯计算，不访问进程/窗口）。

use std::collections::HashMap;

use super::Rgb;
pub(super) const RING_CX: f64 = 130.8;
pub(super) const RING_CY: f64 = 199.6;
pub(super) const RING_R: f64 = 105.2;
pub(super) const SQ_L: f64 = 66.4;
pub(super) const SQ_T: f64 = 136.0;
pub(super) const SQ_R: f64 = 194.4;
pub(super) const SQ_B: f64 = 264.0;
pub(super) const SQ_INSET: f64 = 1.2;
pub(super) const WRITE_TOLERANCE: u8 = 3;
pub(super) const WRITE_REFINE_ROUNDS: usize = 3;

pub(super) fn default_settings_path() -> std::path::PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        std::path::PathBuf::from(local).join("HuashijiePro").join("config").join("settings.ini")
    } else {
        std::path::PathBuf::from("settings.ini")
    }
}

/// Parse `key=#rrggbb` from an INI text. Pure (unit-tested).
pub(super) fn parse_ini_color(text: &str, key: &str) -> Option<Rgb> {
    let mut found = None;
    for line in text.lines() {
        let line = line.trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case(key) {
            found = parse_hex(v.trim());
        }
    }
    found
}

/// Replace `key=...` in an INI text while preserving every other line; appends the key if missing.
pub(super) fn update_ini_color(text: &str, key: &str, color: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
    let mut replaced = false;
    for line in &mut lines {
        if let Some((k, _)) = line.trim().split_once('=') {
            if k.trim().eq_ignore_ascii_case(key) {
                *line = format!("{key}={color}");
                replaced = true;
            }
        }
    }
    if !replaced {
        lines.push(format!("{key}={color}"));
    }
    let mut out = lines.join("\n");
    if text.ends_with('\n') || !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Parse `#rrggbb` (or `rrggbb`). Pure.
pub(super) fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_start_matches('#').trim_matches('"');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Rgb { r, g, b })
}

pub(super) fn hex_of(rgb: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b)
}

pub(super) fn parse_ini_bool(text: &str, key: &str) -> Option<bool> {
    text.lines().find_map(|line| {
        let (k, v) = line.trim().split_once('=')?;
        if k.trim().eq_ignore_ascii_case(key) {
            match v.trim().to_ascii_lowercase().as_str() {
                "true" | "1" => Some(true),
                "false" | "0" => Some(false),
                _ => None,
            }
        } else {
            None
        }
    })
}

/// QColor (Qt6 compact 16-bit RGBA) bytes for an opaque colour.
pub(super) fn qcolor16_pattern(rgb: Rgb) -> [u8; 8] {
    [0xff, 0xff, rgb.r, rgb.r, rgb.g, rgb.g, rgb.b, rgb.b]
}

/// Decode an opaque QColor (Qt6 16-bit RGBA: `aa aa rr rr gg gg bb bb`).
pub(super) fn decode_qcolor16(d: &[u8]) -> Option<Rgb> {
    if d.len() < 8 || d[0] != 0xff || d[1] != 0xff {
        return None;
    }
    // Each channel is stored as a little-endian u16. For 8-bit colours both bytes are equal;
    // for colours picked from the 16-bit colour wheel the low byte is fractional, so always
    // take the high byte (equivalent to the rounded 8-bit channel).
    let r = u16::from_le_bytes([d[2], d[3]]) >> 8;
    let g = u16::from_le_bytes([d[4], d[5]]) >> 8;
    let b = u16::from_le_bytes([d[6], d[7]]) >> 8;
    Some(Rgb { r: r as u8, g: g as u8, b: b as u8 })
}

/// Convert RGB (0..255) to HSV with H in degrees [0,360), S/V in [0,1].
pub(super) fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let mut h = if d.abs() < 1e-9 {
        0.0
    } else if (max - rf).abs() < 1e-9 {
        60.0 * (((gf - bf) / d) % 6.0)
    } else if (max - gf).abs() < 1e-9 {
        60.0 * ((bf - rf) / d + 2.0)
    } else {
        60.0 * ((rf - gf) / d + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    let s = if max.abs() < 1e-9 { 0.0 } else { d / max };
    (h, s, max)
}

/// Convert HSV (H in degrees, S/V in [0,1]) to RGB (0..255).
pub(super) fn hsv_to_rgb(h: f64, s: f64, v: f64) -> Rgb {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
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
    let conv = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Rgb { r: conv(r1), g: conv(g1), b: conv(b1) }
}

pub(super) fn channel_diff(a: Rgb, b: Rgb) -> u8 {
    (a.r as i16 - b.r as i16).unsigned_abs().max((a.g as i16 - b.g as i16).unsigned_abs()).max((a.b as i16 - b.b as i16).unsigned_abs()) as u8
}

pub(super) fn hue_delta(target: f64, actual: f64) -> f64 {
    let mut d = (target - actual) % 360.0;
    if d > 180.0 {
        d -= 360.0;
    }
    if d < -180.0 {
        d += 360.0;
    }
    d
}

/// Pick the most plausible new foreground colour from the tracked candidate copies.
///
/// `last` is the previously known foreground colour.  Copies that changed away from
/// `last` are grouped by new colour; the largest group wins (the active copies are
/// duplicated across the colour wheel / square / swatches).  Returns `(new_colour,
/// addresses_holding_it)`.  When candidates are numerous, a single changed address is
/// treated as noise; after narrowing (≤ 8 candidates) a single change is accepted.
pub(super) fn pick_external_color(last: Rgb, values: &[(usize, Rgb)]) -> Option<(Rgb, Vec<usize>)> {
    let mut groups: HashMap<(u8, u8, u8), Vec<usize>> = HashMap::new();
    for (addr, rgb) in values {
        if *rgb != last {
            groups.entry((rgb.r, rgb.g, rgb.b)).or_default().push(*addr);
        }
    }
    let (key, addrs) = groups.into_iter().max_by_key(|(k, v)| (v.len(), *k))?;
    if addrs.len() < 2 && values.len() > 8 {
        return None;
    }
    Some((Rgb { r: key.0, g: key.1, b: key.2 }, addrs))
}

/// Choose the new foreground colour among addresses whose value actually changed.
///
/// Qt stores the same live colour in several UI objects (ring marker, square marker,
/// current swatch, ...) with slightly different 16-bit rounding, so the changed values
/// are clustered with a ±2 channel tolerance instead of requiring an exact RGB match.
/// Returns the representative colour (the most frequent exact RGB in the largest cluster)
/// and the `(address, value)` pairs belonging to that cluster.
pub(super) fn pick_changed_cluster(changed: &[(usize, Rgb)]) -> Option<(Rgb, Vec<(usize, Rgb)>)> {
    if changed.is_empty() {
        return None;
    }
    let mut clusters: Vec<(Rgb, Vec<(usize, Rgb)>)> = Vec::new();
    for &(addr, rgb) in changed {
        if let Some(cl) = clusters.iter_mut().find(|(rep, _)| channel_diff(*rep, rgb) <= WRITE_TOLERANCE) {
            cl.1.push((addr, rgb));
        } else {
            clusters.push((rgb, vec![(addr, rgb)]));
        }
    }
    // Largest cluster wins; tie-break deterministically by representative colour.
    clusters.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| (a.0.r, a.0.g, a.0.b).cmp(&(b.0.r, b.0.g, b.0.b))));
    let (_, items) = clusters.into_iter().next()?;
    let mut best = items[0].1;
    let mut best_count = 0usize;
    for &(_, c) in &items {
        let count = items.iter().filter(|(_, x)| *x == c).count();
        if count > best_count || (count == best_count && (c.r, c.g, c.b) > (best.r, best.g, best.b)) {
            best_count = count;
            best = c;
        }
    }
    let kept: Vec<(usize, Rgb)> = items
        .into_iter()
        .filter(|(_, c)| channel_diff(*c, best) <= WRITE_TOLERANCE)
        .collect();
    Some((best, kept))
}

/// Screen-space target coordinates for a colour on 画世界 Pro's pinned colour panel.
/// Returns `(ring_x, ring_y, square_x, square_y)` in client logical pixels.
pub(super) fn panel_points(h: f64, s: f64, v: f64) -> (f64, f64, f64, f64) {
    // Hue ring: red at left (screen angle 180°), hue increases clockwise on screen.
    let theta = (h + 180.0).to_radians();
    let rx = RING_CX + RING_R * theta.cos();
    let ry = RING_CY + RING_R * theta.sin();
    // Inner square: X = saturation (left 0 → right 1), Y = value (top 1 → bottom 0).
    // Stay 1.5 px inside the drawn borders so s=0 / s=1 / v=0 / v=1 still land on the gradient.
    let sx = SQ_L + SQ_INSET + s.clamp(0.0, 1.0) * ((SQ_R - SQ_L) - SQ_INSET * 2.0);
    let sy = SQ_T + SQ_INSET + (1.0 - v.clamp(0.0, 1.0)) * ((SQ_B - SQ_T) - SQ_INSET * 2.0);
    (rx, ry, sx, sy)
}

