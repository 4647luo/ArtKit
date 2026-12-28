// 调色面板工作区数据模型（与 React 组件解耦）：
// - 模块目录（色轮 / 经典色轮 / 方形取色 / 相近色 / 滑块 / 颜色管理）
// - 多套自定义面板（工作区）与默认布局
// - 色板集合、收藏、最近使用、前景/背景色的本地持久化
// - 图片主色提取与相近色计算
// 只负责数据与算法，不依赖 Tauri / React，便于独立测试。

import {
  CHANNELS,
  COLOR_MODELS,
  COLOR_WHEEL_MODES,
  clamp,
  clamp255,
  hexToRgb,
  hslToRgb,
  normHue,
  rgbToHex,
  rgbToHsl,
  type ColorModel,
  type ColorWheelMode,
} from "./colorMath";

export interface RGB {
  r: number;
  g: number;
  b: number;
}

export type SliderModuleId = `sliders-${ColorModel}`;

export type ModuleId =
  | `wheel-${ColorWheelMode}`
  | "wheel-classic"
  | "square-hsv"
  | "cangse"
  | "related"
  | "tones"
  | "gradient"
  | "swatches"
  | "history"
  | "fg"
  | "extract"
  | SliderModuleId;

export type ModuleKind =
  | "wheel"
  | "classic"
  | "square"
  | "cangse"
  | "related"
  | "tones"
  | "gradient"
  | "sliders"
  | "swatches"
  | "history"
  | "fg"
  | "extract";

export interface ModuleDef {
  id: ModuleId;
  title: string;
  hint: string;
  kind: ModuleKind;
  mode?: ColorWheelMode;
  model?: ColorModel;
  /** 是否允许弹出为独立侧边模块窗口（旧版兼容能力）。 */
  popout: boolean;
  /** 图标分类，由 UI 层映射到具体图标组件。 */
  icon: "wheel" | "ring" | "square" | "sliders" | "swatches" | "history" | "fg" | "extract" | "tones" | "related" | "cangse" | "gradient";
}

const WHEEL_HINTS: Record<ColorWheelMode, string> = {
  hsl: "外环色相 · 方块饱和度 × 亮度",
  hsv: "外环色相 · 方块饱和度 × 明度",
  vhsv: "外环色相 · SAI 风格饱和度 × 明度",
};

export const MODULE_DEFS: ModuleDef[] = [
  ...COLOR_WHEEL_MODES.map<ModuleDef>((m) => ({
    id: `wheel-${m.id}` as ModuleId,
    title: `${m.label} 色轮`,
    hint: WHEEL_HINTS[m.id],
    kind: "wheel",
    mode: m.id,
    popout: true,
    icon: "wheel",
  })),
  { id: "wheel-classic", title: "经典圆形色轮", hint: "圆形色相 × 饱和度，保留当前明度", kind: "classic", popout: true, icon: "ring" },
  { id: "square-hsv", title: "方形取色", hint: "HSV 方块 + 色相条", kind: "square", popout: true, icon: "square" },
  { id: "cangse", title: "藏色盘", hint: "固定明度 L* 下探索色相与彩度", kind: "cangse", popout: true, icon: "cangse" },
  { id: "related", title: "相近色", hint: "固定当前明度，快速挑选相近色", kind: "related", popout: true, icon: "related" },
  { id: "tones", title: "明暗阶", hint: "当前色的浅色 / 深色阶", kind: "tones", popout: true, icon: "tones" },
  { id: "gradient", title: "渐变", hint: "左右选择两端颜色，拖动中间滑块取渐变色", kind: "gradient", popout: true, icon: "gradient" },
  { id: "fg", title: "前景 / 背景色", hint: "前景背景交换、数值显示与复制", kind: "fg", popout: false, icon: "fg" },
  { id: "history", title: "最近使用", hint: "最近调色记录，点击应用", kind: "history", popout: false, icon: "history" },
  { id: "swatches", title: "调色板", hint: "多调色板、收藏、拖拽排序", kind: "swatches", popout: true, icon: "swatches" },
  { id: "extract", title: "图片取色", hint: "从本地图片提取主要颜色", kind: "extract", popout: true, icon: "extract" },
  ...COLOR_MODELS.map<ModuleDef>((m) => ({
    id: `sliders-${m.id}` as ModuleId,
    title: `${m.label} 滑块`,
    hint: m.note,
    kind: "sliders",
    model: m.id,
    popout: true,
    icon: "sliders",
  })),
];

export const MODULE_MAP = new Map<ModuleId, ModuleDef>(MODULE_DEFS.map((d) => [d.id, d]));

export function moduleDef(id: ModuleId): ModuleDef | undefined {
  return MODULE_MAP.get(id);
}

/** 单个工作区里的模块实例：可折叠、可设占列宽度、滑块可自定义通道顺序。 */
export interface WorkspaceModule {
  id: ModuleId;
  collapsed?: boolean;
  /** 12 列栅格中的占列数（12 = 整行，6 = 半行）；窄面板自动按整行显示。 */
  span?: number;
  /** 仅滑块模块使用：通道 key 的显示顺序。 */
  channelOrder?: string[];
  /** 仅渐变模块使用：左端、右端颜色与滑块位置(0-1)。 */
  gradientFrom?: string;
  gradientTo?: string;
  gradientAt?: number;
}

export interface PaletteProfile {
  id: string;
  name: string;
  builtin?: boolean;
  modules: WorkspaceModule[];
}

export interface WorkspaceStore {
  activeId: string;
  profiles: PaletteProfile[];
  /** 存储结构版本：3 = 已执行 V-HSV 一次性迁移，避免用户删除模块后被反复补回。 */
  schema?: number;
}

export interface PaletteCollection {
  id: string;
  name: string;
  colors: string[];
}

export interface FgBgColors {
  fg: RGB;
  bg: RGB;
}

export const DEFAULT_FG: RGB = { r: 70, g: 110, b: 210 };
export const DEFAULT_BG: RGB = { r: 255, g: 255, b: 255 };

/* ------------------------------ 默认工作区 ------------------------------ */

export function createDefaultProfiles(): PaletteProfile[] {
  return [
    {
      id: "builtin-quick",
      name: "快速取色",
      builtin: true,
      modules: [
        { id: "fg", span: 12 },
        { id: "wheel-hsv", span: 12 },
        { id: "wheel-vhsv", span: 12 },
        { id: "sliders-hsv", span: 12 },
        { id: "gradient", span: 12 },
      ],
    },
    {
      id: "builtin-fine",
      name: "精细调色",
      builtin: true,
      modules: [
        { id: "fg", span: 12 },
        { id: "sliders-rgb", span: 12 },
        { id: "sliders-hsv", span: 12 },
        { id: "sliders-lab", span: 12 },
        { id: "sliders-cmyk", span: 12 },
      ],
    },
    {
      id: "builtin-harmony",
      name: "配色工作台",
      builtin: true,
      modules: [
        { id: "fg", span: 12 },
        { id: "wheel-hsl", span: 12 },
        { id: "related", span: 12 },
        { id: "swatches", span: 12 },
      ],
    },
    {
      id: "builtin-manage",
      name: "颜色管理",
      builtin: true,
      modules: [
        { id: "fg", span: 12 },
        { id: "history", span: 12 },
        { id: "swatches", span: 12 },
        { id: "extract", span: 12 },
      ],
    },
  ];
}

export const WORKSPACES_STORAGE_KEY = "artkit.palette.workspaces.v2";
export const LEGACY_LAYOUT_STORAGE_KEY = "artkit.palette.layout.v4";

function normalizeModuleSpan(value: unknown): number {
  const n = typeof value === "number" && Number.isFinite(value) ? Math.round(value) : 12;
  return Math.round(clamp(n, 3, 12));
}

function normalizeChannelOrder(id: ModuleId, raw: unknown): string[] | undefined {
  const def = MODULE_MAP.get(id);
  if (!def || def.kind !== "sliders" || !def.model || !Array.isArray(raw)) return undefined;
  const valid = COLOR_MODELS.find((m) => m.id === def.model);
  if (!valid) return undefined;
  // 通过 CHANNELS 校验 key 是否属于当前模型；动态 import 会破坏纯数据模块，直接读取已导入表。
  const keys = channelKeysForModel(def.model);
  const seen = new Set<string>();
  const out: string[] = [];
  for (const item of raw) {
    if (typeof item === "string" && keys.includes(item) && !seen.has(item)) {
      seen.add(item);
      out.push(item);
    }
  }
  return out.length === keys.length ? out : undefined;
}

/** 模型的通道 key 列表。 */
export function channelKeysForModel(model: ColorModel): string[] {
  return CHANNELS[model].map((c) => c.key);
}

function defaultSpan(id: ModuleId): number {
  const def = MODULE_MAP.get(id);
  if (def?.kind === "fg") return 12;
  return 12;
}

export function normalizeWorkspaceModule(raw: unknown): WorkspaceModule | null {
  if (typeof raw === "string") {
    const id = raw as ModuleId;
    if (!MODULE_MAP.has(id)) return null;
    return { id, span: defaultSpan(id) };
  }
  if (!raw || typeof raw !== "object") return null;
  const rec = raw as Record<string, unknown>;
  const id = typeof rec.id === "string" ? (rec.id as ModuleId) : null;
  if (!id || !MODULE_MAP.has(id)) return null;
  const item: WorkspaceModule = {
    id,
    span: normalizeModuleSpan(rec.span),
  };
  if (rec.collapsed === true) item.collapsed = true;
  const order = normalizeChannelOrder(id, rec.channelOrder);
  if (order) item.channelOrder = order;
  if (id === "gradient") {
    const from = typeof rec.gradientFrom === "string" && hexToRgb(rec.gradientFrom) ? rgbToHex(hexToRgb(rec.gradientFrom)!.r, hexToRgb(rec.gradientFrom)!.g, hexToRgb(rec.gradientFrom)!.b) : undefined;
    const to = typeof rec.gradientTo === "string" && hexToRgb(rec.gradientTo) ? rgbToHex(hexToRgb(rec.gradientTo)!.r, hexToRgb(rec.gradientTo)!.g, hexToRgb(rec.gradientTo)!.b) : undefined;
    if (from) item.gradientFrom = from;
    if (to) item.gradientTo = to;
    if (typeof rec.gradientAt === "number" && Number.isFinite(rec.gradientAt)) item.gradientAt = Math.min(1, Math.max(0, rec.gradientAt));
  }
  return item;
}

export function normalizeModules(raw: unknown): WorkspaceModule[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<ModuleId>();
  const out: WorkspaceModule[] = [];
  for (const item of raw) {
    const m = normalizeWorkspaceModule(item);
    if (!m || seen.has(m.id)) continue;
    seen.add(m.id);
    out.push(m);
  }
  return out;
}

function normalizeProfile(raw: unknown, fallbackId: string): PaletteProfile | null {
  if (!raw || typeof raw !== "object") return null;
  const rec = raw as Record<string, unknown>;
  const id = typeof rec.id === "string" && rec.id.trim() ? rec.id.trim().slice(0, 64) : fallbackId;
  const nameRaw = typeof rec.name === "string" ? rec.name.trim() : "";
  const name = (nameRaw || "未命名面板").slice(0, 24);
  return {
    id,
    name,
    builtin: rec.builtin === true,
    modules: normalizeModules(rec.modules),
  };
}

export function createDefaultWorkspaceStore(): WorkspaceStore {
  const profiles = createDefaultProfiles();
  return { activeId: profiles[0].id, profiles };
}

function legacyLayoutToModules(left: unknown, right: unknown): WorkspaceModule[] {
  const ids = [...(Array.isArray(left) ? left : []), ...(Array.isArray(right) ? right : [])];
  return normalizeModules(ids);
}

export function loadWorkspaceStore(): WorkspaceStore {
  try {
    const raw = localStorage.getItem(WORKSPACES_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as { activeId?: unknown; profiles?: unknown; schema?: unknown };
      if (Array.isArray(parsed?.profiles)) {
        const profiles: PaletteProfile[] = [];
        const seen = new Set<string>();
        parsed.profiles.forEach((p, idx) => {
          const prof = normalizeProfile(p, `profile-${idx}`);
          if (!prof || seen.has(prof.id)) return;
          seen.add(prof.id);
          profiles.push(prof);
        });
        if (profiles.length) {
          // 3.30.0：把新的 V-HSV 色轮补进内置「快速取色」模板（只在旧存储 schema<3 时补一次；
          // 之后写回 schema:3，用户手动删除 V-HSV 色轮不会再被反复补回）。
          const needsSchemaMigration = parsed.schema !== 3;
          const migrated = needsSchemaMigration
            ? profiles.map((p) => {
                if (p.id !== "builtin-quick" || p.modules.some((m) => m.id === "wheel-vhsv")) return p;
                const idx = p.modules.findIndex((m) => m.id === "wheel-hsv");
                if (idx < 0) return p;
                const modules = p.modules.slice();
                modules.splice(idx + 1, 0, { id: "wheel-vhsv", span: 12 });
                return { ...p, modules };
              })
            : profiles;
          // 旧版内置模板的模块 id 若已变更，补回默认定义，避免空面板。
          const activeId =
            typeof parsed.activeId === "string" && migrated.some((p) => p.id === parsed.activeId)
              ? parsed.activeId
              : migrated[0].id;
          // 迁移结果写回一次，之后用户删除 V-HSV 色轮不会再被反复补回。
          if (needsSchemaMigration) {
            try {
              localStorage.setItem(WORKSPACES_STORAGE_KEY, JSON.stringify({ activeId, profiles: migrated, schema: 3 }));
            } catch {
              /* ignore */
            }
          }
          return { activeId, profiles: migrated, schema: 3 };
        }
      }
    }
  } catch {
    /* ignore corrupted storage */
  }
  const defaults = createDefaultProfiles();
  // 从 0.1.8/0.1.9 的旧左右栏布局迁移：保留用户当前模块列表，作为「我的面板」。
  try {
    const legacyRaw = localStorage.getItem(LEGACY_LAYOUT_STORAGE_KEY);
    if (legacyRaw) {
      const parsed = JSON.parse(legacyRaw) as { left?: unknown; right?: unknown } | unknown[];
      const modules = Array.isArray(parsed)
        ? normalizeModules(parsed)
        : parsed && typeof parsed === "object"
          ? legacyLayoutToModules((parsed as { left?: unknown }).left, (parsed as { right?: unknown }).right)
          : [];
      if (modules.length) {
        const mine: PaletteProfile = { id: "legacy-migrated", name: "我的面板", modules };
        return { activeId: mine.id, profiles: [...defaults, mine] };
      }
    }
  } catch {
    /* ignore */
  }
  return { activeId: defaults[0].id, profiles: defaults };
}

export function saveWorkspaceStore(store: WorkspaceStore): void {
  try {
    localStorage.setItem(WORKSPACES_STORAGE_KEY, JSON.stringify({ ...store, schema: 3 }));
  } catch {
    /* ignore */
  }
}

/** 把工作区模块列表转换为旧版后端左右栏格式（保持宿主设置与旧预设兼容）。 */
export function legacyLayoutOf(profile: PaletteProfile | null | undefined): { left: string[]; right: string[] } {
  return { left: (profile?.modules ?? []).map((m) => m.id), right: [] };
}

/** 把宿主/旧预设的左右栏列表映射回模块列表，已有实例配置保留。 */
export function applyLegacyLayout(profile: PaletteProfile, layout: { left?: string[]; right?: string[] } | null | undefined): PaletteModuleUpdate[] {
  const incoming = normalizeModules([...(layout?.left ?? []), ...(layout?.right ?? [])]);
  return incoming.map((m) => {
    const old = profile.modules.find((x) => x.id === m.id);
    return old ? { ...old, span: old.span ?? m.span } : m;
  });
}

export type PaletteModuleUpdate = WorkspaceModule;

/* ------------------------------ 色板 / 收藏 / 最近 ------------------------------ */

export const COLLECTIONS_STORAGE_KEY = "artkit.palette.collections.v1";
export const ACTIVE_COLLECTION_STORAGE_KEY = "artkit.palette.activeCollection.v1";
export const FAVORITES_STORAGE_KEY = "artkit.palette.favorites.v1";
export const RECENT_STORAGE_KEY = "artkit.palette.recent.v1";
export const FGBG_STORAGE_KEY = "artkit.palette.fgbg.v1";
export const LEGACY_SWATCHES_KEY = "artkit.palette.swatches.v1";
export const MAX_PALETTE_COLORS = 64;
export const MAX_FAVORITES = 32;
export const MAX_RECENT = 24;

export function normalizeHexColor(value: string): string | null {
  const raw = value.trim().replace(/^#/, "");
  if (/^[0-9a-fA-F]{3}$/.test(raw)) {
    return `#${raw[0]}${raw[0]}${raw[1]}${raw[1]}${raw[2]}${raw[2]}`.toUpperCase();
  }
  if (/^[0-9a-fA-F]{6}$/.test(raw)) return `#${raw.toUpperCase()}`;
  return null;
}

export function normalizeHexList(raw: unknown, max: number): string[] {
  if (!Array.isArray(raw)) return [];
  const out: string[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    if (typeof item !== "string") continue;
    const hex = normalizeHexColor(item);
    if (!hex || seen.has(hex)) continue;
    seen.add(hex);
    out.push(hex);
    if (out.length >= max) break;
  }
  return out;
}

export function loadLegacySwatches(): string[] {
  try {
    return normalizeHexList(JSON.parse(localStorage.getItem(LEGACY_SWATCHES_KEY) ?? "[]"), MAX_PALETTE_COLORS);
  } catch {
    return [];
  }
}

export function loadCollections(): PaletteCollection[] {
  try {
    const raw = localStorage.getItem(COLLECTIONS_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) {
        const out: PaletteCollection[] = [];
        const seen = new Set<string>();
        for (const item of parsed) {
          if (!item || typeof item !== "object") continue;
          const rec = item as Record<string, unknown>;
          const id = typeof rec.id === "string" && rec.id.trim() ? rec.id.trim().slice(0, 64) : "";
          if (!id || seen.has(id)) continue;
          seen.add(id);
          out.push({
            id,
            name: (typeof rec.name === "string" && rec.name.trim() ? rec.name.trim() : "未命名色板").slice(0, 20),
            colors: normalizeHexList(rec.colors, MAX_PALETTE_COLORS),
          });
        }
        if (out.length) return out;
      }
    }
  } catch {
    /* ignore */
  }
  return [{ id: "default", name: "常用色板", colors: loadLegacySwatches() }];
}

export function saveCollections(collections: PaletteCollection[]): void {
  try {
    localStorage.setItem(COLLECTIONS_STORAGE_KEY, JSON.stringify(collections));
  } catch {
    /* ignore */
  }
  // 同步旧色板缓存，保证独立模块弹窗仍能读取到同一份色板。
  const primary = collections.find((c) => c.id === "default") ?? collections[0];
  if (primary) {
    try {
      localStorage.setItem(LEGACY_SWATCHES_KEY, JSON.stringify(primary.colors));
    } catch {
      /* ignore */
    }
  }
}

export function loadActiveCollectionId(): string {
  try {
    return localStorage.getItem(ACTIVE_COLLECTION_STORAGE_KEY) ?? "";
  } catch {
    return "";
  }
}

export function saveActiveCollectionId(id: string): void {
  try {
    localStorage.setItem(ACTIVE_COLLECTION_STORAGE_KEY, id);
  } catch {
    /* ignore */
  }
}

export function makeCollectionId(): string {
  return `palette-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
}

export function loadFavorites(): string[] {
  try {
    return normalizeHexList(JSON.parse(localStorage.getItem(FAVORITES_STORAGE_KEY) ?? "[]"), MAX_FAVORITES);
  } catch {
    return [];
  }
}

export function saveFavorites(list: string[]): void {
  try {
    localStorage.setItem(FAVORITES_STORAGE_KEY, JSON.stringify(normalizeHexList(list, MAX_FAVORITES)));
  } catch {
    /* ignore */
  }
}

export function loadRecent(): string[] {
  try {
    return normalizeHexList(JSON.parse(localStorage.getItem(RECENT_STORAGE_KEY) ?? "[]"), MAX_RECENT);
  } catch {
    return [];
  }
}

export function saveRecent(list: string[]): void {
  try {
    localStorage.setItem(RECENT_STORAGE_KEY, JSON.stringify(normalizeHexList(list, MAX_RECENT)));
  } catch {
    /* ignore */
  }
}

export function pushRecentColor(list: string[], hex: string): string[] {
  const norm = normalizeHexColor(hex);
  if (!norm) return list;
  return [norm, ...list.filter((x) => x !== norm)].slice(0, MAX_RECENT);
}

export function loadFgBg(): FgBgColors {
  try {
    const raw = localStorage.getItem(FGBG_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<FgBgColors>;
      const valid = (c: unknown): c is RGB =>
        !!c && typeof c === "object" && Number.isFinite((c as RGB).r) && Number.isFinite((c as RGB).g) && Number.isFinite((c as RGB).b);
      if (valid(parsed.fg) && valid(parsed.bg)) {
        return {
          fg: { r: clamp255(parsed.fg.r), g: clamp255(parsed.fg.g), b: clamp255(parsed.fg.b) },
          bg: { r: clamp255(parsed.bg.r), g: clamp255(parsed.bg.g), b: clamp255(parsed.bg.b) },
        };
      }
    }
  } catch {
    /* ignore */
  }
  return { fg: DEFAULT_FG, bg: DEFAULT_BG };
}

export function saveFgBg(value: FgBgColors): void {
  try {
    localStorage.setItem(FGBG_STORAGE_KEY, JSON.stringify(value));
  } catch {
    /* ignore */
  }
}

/* ------------------------------ 算法辅助 ------------------------------ */

/** 基于当前明度 L 的相近色网格：行 = 饱和度变化，列 = 色相偏移，中心格为当前色。 */
export function relatedColors(rgb: RGB, cols = 5, rows = 3): RGB[] {
  const hsl = rgbToHsl(rgb.r, rgb.g, rgb.b);
  const fixedL = clamp(hsl.l, 14, 88);
  const hueOffsets = cols === 5 ? [-32, -16, 0, 16, 32] : Array.from({ length: cols }, (_, i) => (i - Math.floor(cols / 2)) * (cols > 1 ? 64 / (cols - 1) : 0));
  const rowShift = rows > 1 ? 28 : 0;
  const out: RGB[] = [];
  for (let row = 0; row < rows; row++) {
    const sat = clamp(hsl.s + (row - Math.floor(rows / 2)) * rowShift, 10, 100);
    for (const off of hueOffsets) {
      const c = hslToRgb(normHue(hsl.h + off), sat, fixedL);
      out.push({ r: clamp255(c.r), g: clamp255(c.g), b: clamp255(c.b) });
    }
  }
  return out;
}

/** 从图片像素中提取主要颜色：4bit 量化分桶 + 频次排序 + 相近色合并。纯客户端计算，不上传图片。 */
export function extractColorsFromImageData(image: ImageData, maxColors = 8): string[] {
  const { data, width, height } = image;
  type Bucket = { r: number; g: number; b: number; count: number };
  const buckets = new Map<number, Bucket>();
  const total = width * height;
  // 大图抽样，保证提取耗时稳定在毫秒级。
  const stepPx = total > 24000 ? Math.ceil(Math.sqrt(total / 24000)) : 1;
  for (let y = 0; y < height; y += stepPx) {
    for (let x = 0; x < width; x += stepPx) {
      const i = (y * width + x) * 4;
      const a = data[i + 3];
      if (a < 96) continue;
      const r = data[i];
      const g = data[i + 1];
      const b = data[i + 2];
      const key = ((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4);
      const cur = buckets.get(key);
      if (cur) {
        cur.r += r;
        cur.g += g;
        cur.b += b;
        cur.count += 1;
      } else {
        buckets.set(key, { r, g, b, count: 1 });
      }
    }
  }
  const sorted = [...buckets.values()]
    .map((b) => ({ r: b.r / b.count, g: b.g / b.count, b: b.b / b.count, count: b.count }))
    .sort((a, b) => b.count - a.count);
  const picked: Array<{ r: number; g: number; b: number }> = [];
  const minDistSq = 28 * 28;
  for (const cand of sorted) {
    if (picked.some((p) => (p.r - cand.r) ** 2 + (p.g - cand.g) ** 2 + (p.b - cand.b) ** 2 < minDistSq)) continue;
    picked.push(cand);
    if (picked.length >= maxColors) break;
  }
  return picked.map((c) => rgbToHex(clamp255(c.r), clamp255(c.g), clamp255(c.b)));
}

export function parseHexInput(text: string): RGB | null {
  const norm = normalizeHexColor(text);
  if (!norm) return null;
  const rgb = hexToRgb(norm);
  return rgb ? { r: rgb.r, g: rgb.g, b: rgb.b } : null;
}

export function sameRgbColor(a: RGB, b: RGB): boolean {
  return a.r === b.r && a.g === b.g && a.b === b.b;
}