// 调色面板纯数据与本地存储：事件名、主题变量、模块目录、布局/色板/历史/缩放持久化。
// 从 PaletteWindow 拆出，不依赖 React 或窗口生命周期，便于独立维护与测试。

import {
  CHANNELS,
  COLOR_MODELS,
  clamp255,
  hexToRgb,
  rgbToModel,
  type ColorModel,
  type ColorWheelMode,
} from "../../colorMath";
import type { RGB, WheelShape } from "./paletteTypes";

export const EV_COLOR_PICKED = "artkit://color-picked";
export const EV_PALETTE_STATE = "artkit://palette-state";
// 兼容旧模块弹窗代码的调色事件名（0.2.0 命名，数值保持一致）。
export const EV_PALETTE_COLOR = "artkit://palette-color";
export const EV_PALETTE_MODULE = "artkit://palette-module";
export const EV_PALETTE_MODULE_READY = "artkit://palette-module-ready";
export const EV_PALETTE_SWATCHES = "artkit://palette-swatches";
export const EV_PALETTE_LIBRARY_DRAG = "artkit://palette-library-drag";
export const EV_PALETTE_LIBRARY_CLOSE = "artkit://palette-library-close";
export const EV_PALETTE_FADE = "artkit://palette-fade";

/** 调色面板基准布局宽度与整体等比缩放范围（只改比例，高度按缩放比例同步调整）。
 *  双栏 400（图1 默认），单栏收窄到 240，避免单列时被拉得过宽。 */
export const PANEL_BASE_W = 400;
export const PANEL_BASE_W_SINGLE = 240;
export const PANEL_SCALE_MIN = 0.75;
export const PANEL_SCALE_MAX = 1.3;
export const STORAGE_PANEL_SCALE = "artkit.palette.scale.v1";
export function loadPanelScale(): number {
  try {
    const raw = Number(localStorage.getItem(STORAGE_PANEL_SCALE));
    if (Number.isFinite(raw) && raw >= PANEL_SCALE_MIN && raw <= PANEL_SCALE_MAX) return raw;
  } catch {
    /* ignore */
  }
  return 1;
}
export const EV_COMM_MESSAGE = "artkit://comm-message";
export const EV_PLUGIN_EVENT = "artkit://plugin-event";
export const STORAGE_LAYOUT_CACHE = "artkit.palette.layout.v4";
export const STORAGE_SWATCHES = "artkit.palette.swatches.v1";
export const STORAGE_CURRENT_RGB = "artkit.palette.currentRgb.v1";
export const STORAGE_FREE_LAYOUT = "artkit.palette.freeLayout.v1";
export const STORAGE_WHEEL_SHAPES = "artkit.palette.wheelShapes.v1";
export const STORAGE_WHEEL_SHAPE = "artkit.palette.wheelShape.v1";
export const STORAGE_HISTORY = "artkit.palette.history.v1";
export const STORAGE_HISTORY_MIGRATED = "artkit.palette.history.migrated.v1";
export const STORAGE_BG_RGB = "artkit.palette.bgRgb.v1";
export const PICKER_ID = "com.artkit.color-picker";
// 滑块统一使用「空心圆环」手柄：圆心压在颜色条上，手柄中间透明可以看到颜色条。
// 轨道高 20px、手柄 14px，显式 mt-[3px] 让圆心正好落在滑条垂直中线上。
export const PALETTE_ACTION = "picker.palette";

// 调色面板深色 / 浅色主题变量（支持跟随系统，可在控制台或面板设置中切换）。
export const PALETTE_THEME_VARS: Record<"dark" | "light", Record<string, string>> = {
  dark: {
    "--background": "#07080a",
    "--foreground": "#f1f3f7",
    "--surface": "#0d0e12",
    "--surface-foreground": "#f1f3f7",
    "--surface-secondary": "#15171d",
    "--surface-secondary-foreground": "#f1f3f7",
    "--surface-tertiary": "#1d2027",
    "--surface-tertiary-foreground": "#f1f3f7",
    "--overlay": "#121419",
    "--overlay-foreground": "#f1f3f7",
    "--muted": "#8d95a5",
    "--border": "#252933",
    "--separator": "#1d2027",
    "--default": "#1d2027",
    "--default-foreground": "#f1f3f7",
    "--field-background": "#090a0d",
    "--field-foreground": "#f1f3f7",
    "--field-placeholder": "#6f7787",
    "--field-border": "#2b303c",
    "--accent": "#8b96ff",
    "--accent-foreground": "#0a0c16",
    "--accent-hover": "#a0aaff",
    "--segment": "#1d2027",
    "--segment-foreground": "#f1f3f7",
    "--focus": "#8b96ff",
    "--danger": "#ff7373",
  },
  light: {
    "--background": "#f4f5f9",
    "--foreground": "#161922",
    "--surface": "#ffffff",
    "--surface-foreground": "#161922",
    "--surface-secondary": "#eef0f5",
    "--surface-secondary-foreground": "#161922",
    "--surface-tertiary": "#e3e6ef",
    "--surface-tertiary-foreground": "#161922",
    "--overlay": "#ffffff",
    "--overlay-foreground": "#161922",
    "--muted": "#616a7c",
    "--border": "#d9dde7",
    "--separator": "#e6e9f1",
    "--default": "#e3e6ef",
    "--default-foreground": "#161922",
    "--field-background": "#f7f8fb",
    "--field-foreground": "#161922",
    "--field-placeholder": "#858da0",
    "--field-border": "#d3d8e3",
    "--accent": "#4f5bd5",
    "--accent-foreground": "#ffffff",
    "--accent-hover": "#414cc2",
    "--segment": "#e3e6ef",
    "--segment-foreground": "#161922",
    "--focus": "#4f5bd5",
    "--danger": "#d64545",
  },
};

/** 自定义窗口模式下单个模块卡片的位置与宽度（逻辑像素）。 */
export interface FreeCardPos {
  x: number;
  y: number;
  w: number;
}

export function loadFreeLayout(): Record<string, FreeCardPos> {
  try {
    const raw = localStorage.getItem(STORAGE_FREE_LAYOUT);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as Record<string, FreeCardPos>;
    const out: Record<string, FreeCardPos> = {};
    for (const [key, p] of Object.entries(parsed ?? {})) {
      if (p && Number.isFinite(p.x) && Number.isFinite(p.y)) {
        out[key] = { x: Math.max(0, Math.round(p.x)), y: Math.max(0, Math.round(p.y)), w: Math.max(160, Math.round(p.w || 280)) };
      }
    }
    return out;
  } catch {
    return {};
  }
}

/** 按主题与背景效果计算调色面板的面板/卡片/浮层配色变量。
 *  背景不再使用任何渐变：透明模式下面板/标题栏完全透明，仅保留卡片；纯色/模糊模式也是纯色或纯半透明。 */
export function paletteSurfaceVars(theme: "dark" | "light", bg: "solid" | "blur" | "glass" | "transparent"): Record<string, string> {
  const dark = theme === "dark";
  const solid = bg === "solid";
  const frosted = bg === "blur" || bg === "glass";
  return {
    // 透明：背景与标题栏完全透明，卡片自身降低不透明度（能透出后面的画面，但仍保证文字可读）。
    // 模糊：背景与卡片都是半透明并叠加 backdrop blur，背后内容会被真实模糊而不是直接变透明。
    "--pal-panel-bg": solid
      ? (dark ? "#0d0e12" : "#ffffff")
      : frosted
        ? (dark ? "rgba(14, 16, 24, 0.58)" : "rgba(248, 249, 252, 0.68)")
        : "transparent",
    "--pal-panel-border": solid
      ? dark ? "rgba(255,255,255,0.09)" : "rgba(15,23,42,0.10)"
      : frosted
        ? dark ? "rgba(255,255,255,0.10)" : "rgba(15,23,42,0.08)"
        : "transparent",
    "--pal-header-bg": solid
      ? dark ? "#090a0d" : "#f7f8fb"
      : frosted
        ? dark ? "rgba(14, 16, 24, 0.64)" : "rgba(248, 249, 252, 0.74)"
        : "transparent",
    "--pal-pop-bg": dark ? "rgba(14, 15, 20, 0.97)" : "rgba(252, 252, 253, 0.98)",
    "--pal-card-bg": solid
      ? dark ? "#111319" : "#ffffff"
      : frosted
        ? dark ? "rgba(30, 33, 47, 0.68)" : "rgba(255, 255, 255, 0.78)"
        : dark ? "rgba(20, 22, 29, 0.56)" : "rgba(255, 255, 255, 0.60)",
    "--pal-card-border": dark ? "rgba(255,255,255,0.11)" : "rgba(15,23,42,0.09)",
    "--pal-card-shadow": solid ? "0 1px 2px rgba(0,0,0,0.18)" : "0 2px 10px rgba(0,0,0,0.12)",
    "--pal-track-border": dark ? "rgba(255,255,255,0.14)" : "rgba(0,0,0,0.12)",
    "--pal-swatch-ring": "#ffffff",
    "--pal-card-blur": frosted ? "blur(22px) saturate(145%)" : "none",
    "--pal-panel-blur": frosted ? "blur(22px) saturate(140%)" : "none",
    "--pal-ambient-opacity": "0",
  };
}

export type SliderModuleId = `sliders-${ColorModel}`;
export type ModuleId = `wheel-${ColorWheelMode}` | "cangse" | "swatches" | "tones" | "gradient" | "history" | SliderModuleId;

export interface ModuleDef {
  id: ModuleId;
  title: string;
  hint: string;
  kind: "wheel" | "cangse" | "swatches" | "tones" | "gradient" | "history" | "sliders";
  mode?: ColorWheelMode;
  model?: ColorModel;
}

// 滑块模块提供 6 种颜色模型（去掉 V-HSV）。
export const SLIDER_MODEL_IDS: ColorModel[] = ["rgb", "hsl", "hsv", "lab", "lch", "cmyk"];

export const MODULE_DEFS: ModuleDef[] = [
  { id: "wheel-hsv", title: "HSL\\HSV", hint: "", kind: "wheel", mode: "hsv" },
  { id: "cangse", title: "藏色盘", hint: "", kind: "cangse" },
  { id: "swatches", title: "色板", hint: "", kind: "swatches" },
  { id: "history", title: "历史颜色", hint: "", kind: "history" },
  { id: "tones", title: "明度", hint: "", kind: "tones" },
  { id: "gradient", title: "渐变", hint: "", kind: "gradient" },
  ...COLOR_MODELS.filter((m) => SLIDER_MODEL_IDS.includes(m.id)).map<ModuleDef>((m) => ({
    id: `sliders-${m.id}`,
    title: m.label,
    hint: "",
    kind: "sliders",
    model: m.id,
  })),
];
export const MODULE_MAP = new Map<ModuleId, ModuleDef>(MODULE_DEFS.map((d) => [d.id, d]));
export type PanelColumn = "left" | "right";
export interface PanelLayout {
  left: ModuleId[];
  right: ModuleId[];
}
// 默认面板（图1）：左栏 = HSL\HSV 色轮 + RGB + 色板；右栏 = 藏色盘 + HSV + 历史颜色。
export const DEFAULT_LAYOUT: PanelLayout = {
  left: ["wheel-hsv", "sliders-rgb", "swatches"],
  right: ["cangse", "sliders-hsv", "history"],
};

/** 迁移旧模块 id（合并 HSL/HSV 色轮，移除 V-HSV 色轮与滑块），去重并只保留已定义模块。 */
export function normalizeList(parsed: unknown): ModuleId[] {
  if (!Array.isArray(parsed)) return [];
  const seen = new Set<ModuleId>();
  const out: ModuleId[] = [];
  for (const item of parsed) {
    if (typeof item !== "string") continue;
    if (item === "wheel-vhsv" || item === "sliders-vhsv") continue;
    const id = (item === "wheel-hsl" ? "wheel-hsv" : item) as ModuleId;
    if (MODULE_MAP.has(id) && !seen.has(id)) {
      seen.add(id);
      out.push(id);
    }
  }
  return out;
}

export function normalizeLayout(raw: unknown): PanelLayout {
  const rec = (raw && typeof raw === "object" ? raw : {}) as { left?: unknown; right?: unknown };
  const left = normalizeList(rec.left);
  const right = normalizeList(rec.right).filter((id) => !left.includes(id));
  return { left, right };
}

export function sameLayout(a: PanelLayout, b: PanelLayout): boolean {
  return (
    a.left.length === b.left.length &&
    a.right.length === b.right.length &&
    a.left.every((id, i) => id === b.left[i]) &&
    a.right.every((id, i) => id === b.right[i])
  );
}

export function looksLikeLegacyDefaultLayout(layout: PanelLayout): boolean {
  const legacyIds = ["wheel-hsv", "sliders-rgb", "swatches", "history"];
  return (
    layout.right.length === 0 &&
    layout.left.includes("wheel-hsv") &&
    layout.left.every((id) => legacyIds.includes(id))
  );
}

export function loadLayoutCache(): PanelLayout {
  try {
    const raw = localStorage.getItem(STORAGE_LAYOUT_CACHE);
    if (!raw) return DEFAULT_LAYOUT;
    const parsed = JSON.parse(raw);
    const layout = Array.isArray(parsed) ? normalizeLayout({ left: parsed, right: [] }) : normalizeLayout(parsed);
    if (layout.left.length || layout.right.length) {
      // 旧版默认单列布局一次性迁移到新版双栏默认（图1）；用户自定义过的布局保持原样。
      return looksLikeLegacyDefaultLayout(layout) ? DEFAULT_LAYOUT : layout;
    }
  } catch {
    /* ignore */
  }
  return DEFAULT_LAYOUT;
}

export function cacheLayout(layout: PanelLayout) {
  try {
    localStorage.setItem(STORAGE_LAYOUT_CACHE, JSON.stringify(layout));
  } catch {
    /* ignore */
  }
}

export function loadSwatches(): string[] {
  try {
    const raw = localStorage.getItem(STORAGE_SWATCHES);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const out: string[] = [];
    for (const item of parsed) {
      if (typeof item === "string" && /^#[0-9A-F]{6}$/i.test(item) && !out.includes(item.toUpperCase())) {
        out.push(item.toUpperCase());
        if (out.length >= 32) break;
      }
    }
    return out;
  } catch {
    return [];
  }
}

export type CopyKind = "hex" | "rgb" | "hsl" | "cmyk";

export function colorText(rgb: RGB, kind: CopyKind, hex: string): string {
  if (kind === "hex") return hex;
  if (kind === "rgb") return `${rgb.r}, ${rgb.g}, ${rgb.b}`;
  const model: ColorModel = kind;
  const vals = rgbToModel(rgb, model);
  const specs = CHANNELS[model];
  return `${kind.toUpperCase()} ${specs.map((s, i) => `${Math.round(vals[i])}${s.unit ?? ""}`).join(" ")}`;
}

export function mixToward(rgb: RGB, target: RGB, t: number): RGB {
  return {
    r: Math.round(rgb.r + (target.r - rgb.r) * t),
    g: Math.round(rgb.g + (target.g - rgb.g) * t),
    b: Math.round(rgb.b + (target.b - rgb.b) * t),
  };
}

export function roundRgb(c: { r: number; g: number; b: number }): RGB {
  return { r: clamp255(c.r), g: clamp255(c.g), b: clamp255(c.b) };
}

export function sameRgb(a: RGB, b: RGB): boolean {
  return a.r === b.r && a.g === b.g && a.b === b.b;
}

export function writeId(r: { adapterId?: string; id?: string; adapter?: string }): string {
  return r.adapterId ?? r.id ?? r.adapter ?? "";
}

/* ================================ 色轮 ================================ */


export function loadWheelShape(): WheelShape {
  try {
    const v = localStorage.getItem(STORAGE_WHEEL_SHAPE);
    if (v === "square" || v === "triangle") return v;
    // 兼容旧版形状缓存
    const legacy = localStorage.getItem(STORAGE_WHEEL_SHAPES);
    if (legacy) {
      const p = JSON.parse(legacy) as Record<string, unknown>;
      if (p.hsl === "square") return "square";
    }
  } catch {
    /* ignore */
  }
  return "triangle";
}

export const HISTORY_MAX = 30;

export function loadHistory(): string[] {
  try {
    const raw = localStorage.getItem(STORAGE_HISTORY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    const out: string[] = [];
    for (const item of parsed) {
      if (typeof item !== "string" || !/^#[0-9a-f]{6}$/i.test(item)) continue;
      const up = item.toUpperCase();
      if (!out.includes(up)) out.push(up);
      if (out.length >= HISTORY_MAX) break;
    }
    return out;
  } catch {
    return [];
  }
}

export function saveHistory(list: string[]) {
  try {
    localStorage.setItem(STORAGE_HISTORY, JSON.stringify(list));
  } catch {
    /* ignore */
  }
}

export function loadBgRgb(): RGB {
  try {
    const raw = localStorage.getItem(STORAGE_BG_RGB);
    const c = raw ? hexToRgb(raw) : null;
    if (c) return c;
  } catch {
    /* ignore */
  }
  return { r: 255, g: 255, b: 255 };
}

