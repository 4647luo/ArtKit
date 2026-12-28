import { api } from "@/plugin-sdk";
import type { AutoApplyInfo } from "@/plugin-sdk";

/** Color Picker 功能 ID（极简版 v3）。 */
export const COLOR_PICKER_ID = "com.artkit.color-picker";

/** 调用取色器功能后端的 JSON-RPC 方法。 */
export async function cp<T = unknown>(method: string, params?: unknown): Promise<T> {
  return (await api.pluginInvoke<unknown>(COLOR_PICKER_ID, method, params ?? {})) as T;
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
}

export interface HistoryListResult {
  entries: HistoryEntry[];
  total: number;
}

export interface AdapterStatus {
  id: string;
  name?: string;
  state?: string;
  connected?: boolean;
  paired?: boolean;
  message?: string | null;
  verificationNote?: string;
  version?: string | null;
  installed?: boolean;
  appInstalled?: boolean;
  enabled?: boolean;
  running?: boolean;
  extensionDir?: string;
  targetPid?: number | null;
  pids?: number[];
  driverAvailable?: boolean;
  fallback?: string;
  instances?: Array<{ pid: number; foreground?: boolean; connected?: boolean }>;
}

export interface SoftwareStatuses {
  adapters: AdapterStatus[];
}

/** 绘画软件外部改色事件（`software.poll` 返回并同时通过插件事件 `link.color` 广播）。 */
export interface LinkColorChange {
  eventId?: string;
  sourceAdapter?: string;
  adapter?: string;
  slot?: string;
  color?: { hex?: string; r: number; g: number; b: number; bgHex?: string; active?: number };
  hex?: string;
}

export interface SoftwarePollResult {
  ok?: boolean;
  changes?: LinkColorChange[];
  adapters?: AdapterStatus[];
  /** 当前前台绘画软件的实时颜色快照（用于调色面板首次挂载时对齐软件当前色）。 */
  current?: {
    adapter: string;
    hex?: string;
    snapshot?: {
      fg?: { r: number; g: number; b: number; hex?: string; transparent?: boolean };
      bg?: { r: number; g: number; b: number; hex?: string; transparent?: boolean };
      active?: number;
    };
  } | null;
}

/** 把 `software.poll` 的变更事件归一化为 RGB 与 HEX（取前景色）。 */
export function changeToColor(ch: LinkColorChange | null | undefined): { r: number; g: number; b: number; hex: string; adapterId: string } | null {
  if (!ch) return null;
  const c = ch.color;
  let r: number | undefined;
  let g: number | undefined;
  let b: number | undefined;
  let hex = "";
  if (c && Number.isFinite(c.r) && Number.isFinite(c.g) && Number.isFinite(c.b)) {
    r = c.r;
    g = c.g;
    b = c.b;
    hex = (c.hex || ch.hex || "").toUpperCase();
  } else if (ch.hex) {
    const m = /^#?([0-9a-fA-F]{6})$/.exec(ch.hex.trim());
    if (m) {
      const n = parseInt(m[1], 16);
      r = (n >> 16) & 255;
      g = (n >> 8) & 255;
      b = n & 255;
      hex = `#${m[1].toUpperCase()}`;
    }
  }
  if (r === undefined || g === undefined || b === undefined) return null;
  if (!hex) hex = `#${[r, g, b].map((v) => v.toString(16).padStart(2, "0")).join("").toUpperCase()}`;
  const adapterId = (ch.sourceAdapter || (ch.adapter ? `external:${ch.adapter}` : "")).replace(/^external:/, "");
  return { r, g, b, hex, adapterId };
}

export interface WriteOutcome {
  adapter?: string;
  adapterId?: string;
  id?: string;
  ok?: boolean;
  status?: string;
  verified?: boolean;
  applied?: boolean;
  sent?: boolean;
  message?: string | null;
  error?: string | null;
}

export interface WriteResult {
  ok?: boolean;
  operationId?: string;
  allSucceeded?: boolean;
  partialSuccess?: boolean;
  successfulAdapters?: string[];
  failedAdapters?: string[];
  results?: WriteOutcome[];
}

export function rgbText(r: number, g: number, b: number): string {
  return `${r}, ${g}, ${b}`;
}

export function isConnected(a: AdapterStatus): boolean {
  return !!a.connected || String(a.state ?? "").toLowerCase() === "connected";
}

export function adapterLabel(a: AdapterStatus): string {
  switch (a.id) {
    case "photoshop":
      return "Photoshop";
    case "csp":
      return "Clip Studio Paint";
    case "udm":
      return "优动漫 PAINT";
    case "sai2":
      return "PaintTool SAI 2";
    case "krita":
      return "Krita";
    case "hsjpro":
      return "画世界 Pro";
    case "sai1":
      return "PaintTool SAI 1";
    default:
      return (a.name ?? "").trim() || a.id;
  }
}

/** Human-readable connection state of one drawing-software adapter. */
export function adapterStateText(a: AdapterStatus): { text: string; tone: "ok" | "warn" | "muted" } {
  const state = String(a.state ?? "").toLowerCase();
  if (isConnected(a)) return { text: "已连接", tone: "ok" };
  if (a.id === "sai1") {
    return a.running
      ? { text: "仅复制 HEX（不支持直接写入）", tone: "warn" }
      : { text: "未运行 · 仅复制 HEX", tone: "muted" };
  }
  switch (state) {
    case "not_running":
      return { text: "未运行", tone: "muted" };
    case "not_installed":
      return { text: a.id === "photoshop" || a.id === "krita" ? "未安装桥接" : "未安装", tone: "muted" };
    case "not_paired":
      return { text: "未配对", tone: "warn" };
    case "paired_idle":
      return { text: "已配对 · 未连接", tone: "warn" };
    case "connecting":
    case "authenticating":
      return { text: "正在连接…", tone: "warn" };
    case "reconnecting":
      return { text: "正在重连…", tone: "warn" };
    case "authentication_failed":
      return { text: "配对已失效，请重新配对", tone: "warn" };
    case "protocol_error":
      return { text: "协议异常，请重新配对", tone: "warn" };
    case "waiting_panel":
    case "waiting_plugin":
      return { text: "已运行 · 等待桥接加载", tone: "warn" };
    case "waiting_view":
      return { text: "已启动 · 等待打开画布", tone: "warn" };
    case "plugin_disabled":
      return { text: a.id === "krita" ? "桥接未启用" : "已运行 · 功能未启用", tone: "warn" };
    case "attach_failed":
      return { text: "已运行 · 暂无法定位颜色槽", tone: "warn" };
    case "untested_version":
    case "driver_unavailable":
      return { text: "仅支持复制 HEX", tone: "warn" };
    case "unsupported_version":
      return { text: "已运行 · 无法识别颜色槽（仅复制 HEX）", tone: "warn" };
    case "needs_pairing":
    case "waiting_qr":
    case "disconnected":
      return { text: "未连接", tone: "warn" };
    case "unsupported":
      return { text: "仅复制 HEX（不支持直接写入）", tone: "warn" };
    default:
      return { text: a.message ? "未连接" : state || "未知", tone: "muted" };
  }
}

/** One-line setup hint so each app's install / connect requirement is clear at a glance. */
export function adapterSetupHint(a: AdapterStatus): string {
  // Photoshop 2020/21.x 的现代主页/新建文档组件可能失效（主页“新建”按钮无反应、Ctrl+N 无响应）。
  // 这是该版本 Photoshop 自身的已知问题，不是 ArtKit 占用焦点；连接正常时也给出一行可操作提示。
  if (a.id === "photoshop" && /^(20|21)\./.test(String(a.version ?? ""))) {
    return "PS 2020/21.x 提示：若主页「新建」按钮无反应或无法新建文件，请在「编辑 → 首选项 → 常规」勾选「使用旧版新建文档界面」并取消「自动显示主屏幕」，重启 Photoshop 即可解决。";
  }
  if (isConnected(a)) return "";
  const state = String(a.state ?? "").toLowerCase();
  switch (a.id) {
    case "photoshop": {
      if (state === "not_running") return "启动 Photoshop 后会自动通过 COM 连接，无需安装任何扩展";
      if (state === "not_installed" || state === "waiting_panel") {
        return "启动 Photoshop 后会自动通过 COM 连接；桥接扩展由 ArtKit 在后台自动安装/更新，写入后完全退出并重启 Photoshop 即可加载";
      }
      return "需要 Photoshop 与 ArtKit 权限一致（同为普通 / 管理员）";
    }
    case "csp":
      return state === "paired_idle" ? "已配对但当前未连接：点「配对」重新连接或重新扫码" : "CSP 顶部「连接智能手机」显示二维码后点「配对」";
    case "udm":
    case "sai2":
      if (state === "unsupported_version" || state === "attach_failed") {
        return "当前版本未能自动定位颜色槽：取色后 HEX 已复制，可在软件颜色框粘贴";
      }
      return "无需安装；启动软件并打开画布后自动连接";
    case "hsjpro": {
      if (state === "not_running") return "启动画世界 Pro 并打开画布后自动连接";
      if (state === "attach_failed") return "已检测到画世界 Pro，但暂未能定位颜色副本；请确认已打开画布、前景色可见，并与 ArtKit 权限一致";
      return "保持左侧颜色面板固定显示（默认已固定）可实时读取并回写前景色；颜色面板像素量化可能导致 ±2 色值误差";
    }
    case "krita": {
      if (state === "not_running") return "启动 Krita 并打开画布后自动连接";
      if (state === "not_installed") return "桥接由 ArtKit 在后台自动安装；写入后完全退出并重启 Krita 即可";
      if (state === "plugin_disabled") return "ArtKit 会自动写入启用开关，完全退出并重启 Krita 即可";
      if (state === "waiting_plugin") return "请完全退出并重新打开 Krita；若仍无效，在「设置 > 配置 Krita > Python 插件管理」勾选 ArtKit Color Bridge";
      if (state === "waiting_view") return "打开任意画布或图片后自动连接并双向同步颜色";
      return "Krita 5.2 及以上：支持前景/背景色双向实时同步";
    }
    default:
      return "";
  }
}

/** Adapters whose bridge extension can be installed from the status card. */
export function canInstallBridge(a: AdapterStatus): boolean {
  if (isConnected(a)) return false;
  const state = String(a.state ?? "").toLowerCase();
  if (a.id === "photoshop") return state === "not_installed" || state === "waiting_panel";
  if (a.id === "krita") {
    if (a.appInstalled === false) return false;
    return state === "not_installed" || state === "plugin_disabled" || state === "waiting_plugin";
  }
  return false;
}

export function bridgeButtonLabel(a: AdapterStatus): string {
  if (a.id === "krita" && String(a.state ?? "").toLowerCase() === "plugin_disabled") return "启用桥接";
  return a.installed ? "更新桥接" : "安装桥接";
}

export function installBridgeMethod(id: string): string {
  return id === "krita" ? "software.krita.install" : "software.ps.install";
}

export type ApplyTone = "ok" | "warn" | "error" | "muted";

export interface ApplyView {
  tone: ApplyTone;
  badge: string;
  title: string;
  detail: string;
}

/**
 * Translates the structured auto-apply outcome into honest Chinese copy. The clipboard copy
 * is never presented as an applied colour: only `applied` (read-back verified) gets the
 * green "已应用" treatment.
 */
export function describeApply(a: AutoApplyInfo | null | undefined): ApplyView | null {
  if (!a) return null;
  const name = (a.targetName || "").trim() || labelFromId(a.targetAdapter || "");
  const results = a.results ?? [];
  const okResults = results.filter((r) => r.verified);
  const failedResults = results.filter((r) => !r.verified);
  switch (a.status) {
    case "applied": {
      const title = a.message || (name ? `已应用到 ${name} 前景色` : "已应用到绘画软件前景色");
      const detail = okResults
        .map((r) => (r.message || "").trim())
        .filter((m) => m && m !== title)
        .join("；");
      return { tone: "ok", badge: "已应用", title, detail };
    }
    case "failed": {
      const title = a.partial
        ? `部分应用：${failedResults.length} 个软件写入失败`
        : name
          ? `应用到 ${name} 失败`
          : "应用到绘画软件失败";
      const detail = a.message || failedResults.map((r) => r.error || r.message || "").join("；");
      return { tone: "error", badge: a.partial ? "部分失败" : "应用失败", title, detail };
    }
    case "not_running":
      return {
        tone: "warn",
        badge: "仅剪贴板",
        title: "仅复制到剪贴板，尚未应用",
        detail: a.message || "未检测到正在运行的绘画软件。",
      };
    case "not_connected":
      return {
        tone: "warn",
        badge: "仅剪贴板",
        title: name ? `仅复制到剪贴板，尚未应用到 ${name}` : "仅复制到剪贴板，尚未应用",
        detail: a.message || "绘画软件尚未与 ArtKit 连接。",
      };
    case "clipboard_only":
    default:
      return {
        tone: "muted",
        badge: "仅剪贴板",
        title: "仅复制到剪贴板，尚未应用",
        detail: a.message || "",
      };
  }
}

function labelFromId(id: string): string {
  switch (id) {
    case "photoshop":
      return "Photoshop";
    case "csp":
      return "Clip Studio Paint";
    case "udm":
      return "优动漫 PAINT";
    case "sai2":
      return "SAI2";
    case "krita":
      return "Krita";
    case "hsjpro":
      return "画世界 Pro";
    default:
      return id;
  }
}