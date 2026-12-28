//! CMYK conversion driven by a real ICC output profile.
//!
//! RGB → CMYK is device dependent: there is no single "correct" CMYK for an
//! RGB triplet. ArtKit therefore converts through an explicit ICC profile:
//!
//! 1. sRGB (IEC 61966-2.1) 8-bit → linear RGB → XYZ (D65)
//! 2. Bradford chromatic adaptation D65 → D50, then CIE Lab (D50)
//! 3. The **B2A0** tag (PCS Lab → device CMYK, `mft2` / lut16Type, CLUT
//!    interpolation) of the output profile `RSWOP.icm`
//!    ("U.S. Web Coated (SWOP) v2", shipped with Windows) is applied.
//!
//! Every result carries a human readable `basis` string. When the profile is
//! not present on the machine, or uses structures this pure-Rust engine does
//! not understand (e.g. `mAB`/lutAToBType or XYZ PCS), we fall back to the
//! classic GCR formula and **label it as an approximation** — the UI never
//! pretends a formula is a colorimetrically defined conversion.
//!
//! Location of the profile can be overridden with the environment variable
//! `ARTKIT_CMYK_PROFILE` (must be a CMYK output profile with an mft2 B2A0/B2A1
//! tag and Lab PCS).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::Cmyk;

pub(crate) struct CmykResult {
    pub parts: Cmyk,
    pub basis: String,
    pub from_icc: bool,
}

const FALLBACK_BASIS: &str =
    "近似公式（未找到可用的 ICC 输出配置文件，未启用 ICC；Device RGB → Device CMYK，仅供参考）";

/// Parsed ICC output profile with a Lab-PCS → CMYK `mft2` LUT.
pub struct IccCmykProfile {
    pub name: String,
    pub input_channels: usize,
    pub output_channels: usize,
    pub grid: usize,
    pub input_entries: usize,
    pub output_entries: usize,
    /// `input_channels` tables of `input_entries` normalized values (0..1).
    input_tables: Vec<Vec<f64>>,
    /// CLUT, flattened: `((i0 * grid + i1) * grid + i2) * output_channels + out`.
    clut: Vec<f64>,
    /// `output_channels` tables of `output_entries` normalized values (0..1).
    output_tables: Vec<Vec<f64>>,
}

pub fn default_profile_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("ARTKIT_CMYK_PROFILE") {
        out.push(PathBuf::from(p));
    }
    if let Some(windir) = std::env::var_os("WINDIR") {
        let dir = PathBuf::from(windir).join("System32").join("spool").join("drivers").join("color");
        for name in ["RSWOP.icm", "SWOP_TR001.icc", "CoatedFOGRA39.icc", "USWebCoatedSWOP.icc"] {
            out.push(dir.join(name));
        }
    }
    out
}

fn be_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

fn be_u16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

impl IccCmykProfile {
    pub fn load(path: &Path) -> Result<Self, String> {
        let data = std::fs::read(path).map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
        Self::parse(&data, &path.to_string_lossy())
    }

    pub fn parse(data: &[u8], name: &str) -> Result<Self, String> {
        if data.len() < 132 {
            return Err("文件过小，不是有效的 ICC 配置文件".into());
        }
        let space = &data[16..20];
        let pcs = &data[20..24];
        if space != b"CMYK" {
            return Err(format!("不是 CMYK 输出配置文件（色彩空间 {:?}）", String::from_utf8_lossy(space)));
        }
        if pcs != b"Lab " {
            return Err(format!("仅支持 Lab 连接空间（当前为 {:?}）", String::from_utf8_lossy(pcs)));
        }
        let tag_count = be_u32(data, 128).ok_or("标签表损坏")? as usize;
        let mut lut_offset = None;
        for i in 0..tag_count {
            let off = 132 + i * 12;
            let Some(sig) = data.get(off..off + 4) else { break };
            let Some(tag_off) = be_u32(data, off + 4) else { continue };
            if sig == b"B2A0" {
                lut_offset = Some(tag_off as usize);
                break;
            }
            if sig == b"B2A1" && lut_offset.is_none() {
                lut_offset = Some(tag_off as usize);
            }
        }
        let off = lut_offset.ok_or("配置文件缺少 B2A0 / B2A1 标签")?;
        let typ = data.get(off..off + 4).ok_or("LUT 偏移越界")?;
        if typ != b"mft2" {
            return Err(format!(
                "暂不支持该 LUT 类型 {:?}（仅支持 mft2 / lut16Type）",
                String::from_utf8_lossy(typ)
            ));
        }
        let input_channels = *data.get(off + 8).ok_or("LUT 头部不完整")? as usize;
        let output_channels = *data.get(off + 9).ok_or("LUT 头部不完整")? as usize;
        let grid = *data.get(off + 10).ok_or("LUT 头部不完整")? as usize;
        if input_channels != 3 || output_channels != 4 || !(2..=64).contains(&grid) {
            return Err(format!(
                "LUT 维度不受支持（输入 {input_channels}，输出 {output_channels}，网格 {grid}）"
            ));
        }
        // mft2 header: type(4) reserved(4) dims(3+1) matrix(9×4) inputEntries(2) outputEntries(2)
        let input_entries = be_u16(data, off + 48).ok_or("LUT 头部不完整")? as usize;
        let output_entries = be_u16(data, off + 50).ok_or("LUT 头部不完整")? as usize;
        if input_entries < 2 || output_entries < 2 || input_entries > 4096 || output_entries > 4096 {
            return Err("LUT 表长无效".into());
        }
        let norm = |v: u16| v as f64 / 65535.0;
        let mut pos = off + 52;

        let mut input_tables = Vec::with_capacity(input_channels);
        for _ in 0..input_channels {
            let mut table = Vec::with_capacity(input_entries);
            for _ in 0..input_entries {
                table.push(norm(be_u16(data, pos).ok_or("输入表数据不完整")?));
                pos += 2;
            }
            input_tables.push(table);
        }
        let clut_len = grid * grid * grid * output_channels;
        let mut clut = Vec::with_capacity(clut_len);
        for _ in 0..clut_len {
            clut.push(norm(be_u16(data, pos).ok_or("CLUT 数据不完整")?));
            pos += 2;
        }
        let mut output_tables = Vec::with_capacity(output_channels);
        for _ in 0..output_channels {
            let mut table = Vec::with_capacity(output_entries);
            for _ in 0..output_entries {
                table.push(norm(be_u16(data, pos).ok_or("输出表数据不完整")?));
                pos += 2;
            }
            output_tables.push(table);
        }

        Ok(Self {
            name: name.to_string(),
            input_channels,
            output_channels,
            grid,
            input_entries,
            output_entries,
            input_tables,
            clut,
            output_tables,
        })
    }

    /// Applies one 1-D lookup table with linear interpolation; `x` in 0..1.
    fn apply_table(table: &[f64], x: f64) -> f64 {
        let x = x.clamp(0.0, 1.0);
        let n = table.len();
        let pos = x * (n - 1) as f64;
        let i = pos.floor() as usize;
        if i >= n - 1 {
            return table[n - 1];
        }
        let f = pos - i as f64;
        table[i] * (1.0 - f) + table[i + 1] * f
    }

    fn clut_at(&self, i0: usize, i1: usize, i2: usize, out: usize) -> f64 {
        self.clut[((i0 * self.grid + i1) * self.grid + i2) * self.output_channels + out]
    }

    /// Normalized Lab input (L 0..1, a* 0..1, b* 0..1 in ICC v2 encoding) → CMYK 0..1.
    pub fn lab_to_cmyk(&self, lab: [f64; 3]) -> [f64; 4] {
        let g = self.grid;
        let stage0 = [
            Self::apply_table(&self.input_tables[0], lab[0]),
            Self::apply_table(&self.input_tables[1], lab[1]),
            Self::apply_table(&self.input_tables[2], lab[2]),
        ];
        let pos: Vec<f64> = stage0.iter().map(|v| v.clamp(0.0, 1.0) * (g - 1) as f64).collect();
        let mut idx = [0usize; 3];
        let mut frac = [0.0f64; 3];
        for k in 0..3 {
            let mut i = pos[k].floor() as usize;
            if i >= g - 1 {
                i = g - 2;
                frac[k] = 1.0;
            } else {
                frac[k] = pos[k] - i as f64;
            }
            idx[k] = i;
        }
        let [i0, i1, i2] = idx;
        let [f0, f1, f2] = frac;
        let mut cmyk = [0.0f64; 4];
        for (out, slot) in cmyk.iter_mut().enumerate() {
            let c000 = self.clut_at(i0, i1, i2, out);
            let c100 = self.clut_at(i0 + 1, i1, i2, out);
            let c010 = self.clut_at(i0, i1 + 1, i2, out);
            let c001 = self.clut_at(i0, i1, i2 + 1, out);
            let c110 = self.clut_at(i0 + 1, i1 + 1, i2, out);
            let c101 = self.clut_at(i0 + 1, i1, i2 + 1, out);
            let c011 = self.clut_at(i0, i1 + 1, i2 + 1, out);
            let c111 = self.clut_at(i0 + 1, i1 + 1, i2 + 1, out);
            let c00 = c000 * (1.0 - f0) + c100 * f0;
            let c10 = c010 * (1.0 - f0) + c110 * f0;
            let c01 = c001 * (1.0 - f0) + c101 * f0;
            let c11 = c011 * (1.0 - f0) + c111 * f0;
            let c0 = c00 * (1.0 - f1) + c10 * f1;
            let c1 = c01 * (1.0 - f1) + c11 * f1;
            let v = c0 * (1.0 - f2) + c1 * f2;
            *slot = Self::apply_table(&self.output_tables[out], v);
        }
        cmyk
    }
}

/// sRGB (8-bit) → CIE Lab (D50) via linear RGB, XYZ(D65) and Bradford adaptation.
pub fn srgb_to_lab_d50(r: u8, g: u8, b: u8) -> [f64; 3] {
    let lin = |v: u8| -> f64 {
        let c = v as f64 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let (rl, gl, bl) = (lin(r), lin(g), lin(b));
    // sRGB → XYZ (D65, IEC 61966-2-1)
    let x65 = 0.4124564 * rl + 0.3575761 * gl + 0.1804375 * bl;
    let y65 = 0.2126729 * rl + 0.7151522 * gl + 0.0721750 * bl;
    let z65 = 0.0193339 * rl + 0.1191920 * gl + 0.9503041 * bl;
    // Bradford chromatic adaptation D65 → D50
    let x = 1.0478112 * x65 + 0.0228866 * y65 - 0.0501270 * z65;
    let y = 0.0295424 * x65 + 0.9904844 * y65 - 0.0170491 * z65;
    let z = -0.0092345 * x65 + 0.0150436 * y65 + 0.7521316 * z65;
    // D50 reference white (ICC PCS)
    let (xn, yn, zn) = (0.9642, 1.0, 0.8249);
    let f = |t: f64| -> f64 {
        let d = 6.0 / 29.0;
        if t > d * d * d {
            t.cbrt()
        } else {
            t / (3.0 * d * d) + 4.0 / 29.0
        }
    };
    let fx = f(x / xn);
    let fy = f(y / yn);
    let fz = f(z / zn);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

struct Engine {
    profile: IccCmykProfile,
    basis: String,
}

fn engine() -> &'static Option<Engine> {
    static CELL: OnceLock<Option<Engine>> = OnceLock::new();
    CELL.get_or_init(|| {
        for cand in default_profile_candidates() {
            if !cand.is_file() {
                continue;
            }
            match IccCmykProfile::load(&cand) {
                Ok(profile) => {
                    let file_name = cand.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let label = if file_name.eq_ignore_ascii_case("RSWOP.icm") {
                        "U.S. Web Coated (SWOP) v2 [RSWOP.icm]".to_string()
                    } else {
                        file_name
                    };
                    let basis = format!(
                        "ICC 配置文件 {} 的 B2A0 标签（Lab → CMYK，{}³ CLUT）；输入 sRGB IEC61966-2.1 → D50 Lab（Bradford 色适应）",
                        label, profile.grid
                    );
                    log::info!("color-engine: CMYK 转换已启用 — {basis}");
                    return Some(Engine { profile, basis });
                }
                Err(e) => {
                    log::debug!("color-engine: 跳过 ICC 配置 {}：{e}", cand.display());
                }
            }
        }
        log::warn!("color-engine: 未找到可用的 CMYK ICC 配置文件，CMYK 将使用近似公式并明确标注");
        None
    })
}

/// Convert an sRGB triplet to CMYK.
pub(crate) fn rgb_to_cmyk(r: u8, g: u8, b: u8) -> CmykResult {
    if let Some(eng) = engine() {
        let lab = srgb_to_lab_d50(r, g, b);
        // ICC v2 Lab encoding used by lut16 input tables: L* 0..100, a*/b* -128..127.
        let lab_norm = [
            (lab[0] / 100.0).clamp(0.0, 1.0),
            ((lab[1] + 128.0) / 255.0).clamp(0.0, 1.0),
            ((lab[2] + 128.0) / 255.0).clamp(0.0, 1.0),
        ];
        let out = eng.profile.lab_to_cmyk(lab_norm);
        let pct = |v: f64| (v * 100.0).round().clamp(0.0, 100.0) as u8;
        return CmykResult {
            parts: Cmyk { c: pct(out[0]), m: pct(out[1]), y: pct(out[2]), k: pct(out[3]) },
            basis: eng.basis.clone(),
            from_icc: true,
        };
    }
    CmykResult { parts: naive_cmyk(r, g, b), basis: FALLBACK_BASIS.to_string(), from_icc: false }
}

/// Classic full-GCR formula (fallback only, clearly labelled in the UI).
fn naive_cmyk(r: u8, g: u8, b: u8) -> Cmyk {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let k = 1.0 - rf.max(gf).max(bf);
    if k >= 1.0 - f64::EPSILON {
        return Cmyk { c: 0, m: 0, y: 0, k: 100 };
    }
    let c = (1.0 - rf - k) / (1.0 - k);
    let m = (1.0 - gf - k) / (1.0 - k);
    let y = (1.0 - bf - k) / (1.0 - k);
    let pct = |v: f64| (v * 100.0).round().clamp(0.0, 100.0) as u8;
    Cmyk { c: pct(c), m: pct(m), y: pct(y), k: pct(k) }
}

/// Human readable description of the CMYK basis currently in effect.
pub fn cmyk_basis_description() -> String {
    match engine() {
        Some(e) => e.basis.clone(),
        None => FALLBACK_BASIS.to_string(),
    }
}