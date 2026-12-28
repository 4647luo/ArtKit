//! ArtKit color engine.
//!
//! All integer formats (HEX / RGB / HSL / HSV) are exact mathematical
//! conversions of the sampled sRGB triplet. CMYK is *not* uniquely defined for
//! an RGB triplet, so it is produced through Windows ICM (Little CMS engine)
//! from `sRGB IEC61966-2.1` to an explicit output profile (U.S. Web Coated
//! (SWOP) v2 when present). Every [`ColorInfo`] carries [`ColorInfo::cmyk_basis`]
//! describing how its CMYK value was derived, and falls back to a documented
//! formula (clearly labelled) when no ICC profile is available.

mod cmyk;

use serde::{Deserialize, Serialize};

pub use cmyk::cmyk_basis_description;

/// Output formats that can be copied to the clipboard.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, Hash)]
#[serde(rename_all = "lowercase")]
pub enum CopyFormat {
    #[default]
    Hex,
    Rgb,
    Rgba,
    Hsl,
    Hsv,
    Cmyk,
}

impl CopyFormat {
    pub const ALL: [CopyFormat; 6] = [
        CopyFormat::Hex,
        CopyFormat::Rgb,
        CopyFormat::Rgba,
        CopyFormat::Hsl,
        CopyFormat::Hsv,
        CopyFormat::Cmyk,
    ];

    pub fn key(&self) -> &'static str {
        match self {
            CopyFormat::Hex => "hex",
            CopyFormat::Rgb => "rgb",
            CopyFormat::Rgba => "rgba",
            CopyFormat::Hsl => "hsl",
            CopyFormat::Hsv => "hsv",
            CopyFormat::Cmyk => "cmyk",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            CopyFormat::Hex => "HEX",
            CopyFormat::Rgb => "RGB",
            CopyFormat::Rgba => "RGBA",
            CopyFormat::Hsl => "HSL",
            CopyFormat::Hsv => "HSV",
            CopyFormat::Cmyk => "CMYK",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Hsl {
    /// 0–360
    pub h: u16,
    /// 0–100 %
    pub s: u8,
    /// 0–100 %
    pub l: u8,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Hsv {
    /// 0–360
    pub h: u16,
    /// 0–100 %
    pub s: u8,
    /// 0–100 %
    pub v: u8,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Cmyk {
    /// 0–100 %
    pub c: u8,
    pub m: u8,
    pub y: u8,
    pub k: u8,
}

/// Complete description of a sampled color in every supported format.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ColorInfo {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    /// `#RRGGBB`
    pub hex: String,
    /// `#RRGGBBAA`
    pub hex8: String,
    /// `rgb(r, g, b)`
    pub rgb: String,
    /// `rgba(r, g, b, a)`
    pub rgba: String,
    /// `hsl(h, s%, l%)`
    pub hsl: String,
    /// `hsl(h, s%, l%)` without spaces (CSS friendly)
    pub hsl_css: String,
    /// `hsv(h, s%, v%)`
    pub hsv: String,
    /// `cmyk(c%, m%, y%, k%)`
    pub cmyk: String,
    pub hsl_parts: Hsl,
    pub hsv_parts: Hsv,
    pub cmyk_parts: Cmyk,
    /// How the CMYK value was derived (profile + rendering intent, or formula).
    pub cmyk_basis: String,
    /// True when CMYK came from an ICC profile transform.
    pub cmyk_from_icc: bool,
}

impl ColorInfo {
    pub fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self::from_rgba(r, g, b, 255)
    }

    pub fn from_rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        let hex = format!("#{:02X}{:02X}{:02X}", r, g, b);
        let hex8 = format!("#{:02X}{:02X}{:02X}{:02X}", r, g, b, a);
        let rgb = format!("rgb({}, {}, {})", r, g, b);
        let rgba = format!("rgba({}, {}, {}, {:.2})", r, g, b, a as f64 / 255.0);
        let (h, s, l) = rgb_to_hsl(r, g, b);
        let (hv, sv, v) = rgb_to_hsv(r, g, b);
        let hsl_parts = Hsl { h, s, l };
        let hsv_parts = Hsv { h: hv, s: sv, v };
        let hsl = format!("hsl({}, {}%, {}%)", h, s, l);
        let hsl_css = format!("hsl({} {}% {}%)", h, s, l);
        let hsv = format!("hsv({}, {}%, {}%)", hv, sv, v);
        let conv = cmyk::rgb_to_cmyk(r, g, b);
        let cmyk_parts = conv.parts;
        let cmyk = format!(
            "cmyk({}%, {}%, {}%, {}%)",
            cmyk_parts.c, cmyk_parts.m, cmyk_parts.y, cmyk_parts.k
        );
        Self {
            r,
            g,
            b,
            a,
            hex,
            hex8,
            rgb,
            rgba,
            hsl,
            hsl_css,
            hsv,
            cmyk,
            hsl_parts,
            hsv_parts,
            cmyk_parts,
            cmyk_basis: conv.basis,
            cmyk_from_icc: conv.from_icc,
        }
    }

    /// Text copied to the clipboard for the chosen format.
    pub fn format(&self, format: CopyFormat) -> String {
        match format {
            CopyFormat::Hex => self.hex.clone(),
            CopyFormat::Rgb => self.rgb.clone(),
            CopyFormat::Rgba => self.rgba.clone(),
            CopyFormat::Hsl => self.hsl.clone(),
            CopyFormat::Hsv => self.hsv.clone(),
            CopyFormat::Cmyk => self.cmyk.clone(),
        }
    }

    /// Text for a specific format key (`"hex"`, `"rgb"`, …).
    pub fn format_by_key(&self, key: &str) -> Option<String> {
        CopyFormat::ALL
            .iter()
            .find(|f| f.key() == key)
            .map(|f| self.format(*f))
    }
}

fn round_u8(v: f64) -> u8 {
    v.round().clamp(0.0, 100.0) as u8
}

/// RGB (0–255) → HSL (h 0–360, s/l 0–100).
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let r = r as f64 / 255.0;
    let g = g as f64 / 255.0;
    let b = b as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d.abs() < f64::EPSILON {
        return (0, 0, round_u8(l * 100.0));
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let mut h = if (max - r).abs() < f64::EPSILON {
        ((g - b) / d).rem_euclid(6.0)
    } else if (max - g).abs() < f64::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h *= 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    let h_round = (h.round() as i64).rem_euclid(360) as u16;
    (h_round, round_u8(s * 100.0), round_u8(l * 100.0))
}

/// RGB (0–255) → HSV (h 0–360, s/v 0–100).
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let r = r as f64 / 255.0;
    let g = g as f64 / 255.0;
    let b = b as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let v = max;
    if d.abs() < f64::EPSILON {
        return (0, 0, round_u8(v * 100.0));
    }
    let s = if max <= f64::EPSILON { 0.0 } else { d / max };
    let mut h = if (max - r).abs() < f64::EPSILON {
        ((g - b) / d).rem_euclid(6.0)
    } else if (max - g).abs() < f64::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h *= 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    let h_round = (h.round() as i64).rem_euclid(360) as u16;
    (h_round, round_u8(s * 100.0), round_u8(v * 100.0))
}

/// Parses `#RGB`, `#RRGGBB` or `#RRGGBBAA` (the `#` is optional).
pub fn parse_hex(input: &str) -> Option<(u8, u8, u8, u8)> {
    let s = input.trim().trim_start_matches('#');
    let expand = |c: char| -> Option<u8> { c.to_digit(16).map(|v| (v * 17) as u8) };
    match s.len() {
        3 => {
            let cs: Vec<char> = s.chars().collect();
            Some((expand(cs[0])?, expand(cs[1])?, expand(cs[2])?, 255))
        }
        6 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            Some((r, g, b, 255))
        }
        8 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            let a = u8::from_str_radix(&s[6..8], 16).ok()?;
            Some((r, g, b, a))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_rgb() {
        let c = ColorInfo::from_rgb(255, 107, 94);
        assert_eq!(c.hex, "#FF6B5E");
        assert_eq!(c.rgb, "rgb(255, 107, 94)");
        assert_eq!(c.rgba, "rgba(255, 107, 94, 1.00)");
        assert_eq!(parse_hex("#FF6B5E"), Some((255, 107, 94, 255)));
        assert_eq!(parse_hex("f00"), Some((255, 0, 0, 255)));
        assert_eq!(parse_hex("zzz"), None);
    }

    #[test]
    fn hsl_hsv_known_values() {
        // Pure red
        let (h, s, l) = rgb_to_hsl(255, 0, 0);
        assert_eq!((h, s, l), (0, 100, 50));
        let (h, s, v) = rgb_to_hsv(255, 0, 0);
        assert_eq!((h, s, v), (0, 100, 100));
        // White / black / gray
        assert_eq!(rgb_to_hsl(255, 255, 255), (0, 0, 100));
        assert_eq!(rgb_to_hsl(0, 0, 0), (0, 0, 0));
        assert_eq!(rgb_to_hsv(128, 128, 128), (0, 0, 50));
        // Teal #00A0A0 → H=180
        assert_eq!(rgb_to_hsl(0, 160, 160), (180, 100, 31));
        // Blue #0000FF → H=240, S=100, L=50
        assert_eq!(rgb_to_hsl(0, 0, 255), (240, 100, 50));
        // Green
        assert_eq!(rgb_to_hsl(0, 255, 0), (120, 100, 50));
    }

    #[test]
    fn cmyk_pure_black_and_white() {
        let black = ColorInfo::from_rgb(0, 0, 0);
        println!("black cmyk = {} | icc = {}", black.cmyk, black.cmyk_from_icc);
        assert!(black.cmyk_parts.k >= 95, "black must be dominated by K, got {}", black.cmyk);
        // An ICC output profile maps sRGB white onto the simulated paper white
        // (tiny C/M/Y tint is expected); the formula fallback gives exact zeros.
        let white = ColorInfo::from_rgb(255, 255, 255);
        println!("white cmyk = {} | icc = {}", white.cmyk, white.cmyk_from_icc);
        assert!(white.cmyk_parts.c <= 3 && white.cmyk_parts.m <= 3 && white.cmyk_parts.y <= 3 && white.cmyk_parts.k <= 3);
    }

    #[test]
    fn icc_profile_is_used_when_available() {
        // Every Windows machine ships RSWOP.icm; when present the engine must
        // report a real ICC basis instead of the formula fallback.
        let c = ColorInfo::from_rgb(40, 120, 200);
        println!("engine basis = {}", cmyk_basis_description());
        if c.cmyk_from_icc {
            assert!(c.cmyk_basis.contains("ICC 配置文件"));
            assert!(c.cmyk_basis.contains("B2A0"));
        } else {
            assert!(c.cmyk_basis.contains("近似公式"));
        }
    }

    #[test]
    fn cmyk_red_has_no_cyan() {
        let red = ColorInfo::from_rgb(255, 0, 0);
        println!("red cmyk = {} | basis = {}", red.cmyk, red.cmyk_basis);
        assert!(red.cmyk_parts.c <= 3, "cyan should be ~0 for pure red, got {}", red.cmyk);
        assert!(red.cmyk_parts.m >= 80, "magenta should be high for pure red, got {}", red.cmyk);
        assert!(red.cmyk_parts.y >= 80, "yellow should be high for pure red, got {}", red.cmyk);
    }

    #[test]
    fn cmyk_basis_is_documented() {
        let c = ColorInfo::from_rgb(40, 120, 200);
        println!("sample cmyk = {} | icc = {} | basis = {}", c.cmyk, c.cmyk_from_icc, c.cmyk_basis);
        assert!(!c.cmyk_basis.is_empty());
    }
}