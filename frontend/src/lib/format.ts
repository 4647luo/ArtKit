import type { PluginCategory, PluginInfo } from "@/types";

export function hexToRgb(hex: string): [number, number, number] {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex.trim());
  if (!m) return [0, 0, 0];
  const n = parseInt(m[1], 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

export function rgbToHex(r: number, g: number, b: number): string {
  const c = (v: number) => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, "0").toUpperCase();
  return `#${c(r)}${c(g)}${c(b)}`;
}

/** Perceived luminance 0..1 (sRGB weights). */
export function luminance(hex: string): number {
  const [r, g, b] = hexToRgb(hex).map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** Readable text color on top of a swatch. */
export function textOn(hex: string): "#0B0D12" | "#FFFFFF" {
  return luminance(hex) > 0.42 ? "#0B0D12" : "#FFFFFF";
}

function pad(n: number): string {
  return n.toString().padStart(2, "0");
}

export function formatTime(ms: number | null | undefined): string {
  if (!ms) return "—";
  const d = new Date(ms);
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (sameDay) return `今天 ${hm}`;
  const yesterday = new Date(now.getTime() - 86400000);
  if (d.toDateString() === yesterday.toDateString()) return `昨天 ${hm}`;
  const y = d.getFullYear() === now.getFullYear() ? "" : `${d.getFullYear()}-`;
  return `${y}${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${hm}`;
}

export function formatBytes(n: number | null | undefined): string {
  if (n == null) return "—";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(2)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

export const CATEGORY_LABEL: Record<PluginCategory, string> = {
  color: "颜色工具",
  painting: "绘画辅助",
  image: "图片工具",
  productivity: "效率工具",
};

export const PERMISSION_INFO: Record<string, { label: string; desc: string }> = {
  screen_capture: { label: "屏幕捕获", desc: "读取屏幕显示像素用于取色，不会保存或上传画面" },
  clipboard: { label: "剪贴板", desc: "读取或写入系统剪贴板" },
  global_shortcut: { label: "全局快捷键", desc: "在任意软件前台时响应功能声明的全局快捷键" },
  storage: { label: "本地存储", desc: "在功能自己的私有数据目录中保存数据（SQLite 等）" },
  overlay_window: { label: "取色遮罩窗口", desc: "显示全屏取色遮罩、放大镜与结果面板" },
  file_write: { label: "下载与保存", desc: "把下载的图片或导出文件写入功能私有数据目录" },
  file_dialog: { label: "文件选择", desc: "打开系统的打开 / 保存文件对话框" },
  network: { label: "联网访问", desc: "访问互联网上的公开图片搜索接口并下载图片" },
  floating_window: { label: "悬浮窗口", desc: "创建由铜锣烧工具箱管理的透明悬浮窗口（参考画板等）" },
  click_through: { label: "鼠标穿透", desc: "让悬浮窗口开启鼠标穿透，点击直接作用于下方的绘图软件" },
  plugin_comm: { label: "功能通信", desc: "通过 ArtKit 功能通信服务向其他功能发送消息，不直接调用对方内部代码" },
};

/** Human readable capability labels (declared in manifest.capabilities). */
export const CAPABILITY_LABEL: Record<string, string> = {
  "color.pick": "屏幕取色",
  "color.history": "颜色历史与收藏",
  "search.images": "联网图片搜索",
  "library.references": "本地参考图库",
  "board.reference.open": "打开参考图画板",
};

export function capabilityLabel(key: string): string {
  return CAPABILITY_LABEL[key] ?? key;
}

export function permissionInfo(key: string): { label: string; desc: string } {
  return PERMISSION_INFO[key] ?? { label: key, desc: "功能声明的自定义权限" };
}

/** Human readable status for a plugin card. */
export function pluginStateBadge(p: PluginInfo): { text: string; tone: "ok" | "muted" | "warn" | "danger" | "accent" } {
  switch (p.state) {
    case "planned":
      return { text: "即将推出", tone: "muted" };
    case "enabled":
      return { text: p.running ? "运行中" : "已启用", tone: "ok" };
    case "disabled":
      return { text: "已禁用", tone: "warn" };
    case "crashed":
      return { text: "异常", tone: "danger" };
    default:
      return p.manifest.stage === "stable" ? { text: "可安装", tone: "accent" } : { text: "即将推出", tone: "muted" };
  }
}

export function clampText(s: string, n: number): string {
  return s.length > n ? `${s.slice(0, n)}…` : s;
}

export function isHexInput(s: string): boolean {
  return /^#?[0-9a-fA-F]{6}$/.test(s.trim());
}

export function normalizeHex(s: string): string {
  const t = s.trim().replace(/^#/, "");
  return `#${t.toUpperCase()}`;
}