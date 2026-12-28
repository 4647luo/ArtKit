import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

export interface PluginOption {
  id: string;
  folder: string;
  name: string;
  nameEn: string | null;
  description: string;
  version: string;
  author: string;
  category: string;
  categoryLabel: string;
  stage: "stable" | "planned";
  statusText: string | null;
  recommended: boolean;
  installed: boolean;
  installedVersion: string | null;
  updateAvailable: boolean;
  installedNewer: boolean;
  defaultSelected: boolean;
  sizeBytes: number;
  permissions: string[];
  shortcutDefault: string | null;
}

export interface InitInfo {
  appVersion: string;
  payloadReady: boolean;
  payloadVersion: string | null;
  payloadBuiltAt: string | null;
  uninstallMode: boolean;
  uninstallDir: string | null;
  uninstallVersion: string | null;
  defaultDir: string;
  existingDir: string | null;
  existingVersion: string | null;
  userDataDir: string;
  userDataExists: boolean;
  plugins: PluginOption[];
  coreBytes: number;
  freeBytes: number;
  isUpgrade: boolean;
  coreUpdateAvailable: boolean;
  installedFeatureNames: string[];
}

export interface DirStatus {
  path: string;
  valid: boolean;
  exists: boolean;
  isNonEmpty: boolean;
  freeBytes: number;
  message: string;
}

export interface InstallResult {
  ok: boolean;
  dir: string;
  installedFeatures: string[];
  updatedFeatures: string[];
  version: string;
  elapsedMs: number;
  launched: boolean;
  bytesWritten: number;
}

export interface UninstallResult {
  ok: boolean;
  dir: string;
  removedUserData: boolean;
  message: string;
}

export interface Progress {
  percent: number;
  stage: string;
  message: string;
}

export const api = {
  init: () => invoke<InitInfo>("installer_init"),
  checkDir: (path: string) => invoke<DirStatus>("installer_check_dir", { path }),
  requiredBytes: (pluginIds: string[]) => invoke<number>("installer_required_bytes", { pluginIds }),
  run: (args: { dir: string; plugins: string[]; desktopShortcut: boolean; createShortcuts: boolean; launchAfter: boolean; language: string }) =>
    invoke<InstallResult>("installer_run", args),
  uninstall: (args: { dir: string | null; removeUserData: boolean }) => invoke<UninstallResult>("installer_uninstall", args),
  launch: (dir: string) => invoke<void>("installer_launch", { dir }),
  close: () => invoke<void>("installer_close"),
  pickFolder: async (defaultPath?: string, title = "选择 ArtKit 安装位置") => {
    const picked = await open({ directory: true, multiple: false, defaultPath, title });
    return typeof picked === "string" ? picked : null;
  },
  systemLocale: () => invoke<string>("installer_system_locale"),
};

export function onProgress(cb: (p: Progress) => void): Promise<UnlistenFn> {
  return listen<Progress>("installer://progress", (e) => cb(e.payload));
}

export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0 MB";
  const mb = n / (1024 * 1024);
  if (mb >= 1024) return `${(mb / 1024).toFixed(2)} GB`;
  if (mb >= 10) return `${mb.toFixed(1)} MB`;
  return `${mb.toFixed(2)} MB`;
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  return `${(ms / 1000).toFixed(1)} 秒`;
}

export const PERMISSION_LABELS: Record<string, string> = {
  screen_capture: "屏幕捕获",
  clipboard: "剪贴板",
  global_shortcut: "全局快捷键",
  storage: "本地存储",
  overlay_window: "遮罩窗口",
  file_dialog: "文件对话框",
  file_write: "下载与保存",
  network: "联网访问",
  floating_window: "悬浮窗口",
  click_through: "鼠标穿透",
  plugin_comm: "功能通信",
};