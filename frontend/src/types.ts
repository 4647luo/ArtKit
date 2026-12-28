// Shared TypeScript types mirroring the Rust structs (serde JSON shapes).

export type Theme = "system" | "dark" | "light";
export type CopyFormat = "hex" | "rgb" | "rgba" | "hsl" | "hsv" | "cmyk";
export type MagnifierSize = "compact" | "standard" | "large";
export type PluginCategory = "color" | "painting" | "image" | "productivity";

export interface AppSettings {
  general: {
    launchAtStartup: boolean;
    trayEnabled: boolean;
    minimizeToTray: boolean;
    theme: Theme;
    language: string;
    /** 性能模式：关闭界面动画、毛玻璃与阴影，降低资源占用。 */
    performanceMode?: boolean;
  };
  picker: {
    shortcut: string;
    copyFormat: CopyFormat;
    magnifierZoom: number;
    magnifierSize: MagnifierSize;
    autoCopy: boolean;
    autoSaveHistory: boolean;
    showResultPanel: boolean;
    autoClose: boolean;
    paletteWidth?: number;
    paletteHeight?: number;
    palettePinned?: boolean;
    paletteAutoShowOnDrawing?: boolean;
    paletteX?: number | null;
    paletteY?: number | null;
  };
  plugins: {
    autoUpdate: boolean;
    storeDir: string;
  };
  data: {
    historyLimit: number;
  };
  /** 全局快捷键覆盖项，键为 "<pluginId>:<action>"，值为快捷键字符串（空串表示禁用）。 */
  hotkeys?: Record<string, string>;
}

/** 全局快捷键绑定（由宿主 hotkeys::list_bindings 返回）。 */
export interface HotkeyBinding {
  key: string;
  pluginId: string;
  pluginName: string;
  action: string;
  label: string;
  default: string;
  shortcut: string;
  active: boolean;
  registered: boolean;
  global: boolean;
  error: string | null;
}

export interface MonitorInfo {
  device: string;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  workX: number;
  workY: number;
  workWidth: number;
  workHeight: number;
  dpi: number;
  scaleFactor: number;
  isPrimary: boolean;
}

export interface ColorInfo {
  r: number;
  g: number;
  b: number;
  a: number;
  hex: string;
  hex8: string;
  rgb: string;
  rgba: string;
  hsl: string;
  hslCss: string;
  hsv: string;
  cmyk: string;
  hslParts: { h: number; s: number; l: number };
  hsvParts: { h: number; s: number; v: number };
  cmykParts: { c: number; m: number; y: number; k: number };
  cmykBasis: string;
  cmykFromIcc: boolean;
}

/** 独立调色面板（取色器小窗）运行时状态。 */
export interface PaletteState {
  visible: boolean;
  tempPinned: boolean;
  longPinned: boolean;
  mode: "hold" | "long";
  width: number;
  height: number;
  minWidth: number;
  maxWidth: number;
  minHeight: number;
  maxHeight: number;
  x: number | null;
  y: number | null;
  shortcut: string | null;
  startShortcut: string | null;
  drawingOnly: boolean;
  /** 长期常驻时，检测到受支持的绘画软件运行是否自动显示、退出后自动收起。 */
  autoShowOnDrawing?: boolean;
  drawingRunning: boolean;
  theme: "system" | "dark" | "light";
  customLayout: boolean;
  background: "solid" | "blur" | "glass" | "transparent";
  /** 跟随模式下相对光标的位置：自动避让 / 右 / 左 / 上 / 下。 */
  followAnchor?: "auto" | "right" | "left" | "above" | "below";
  /** 调色面板打开位置：上次摆放的位置（默认）或鼠标旁边。 */
  openPosition?: "last" | "cursor";
  layout?: { left: string[]; right: string[] };
  presets?: Array<{ id: string; name: string; layout: { left: string[]; right: string[] } }>;
  liveSync?: boolean;
  /** 当前以弹窗形式打开在调色面板侧边的模块 id。 */
  moduleId?: string | null;
  /** 最近一次屏幕取色确认的颜色（HEX），用于面板重新显示时补齐同步。 */
  lastPickedHex?: string | null;
}

export interface ShortcutInfo {
  active: string | null;
  error: string | null;
  action: string | null;
}

export interface UpdateState {
  status: string;
  message: string;
  checkedAt: number | null;
}

export interface ShortcutDecl {
  action: string;
  label: string;
  default: string;
  global: boolean;
}

export interface PluginManifest {
  id: string;
  name: string;
  name_en?: string;
  version: string;
  description: string;
  author: string;
  category: PluginCategory;
  icon?: string;
  entry: string;
  api_version: string;
  permissions: string[];
  dependencies: { id: string; version: string }[];
  stage: "stable" | "planned";
  status_text?: string;
  shortcuts: ShortcutDecl[];
  compatibility: string[];
  frontend?: string;
  website?: string;
  changelog?: string;
  min_host_version?: string | null;
  capabilities?: string[];
}

export interface CommDelivered {
  pluginId: string;
  name: string;
}

export interface CommResult {
  ok: boolean;
  action: string;
  delivered: CommDelivered[];
  reason: string | null;
  message: string | null;
}

export interface PluginWindowInfo {
  label: string;
  pluginId: string;
  view: string;
  /** Caller-provided window identity (null for legacy single-instance windows). */
  key?: string | null;
}

/** Generic window options accepted by `plugin_window_open`. */
export interface PluginWindowOptions {
  key?: string;
  width?: number;
  height?: number;
  minWidth?: number;
  minHeight?: number;
  x?: number;
  y?: number;
  transparent?: boolean;
  decorations?: boolean;
  alwaysOnTop?: boolean;
  skipTaskbar?: boolean;
  resizable?: boolean;
  focused?: boolean;
  clickThrough?: boolean;
  backdrop?: boolean;
}

export interface PluginWindowOpenResult {
  label: string;
  reused: boolean;
}

/** Payload of the host broadcast `artkit://comm-message` after a plugin message is delivered. */
export interface CommEvent {
  action: string;
  payload: unknown;
  from: string;
  targetPluginId: string;
}

export type PluginState = "not_installed" | "enabled" | "disabled" | "crashed" | "planned";

export interface PluginInfo {
  manifest: PluginManifest;
  installed: boolean;
  installedVersion: string | null;
  enabled: boolean;
  running: boolean;
  hasUpdate: boolean;
  availableVersion: string | null;
  installPath: string | null;
  state: PluginState;
  sizeBytes: number | null;
  sha256: string | null;
  installedAt: number | null;
  error: string | null;
  dataDir: string | null;
  source: string | null;
  pid: number | null;
}

export interface Stats {
  historyCount: number;
  favoriteCount: number;
  folderCount: number;
  latestHex: string | null;
  paletteCount?: number;
  paletteColorCount?: number;
}

export interface FavoriteColor {
  id: number;
  folderId: number;
  folderName: string;
  hex: string;
  r: number;
  g: number;
  b: number;
  a: number;
  createdAt: number;
  name?: string;
  note?: string;
  category?: string;
  tags?: string;
}

export interface Bootstrap {
  appVersion: string;
  appTagline: string;
  settings: AppSettings;
  plugins: PluginInfo[];
  monitors: MonitorInfo[];
  dataDir: string;
  exeDir: string;
  storeDir: string;
  logsDir: string;
  pluginStoreDir: string;
  autostartEnabled: boolean;
  shortcut: ShortcutInfo;
  shortcuts?: HotkeyBinding[];
  updateState: UpdateState;
  platform: string;
}

export interface HistoryEntry {
  id: number;
  r: number;
  g: number;
  b: number;
  a: number;
  hex: string;
  createdAt: number;
  favorite: boolean;
  source?: string;
  sourceImage?: string;
  name?: string;
}

export interface Folder {
  id: number;
  name: string;
  colorCount: number;
  createdAt: number;
}

/** Outcome of auto-applying the picked colour to the current drawing application. */
export interface AutoApplyInfo {
  /** applied | not_running | not_connected | failed | clipboard_only */
  status: "applied" | "not_running" | "not_connected" | "failed" | "clipboard_only" | string;
  applied: boolean;
  partial?: boolean;
  verified?: boolean;
  clipboard: boolean;
  fallback?: string;
  hex?: string;
  message?: string;
  targetAdapter?: string;
  targetName?: string;
  targetPid?: number | null;
  processName?: string;
  reasonCode?: string;
  targets?: string[];
  results?: Array<{
    id?: string;
    adapterId?: string;
    ok?: boolean;
    status?: string;
    verified?: boolean;
    applied?: boolean;
    sent?: boolean;
    message?: string | null;
    error?: string | null;
    mode?: string;
  }>;
}

export interface PickedPayload {
  color: ColorInfo;
  hex: string;
  formatted: string;
  format: string;
  formatLabel: string;
  copied: boolean;
  favorite: boolean;
  saved: boolean;
  source: string;
  pickedAt: number;
  theme?: "dark" | "light";
  scale?: number;
  autoClose?: boolean;
  foregroundPid?: number | null;
  autoApply?: AutoApplyInfo;
}

export interface SessionPayload {
  active: boolean;
  monitorIndex?: number;
  monitor?: MonitorInfo | null;
  cursor?: [number, number] | null;
  options?: {
    zoom: number;
    sizeScale: number;
    sizeLabel: string;
    patchRadius: number;
  };
}

export interface ProbeResult {
  x: number;
  y: number;
  rgba: [number, number, number, number];
  hex: string;
  grid: { width: number; height: number; pixels: number[] };
}

export type PageKey =
  | "home"
  | "plugin-center"
  | "my-plugins"
  | "tool"
  | "shortcuts"
  | "settings"
  | "about";

export type ToastKind = "success" | "error" | "info";