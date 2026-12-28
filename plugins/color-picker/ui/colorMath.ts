// 取色调色面板用到的纯数学颜色转换（sRGB / HSL / HSV / V-HSV / Lab / LCH / CMYK）。
// 没有外部依赖，方便在独立小窗与主界面复用；Lab/LCH 采用 D65 白点（屏幕近似）。

export type ColorWheelMode = "hsl" | "hsv" | "vhsv";
export type ColorModel = "rgb" | "hsl" | "hsv" | "vhsv" | "lab" | "lch" | "oklab" | "oklch" | "cmyk";

export const COLOR_WHEEL_MODES: Array<{ id: ColorWheelMode; label: string; note: string }> = [
  { id: "hsl", label: "HSL", note: "色相环 + 饱和度 × 明度" },
  { id: "hsv", label: "HSV", note: "色相环 + 饱和度 × 明度值" },
  { id: "vhsv", label: "V-HSV", note: "低明度下保持更高饱和度的 SAI 风格 V-HSV" },
];

export const COLOR_MODELS: Array<{ id: ColorModel; label: string; note: string }> = [
  { id: "rgb", label: "RGB", note: "屏幕三原色（0–255）" },
  { id: "hsl", label: "HSL", note: "H 0–360°，S / L 0–100%" },
  { id: "hsv", label: "HSV", note: "H 0–360°，S / V 0–100%" },
  { id: "vhsv", label: "V-HSV", note: "SAI 风格 V-HSV：低明度下饱和度保持更高" },
  { id: "lab", label: "LAB", note: "CIELAB · D65（L 0–100，a/b −128–127）" },
  { id: "lch", label: "LCH", note: "由 Lab 转换的柱面坐标（L 0–100，C 0–150，H 0–360°）" },
  { id: "oklab", label: "OKLAB", note: "感知均匀 OKLab（L 0–100，a/b −100–100），改明度时色相偏移更小" },
  { id: "oklch", label: "OKLCH", note: "感知均匀 OKLCH（L 0–100，C 0–40，H 0–360°），超出 sRGB 时保持色相压缩彩度" },
  { id: "cmyk", label: "CMYK", note: "屏幕近似换算（无 ICC，0–100%；并非印刷打样）" },
];

export const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
export const clamp255 = (v: number) => Math.round(clamp(v, 0, 255));
export const normHue = (h: number) => ((h % 360) + 360) % 360;

export function rgbToHex(r: number, g: number, b: number): string {
  const to = (v: number) => clamp255(v).toString(16).padStart(2, "0").toUpperCase();
  return `#${to(r)}${to(g)}${to(b)}`;
}

export function hexToRgb(hex: string): { r: number; g: number; b: number } | null {
  let h = (hex ?? "").trim().replace(/^#/, "");
  if (h.length === 3) h = h.split("").map((c) => c + c).join("");
  if (!/^[0-9a-fA-F]{6}$/.test(h)) return null;
  return {
    r: parseInt(h.slice(0, 2), 16),
    g: parseInt(h.slice(2, 4), 16),
    b: parseInt(h.slice(4, 6), 16),
  };
}

export function rgbToHsl(r: number, g: number, b: number) {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const l = (max + min) / 2;
  const d = max - min;
  let h = 0;
  let s = 0;
  if (d > 1e-9) {
    s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
    if (max === rn) h = ((gn - bn) / d + (gn < bn ? 6 : 0)) * 60;
    else if (max === gn) h = ((bn - rn) / d + 2) * 60;
    else h = ((rn - gn) / d + 4) * 60;
  }
  return { h: normHue(h), s: s * 100, l: l * 100 };
}

export function hslToRgb(h: number, s: number, l: number) {
  const hn = normHue(h) / 360;
  const sn = clamp(s, 0, 100) / 100;
  const ln = clamp(l, 0, 100) / 100;
  if (sn === 0) {
    const v = ln * 255;
    return { r: v, g: v, b: v };
  }
  const q = ln < 0.5 ? ln * (1 + sn) : ln + sn - ln * sn;
  const p = 2 * ln - q;
  const hue = (t: number) => {
    let tt = t;
    if (tt < 0) tt += 1;
    if (tt > 1) tt -= 1;
    if (tt < 1 / 6) return p + (q - p) * 6 * tt;
    if (tt < 1 / 2) return q;
    if (tt < 2 / 3) return p + (q - p) * (2 / 3 - tt) * 6;
    return p;
  };
  return {
    r: hue(hn + 1 / 3) * 255,
    g: hue(hn) * 255,
    b: hue(hn - 1 / 3) * 255,
  };
}

export function rgbToHsv(r: number, g: number, b: number) {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const d = max - min;
  let h = 0;
  if (d > 1e-9) {
    if (max === rn) h = ((gn - bn) / d + (gn < bn ? 6 : 0)) * 60;
    else if (max === gn) h = ((bn - rn) / d + 2) * 60;
    else h = ((rn - gn) / d + 4) * 60;
  }
  const s = max <= 1e-9 ? 0 : d / max;
  return { h: normHue(h), s: s * 100, v: max * 100 };
}

export function hsvToRgb(h: number, s: number, v: number) {
  const hn = normHue(h) / 60;
  const sn = clamp(s, 0, 100) / 100;
  const vn = clamp(v, 0, 100) / 100;
  const c = vn * sn;
  const x = c * (1 - Math.abs((hn % 2) - 1));
  let rp = 0;
  let gp = 0;
  let bp = 0;
  if (hn >= 0 && hn < 1) [rp, gp, bp] = [c, x, 0];
  else if (hn < 2) [rp, gp, bp] = [x, c, 0];
  else if (hn < 3) [rp, gp, bp] = [0, c, x];
  else if (hn < 4) [rp, gp, bp] = [0, x, c];
  else if (hn < 5) [rp, gp, bp] = [x, 0, c];
  else [rp, gp, bp] = [c, 0, x];
  const m = vn - c;
  return { r: (rp + m) * 255, g: (gp + m) * 255, b: (bp + m) * 255 };
}

/**
 * SAI 风格 V-HSV（参考 LanRhyme/Krita-AdvancedColorPicker 的 SAI 复刻实现）：
 * sHsv = s ^ ((v + 0.5) / 1.5)。v→1 时退化为标准 HSV，v→0 时仍保留更高的实际饱和度，
 * 让暗部颜色更清透；s=0 / s=1 时与 HSV 保持一致。
 */
const VHSV_GAMMA = (v: number) => (v + 0.5) / 1.5;

export function vhsvToRgb(h: number, s: number, v: number) {
  const vn = clamp(v, 0, 100) / 100;
  const sn = clamp(s, 0, 100) / 100;
  const sHsv = Math.pow(sn, VHSV_GAMMA(vn)) * 100;
  return hsvToRgb(h, sHsv, v);
}

export function rgbToVhsv(r: number, g: number, b: number) {
  const hsv = rgbToHsv(r, g, b);
  const vn = clamp(hsv.v, 0, 100) / 100;
  const s0 = hsv.s / 100;
  const sv = s0 <= 0 ? 0 : Math.pow(s0, 1 / VHSV_GAMMA(vn));
  return { h: hsv.h, s: sv * 100, v: hsv.v };
}

/* ------------------------------- Lab / LCH ------------------------------- */

const XN = 0.95047;
const YN = 1.0;
const ZN = 1.08883;

function srgbToLinear(c: number): number {
  const v = c / 255;
  return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
}
function linearToSrgb(c: number): number {
  const v = c <= 0.0031308 ? 12.92 * c : 1.055 * Math.pow(c, 1 / 2.4) - 0.055;
  return clamp(v * 255, 0, 255);
}
const labF = (t: number) => (t > 0.008856451679 ? Math.cbrt(t) : 7.787037037 * t + 16 / 116);
const labFInv = (t: number) => {
  const t3 = t * t * t;
  return t3 > 0.008856451679 ? t3 : (t - 16 / 116) / 7.787037037;
};

export function rgbToLab(r: number, g: number, b: number) {
  const rl = srgbToLinear(r);
  const gl = srgbToLinear(g);
  const bl = srgbToLinear(b);
  const x = (0.4124564 * rl + 0.3575761 * gl + 0.1804375 * bl) / XN;
  const y = (0.2126729 * rl + 0.7151522 * gl + 0.072175 * bl) / YN;
  const z = (0.0193339 * rl + 0.119192 * gl + 0.9503041 * bl) / ZN;
  const fx = labF(x);
  const fy = labF(y);
  const fz = labF(z);
  return { l: 116 * fy - 16, a: 500 * (fx - fy), b: 200 * (fy - fz) };
}

/** Lab → linear sRGB（不裁剪，用于判断是否在 sRGB 色域内）。 */
export function labToLinearRgb(l: number, a: number, b: number) {
  const fy = (clamp(l, 0, 100) + 16) / 116;
  const fx = fy + clamp(a, -128, 127) / 500;
  const fz = fy - clamp(b, -128, 127) / 200;
  const x = labFInv(fx) * XN;
  const y = labFInv(fy) * YN;
  const z = labFInv(fz) * ZN;
  return {
    r: 3.2404542 * x - 1.5371385 * y - 0.4985314 * z,
    g: -0.969266 * x + 1.8760108 * y + 0.041556 * z,
    b: 0.0556434 * x - 0.2040259 * y + 1.0572252 * z,
  };
}

/** Lab → sRGB，同时返回该点是否落在可显示的 sRGB 色域内（藏色盘绘制用，不压缩色域）。 */
export function labToRgbGamut(l: number, a: number, b: number) {
  const lin = labToLinearRgb(l, a, b);
  const inGamut = lin.r >= -1e-4 && lin.r <= 1.0001 && lin.g >= -1e-4 && lin.g <= 1.0001 && lin.b >= -1e-4 && lin.b <= 1.0001;
  return {
    r: linearToSrgb(clamp(lin.r, 0, 1)),
    g: linearToSrgb(clamp(lin.g, 0, 1)),
    b: linearToSrgb(clamp(lin.b, 0, 1)),
    inGamut,
  };
}

/** 固定 L*，把任意 (a,b) 吸附到同明度下 sRGB 色域内最近的颜色（保持色相，逐步降低彩度）。 */
export function nearestInGamutLab(l: number, a: number, b: number) {
  const direct = labToRgbGamut(l, a, b);
  if (direct.inGamut) return { l, a, b, r: direct.r, g: direct.g, blue: direct.b };
  const c = Math.hypot(a, b);
  if (c < 1e-6) return { l, a: 0, b: 0, r: direct.r, g: direct.g, blue: direct.b };
  const ang = Math.atan2(b, a);
  let lo = 0;
  let hi = c;
  for (let i = 0; i < 14; i++) {
    const mid = (lo + hi) / 2;
    const g = labToRgbGamut(l, Math.cos(ang) * mid, Math.sin(ang) * mid);
    if (g.inGamut) lo = mid;
    else hi = mid;
  }
  const aa = Math.cos(ang) * lo;
  const bb = Math.sin(ang) * lo;
  const g = labToRgbGamut(l, aa, bb);
  return { l, a: aa, b: bb, r: g.r, g: g.g, blue: g.b };
}

const LAB_JND = 1.5;

function labToSrgbClamped(ll: number, aa: number, bb: number) {
  const lin = labToLinearRgb(ll, aa, bb);
  return { r: linearToSrgb(clamp(lin.r, 0, 1)), g: linearToSrgb(clamp(lin.g, 0, 1)), b: linearToSrgb(clamp(lin.b, 0, 1)) };
}

/** 裁剪后的 sRGB 与 CIELAB 候选色的 ΔE76 距离。 */
function labClipDelta(ll: number, aa: number, bb: number): number {
  const lin = labToLinearRgb(ll, aa, bb);
  const back = rgbToLab(
    linearToSrgb(clamp(lin.r, 0, 1)),
    linearToSrgb(clamp(lin.g, 0, 1)),
    linearToSrgb(clamp(lin.b, 0, 1)),
  );
  return Math.sqrt((back.l - ll) ** 2 + (back.a - aa) ** 2 + (back.b - bb) ** 2);
}

/** Lab → sRGB；超出色域时先判断直接裁剪的 ΔE76，轻微越界直接裁剪，避免色域边缘（如纯黄、纯蓝）因二分不稳定而大幅偏色；
 *  明显越界时保持 L* 与色相、二分压缩彩度。 */
export function labToRgb(l: number, a: number, b: number) {
  const ll = clamp(l, 0, 100);
  const aa = clamp(a, -128, 127);
  const bb = clamp(b, -128, 127);
  const lin = labToLinearRgb(ll, aa, bb);
  const inGamut = lin.r >= -1e-5 && lin.r <= 1.00001 && lin.g >= -1e-5 && lin.g <= 1.00001 && lin.b >= -1e-5 && lin.b <= 1.00001;
  if (inGamut) {
    return { r: linearToSrgb(clamp(lin.r, 0, 1)), g: linearToSrgb(clamp(lin.g, 0, 1)), b: linearToSrgb(clamp(lin.b, 0, 1)) };
  }
  if (labClipDelta(ll, aa, bb) < LAB_JND) return labToSrgbClamped(ll, aa, bb);
  const chroma = Math.hypot(aa, bb);
  if (chroma < 1e-6) {
    const v = linearToSrgb(clamp(ll / 100, 0, 1));
    return { r: v, g: v, b: v };
  }
  const ang = Math.atan2(bb, aa);
  let lo = 0;
  let hi = chroma;
  for (let i = 0; i < 18; i++) {
    const mid = (lo + hi) / 2;
    const ca = Math.cos(ang) * mid;
    const cb = Math.sin(ang) * mid;
    if (labClipDelta(ll, ca, cb) < LAB_JND) lo = mid;
    else hi = mid;
  }
  return labToSrgbClamped(ll, Math.cos(ang) * lo, Math.sin(ang) * lo);
}

export function labToLch(l: number, a: number, b: number) {
  const c = Math.sqrt(a * a + b * b);
  let h = (Math.atan2(b, a) * 180) / Math.PI;
  if (h < 0) h += 360;
  return { l, c, h: normHue(h) };
}

export function lchToLab(l: number, c: number, h: number) {
  const rad = (normHue(h) * Math.PI) / 180;
  return { l, a: Math.cos(rad) * Math.max(0, c), b: Math.sin(rad) * Math.max(0, c) };
}

/** LCH → sRGB：保持 L* 与色相，越界时交由 Lab 的色域映射压缩彩度。 */
export function lchToRgb(l: number, c: number, h: number) {
  const ll = clamp(l, 0, 100);
  const cc = Math.max(0, c);
  const rad = (normHue(h) * Math.PI) / 180;
  return labToRgb(ll, Math.cos(rad) * cc, Math.sin(rad) * cc);
}

/* ------------------------------ OKLab / OKLCH ----------------------------- */
// Björn Ottosson 的 OKLab（与 culori / color.js 等现代配色库同一套矩阵），
// 感知均匀度优于 CIELAB，适合直接在明度 / 彩度上做渐变与配色。
// 对外数值统一放大 100：L 0–100，a/b −100–100，C 0–40。

function linearToOklab(rl: number, gl: number, bl: number) {
  const l = 0.4122214708 * rl + 0.5363325363 * gl + 0.0514459929 * bl;
  const m = 0.2119034982 * rl + 0.6806995451 * gl + 0.1073969566 * bl;
  const s = 0.0883024619 * rl + 0.2817188376 * gl + 0.6299787005 * bl;
  const l_ = Math.cbrt(l);
  const m_ = Math.cbrt(m);
  const s_ = Math.cbrt(s);
  return {
    L: 0.2104542553 * l_ + 0.793617785 * m_ - 0.0040720468 * s_,
    a: 1.9779984951 * l_ - 2.428592205 * m_ + 0.4505937099 * s_,
    b: 0.0259040371 * l_ + 0.7827717662 * m_ - 0.808675766 * s_,
  };
}

function oklabToLinear(L: number, a: number, b: number) {
  const l_ = L + 0.3963377774 * a + 0.2158037573 * b;
  const m_ = L - 0.1055613458 * a - 0.0638541728 * b;
  const s_ = L - 0.0894841775 * a - 1.291485548 * b;
  const l = l_ * l_ * l_;
  const m = m_ * m_ * m_;
  const s = s_ * s_ * s_;
  return {
    r: 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    g: -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    b: -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  };
}

export function rgbToOklab(r: number, g: number, b: number) {
  const c = linearToOklab(srgbToLinear(r), srgbToLinear(g), srgbToLinear(b));
  return { l: clamp(c.L * 100, 0, 100), a: c.a * 100, b: c.b * 100 };
}

/** OKLab → sRGB，同时返回该点是否落在可显示的 sRGB 色域内（藏色盘绘制用，不做色域压缩）。 */
export function oklabToRgbGamut(l: number, a: number, b: number) {
  const L = clamp(l, 0, 100) / 100;
  const aa = clamp(a, -128, 128) / 100;
  const bb = clamp(b, -128, 128) / 100;
  const lin = oklabToLinear(L, aa, bb);
  const inGamut = lin.r >= -1e-4 && lin.r <= 1.0001 && lin.g >= -1e-4 && lin.g <= 1.0001 && lin.b >= -1e-4 && lin.b <= 1.0001;
  return {
    r: linearToSrgb(clamp(lin.r, 0, 1)),
    g: linearToSrgb(clamp(lin.g, 0, 1)),
    b: linearToSrgb(clamp(lin.b, 0, 1)),
    inGamut,
  };
}

/** OKLCH → sRGB 原始色域判定（L 0–100，C 0–40，H 0–360°）。 */
export function oklchToRgbGamut(l: number, c: number, h: number) {
  const rad = (normHue(h) * Math.PI) / 180;
  const chroma = Math.max(0, c);
  return oklabToRgbGamut(l, Math.cos(rad) * chroma, Math.sin(rad) * chroma);
}

const OK_JND = 0.02;

function oklabToSrgbClamped(L: number, aa: number, bb: number) {
  const lin = oklabToLinear(L, aa, bb);
  return { r: linearToSrgb(clamp(lin.r, 0, 1)), g: linearToSrgb(clamp(lin.g, 0, 1)), b: linearToSrgb(clamp(lin.b, 0, 1)) };
}

/** 裁剪后的 sRGB 与 OKLab 候选色之间的感知距离（CSS Color 4 的 deltaEOK）。 */
function oklabClipDelta(L: number, aa: number, bb: number): number {
  const lin = oklabToLinear(L, aa, bb);
  const cr = clamp(lin.r, 0, 1);
  const cg = clamp(lin.g, 0, 1);
  const cb = clamp(lin.b, 0, 1);
  const got = linearToOklab(cr, cg, cb);
  return Math.sqrt((got.L - L) ** 2 + (got.a - aa) ** 2 + (got.b - bb) ** 2);
}

/** OKLab → sRGB；超出 sRGB 时按 CSS Color 4 的 OKLCH 色域映射思路：
 *  先用「裁剪到色域后的 deltaEOK」判断轻微越界（避免为了压回一丁点越界而整体大幅降饱和），
 *  误差明显时再二分压缩彩度；二分条件同样使用裁剪后误差，避免 sRGB 色域在 OKLab 中
 *  非凸导致在蓝/红/绿纯色边缘出现跳变（旧算法在这些位置会把纯蓝变成偏青的颜色）。 */
export function oklabToRgb(l: number, a: number, b: number) {
  const L = clamp(l, 0, 100) / 100;
  const aa = clamp(a, -128, 128) / 100;
  const bb = clamp(b, -128, 128) / 100;
  const lin = oklabToLinear(L, aa, bb);
  const inGamut = lin.r >= -1e-5 && lin.r <= 1.00001 && lin.g >= -1e-5 && lin.g <= 1.00001 && lin.b >= -1e-5 && lin.b <= 1.00001;
  if (inGamut) {
    return { r: linearToSrgb(clamp(lin.r, 0, 1)), g: linearToSrgb(clamp(lin.g, 0, 1)), b: linearToSrgb(clamp(lin.b, 0, 1)) };
  }
  // 轻微越界：直接裁剪到 sRGB，感知误差小于 JND，颜色与色相最接近原值。
  if (oklabClipDelta(L, aa, bb) < OK_JND) {
    return oklabToSrgbClamped(L, aa, bb);
  }
  const chroma = Math.hypot(aa, bb);
  if (chroma < 1e-6) {
    const v = linearToSrgb(clamp(L, 0, 1));
    return { r: v, g: v, b: v };
  }
  const ang = Math.atan2(bb, aa);
  let lo = 0;
  let hi = chroma;
  for (let i = 0; i < 18; i++) {
    const mid = (lo + hi) / 2;
    const ca = Math.cos(ang) * mid;
    const cb = Math.sin(ang) * mid;
    // 与 CSS Color 4 参考算法一致：judge clipped candidate instead of raw candidate,
    // so a ray that temporarily dips outside the non-convex OKLab sRGB hull can still reach the true gamut cusp.
    if (oklabClipDelta(L, ca, cb) < OK_JND) lo = mid;
    else hi = mid;
  }
  return oklabToSrgbClamped(L, Math.cos(ang) * lo, Math.sin(ang) * lo);
}

export function rgbToOklch(r: number, g: number, b: number) {
  const lab = rgbToOklab(r, g, b);
  const c = Math.hypot(lab.a, lab.b);
  const h = normHue((Math.atan2(lab.b, lab.a) * 180) / Math.PI);
  return { l: lab.l, c, h };
}

export function oklchToRgb(l: number, c: number, h: number) {
  const rad = (normHue(h) * Math.PI) / 180;
  const chroma = Math.max(0, c);
  return oklabToRgb(l, Math.cos(rad) * chroma, Math.sin(rad) * chroma);
}

/* --------------------------------- CMYK ---------------------------------- */

export function rgbToCmyk(r: number, g: number, b: number) {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const k = 1 - Math.max(rn, gn, bn);
  if (k >= 1 - 1e-9) return { c: 0, m: 0, y: 0, k: 100 };
  return {
    c: ((1 - rn - k) / (1 - k)) * 100,
    m: ((1 - gn - k) / (1 - k)) * 100,
    y: ((1 - bn - k) / (1 - k)) * 100,
    k: k * 100,
  };
}

export function cmykToRgb(c: number, m: number, y: number, k: number) {
  const cn = clamp(c, 0, 100) / 100;
  const mn = clamp(m, 0, 100) / 100;
  const yn = clamp(y, 0, 100) / 100;
  const kn = clamp(k, 0, 100) / 100;
  return {
    r: 255 * (1 - cn) * (1 - kn),
    g: 255 * (1 - mn) * (1 - kn),
    b: 255 * (1 - yn) * (1 - kn),
  };
}

/* ------------------------- 通用：按模型换算 ------------------------- */

export function rgbToModel(rgb: { r: number; g: number; b: number }, model: ColorModel): number[] {
  switch (model) {
    case "rgb":
      return [rgb.r, rgb.g, rgb.b];
    case "hsl": {
      const c = rgbToHsl(rgb.r, rgb.g, rgb.b);
      return [c.h, c.s, c.l];
    }
    case "hsv": {
      const c = rgbToHsv(rgb.r, rgb.g, rgb.b);
      return [c.h, c.s, c.v];
    }
    case "vhsv": {
      const c = rgbToVhsv(rgb.r, rgb.g, rgb.b);
      return [c.h, c.s, c.v];
    }
    case "lab": {
      const c = rgbToLab(rgb.r, rgb.g, rgb.b);
      return [c.l, c.a, c.b];
    }
    case "lch": {
      const c = rgbToLab(rgb.r, rgb.g, rgb.b);
      const lch = labToLch(c.l, c.a, c.b);
      return [lch.l, lch.c, lch.h];
    }
    case "oklab": {
      const c = rgbToOklab(rgb.r, rgb.g, rgb.b);
      return [c.l, c.a, c.b];
    }
    case "oklch": {
      const c = rgbToOklch(rgb.r, rgb.g, rgb.b);
      return [c.l, c.c, c.h];
    }
    case "cmyk": {
      const c = rgbToCmyk(rgb.r, rgb.g, rgb.b);
      return [c.c, c.m, c.y, c.k];
    }
  }
}

export function modelToRgb(vals: number[], model: ColorModel): { r: number; g: number; b: number } {
  switch (model) {
    case "rgb":
      return { r: vals[0], g: vals[1], b: vals[2] };
    case "hsl":
      return hslToRgb(vals[0], vals[1], vals[2]);
    case "hsv":
      return hsvToRgb(vals[0], vals[1], vals[2]);
    case "vhsv":
      return vhsvToRgb(vals[0], vals[1], vals[2]);
    case "lab":
      return labToRgb(vals[0], vals[1], vals[2]);
    case "lch": {
      return lchToRgb(vals[0], vals[1], vals[2]);
    }
    case "oklab":
      return oklabToRgb(vals[0], vals[1], vals[2]);
    case "oklch":
      return oklchToRgb(vals[0], vals[1], vals[2]);
    case "cmyk":
      return cmykToRgb(vals[0], vals[1], vals[2], vals[3]);
  }
}

export interface ChannelSpec {
  key: string;
  label: string;
  min: number;
  max: number;
  step: number;
  unit?: string;
}

// 步进取 0.01～0.5 的小数：感知空间（Lab / OKLab）在色域边缘非常敏感，整数步进会被截断造成明显色偏；
// ChannelRow 与 fmtChannel 会按 step 自动保留 1～2 位小数并居中显示。
export const CHANNELS: Record<ColorModel, ChannelSpec[]> = {
  rgb: [
    { key: "R", label: "R", min: 0, max: 255, step: 1 },
    { key: "G", label: "G", min: 0, max: 255, step: 1 },
    { key: "B", label: "B", min: 0, max: 255, step: 1 },
  ],
  hsl: [
    { key: "H", label: "H", min: 0, max: 360, step: 0.1, unit: "°" },
    { key: "S", label: "S", min: 0, max: 100, step: 0.1, unit: "%" },
    { key: "L", label: "L", min: 0, max: 100, step: 0.1, unit: "%" },
  ],
  hsv: [
    { key: "H", label: "H", min: 0, max: 360, step: 0.1, unit: "°" },
    { key: "S", label: "S", min: 0, max: 100, step: 0.1, unit: "%" },
    { key: "V", label: "V", min: 0, max: 100, step: 0.1, unit: "%" },
  ],
  vhsv: [
    { key: "H", label: "H", min: 0, max: 360, step: 0.1, unit: "°" },
    { key: "S", label: "S", min: 0, max: 100, step: 0.1, unit: "%" },
    { key: "V", label: "V", min: 0, max: 100, step: 0.1, unit: "%" },
  ],
  lab: [
    { key: "L", label: "L", min: 0, max: 100, step: 0.1 },
    { key: "A", label: "a", min: -128, max: 127, step: 0.1 },
    { key: "B", label: "b", min: -128, max: 127, step: 0.1 },
  ],
  lch: [
    { key: "L", label: "L", min: 0, max: 100, step: 0.1 },
    { key: "C", label: "C", min: 0, max: 150, step: 0.1 },
    { key: "H", label: "H", min: 0, max: 360, step: 0.1, unit: "°" },
  ],
  oklab: [
    { key: "L", label: "L", min: 0, max: 100, step: 0.01 },
    { key: "A", label: "a", min: -100, max: 100, step: 0.01 },
    { key: "B", label: "b", min: -100, max: 100, step: 0.01 },
  ],
  oklch: [
    { key: "L", label: "L", min: 0, max: 100, step: 0.01 },
    { key: "C", label: "C", min: 0, max: 40, step: 0.01 },
    { key: "H", label: "H", min: 0, max: 360, step: 0.1, unit: "°" },
  ],
  cmyk: [
    { key: "C", label: "C", min: 0, max: 100, step: 0.1, unit: "%" },
    { key: "M", label: "M", min: 0, max: 100, step: 0.1, unit: "%" },
    { key: "Y", label: "Y", min: 0, max: 100, step: 0.1, unit: "%" },
    { key: "K", label: "K", min: 0, max: 100, step: 0.1, unit: "%" },
  ],
};

/** 用已算好的模型高精度值生成当前通道的渐变轨道（滑块拖动期间不经过 RGB 取整，轨道与数值严格对应）。 */
export function channelGradientFromValues(vals: number[], model: ColorModel, index: number): string {
  const spec = CHANNELS[model][index];
  const baseVals = vals.slice();
  const stops: string[] = [];
  // 多停靠点减少长轨道渐变可见的色阶断层（尤其是感知空间 L / C 通道）；24 段约每 4px 一个色标。
  const steps = 24;
  for (let i = 0; i <= steps; i++) {
    const v = spec.min + ((spec.max - spec.min) * i) / steps;
    const next = baseVals.slice();
    next[index] = v;
    // 色相轨道始终显示完整色相环：不随当前饱和度 / 明度变成全黑或全灰（与 Photoshop / CSP 惯例一致）。
    if ((model === "hsl" || model === "hsv" || model === "vhsv") && index === 0) {
      next[1] = 100;
      next[2] = model === "hsl" ? 50 : 100;
    }
    // 感知空间的明度轨道用中性灰阶，避免把当前的色相 / 彩度混进明度刻度里。
    if ((model === "lab" || model === "lch") && index === 0) {
      next[1] = 0;
      next[2] = 0;
    }
    // LCH / OKLCH 色相轨道在彩度极低时也能看出色相变化（实际取值仍保留用户的 C）。
    if (model === "lch" && index === 2 && next[1] < 35) next[1] = 35;
    if (model === "oklch" && index === 2 && next[1] < 0.35) next[1] = 0.35;
    const c = modelToRgb(next, model);
    stops.push(`${rgbToHex(c.r, c.g, c.b)} ${Math.round((i / steps) * 10000) / 100}%`);
  }
  return `linear-gradient(to right, ${stops.join(", ")})`;
}

/** 固定其它通道时，当前通道从 min → max 的颜色渐变（用于滑块轨道）。 */
export function channelGradient(rgb: { r: number; g: number; b: number }, model: ColorModel, index: number): string {
  return channelGradientFromValues(rgbToModel(rgb, model), model, index);
}

/** 滑块旁数值输入的展示格式：按通道精度保留小数并居中显示。 */
export function fmtChannel(v: number, step: number): string {
  if (step >= 1) return String(Math.round(v));
  if (step >= 0.1) return v.toFixed(1);
  return v.toFixed(2);
}