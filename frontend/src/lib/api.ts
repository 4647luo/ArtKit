import { invoke } from "@tauri-apps/api/core";
import type {
  AppSettings,
  Bootstrap,
  CommResult,
  HotkeyBinding,
  PickedPayload,
  PaletteState,
  PluginInfo,
  PluginWindowInfo,
  PluginWindowOpenResult,
  PluginWindowOptions,
  ProbeResult,
  SessionPayload,
  ShortcutInfo,
} from "@/types";

/** High-precision epoch milliseconds compatible with Rust `SystemTime` epoch values. */
export const perfNowMs = (): number => performance.timeOrigin + performance.now();

export interface SettingsUpdateResult {
  settings: AppSettings;
  warnings: string[];
  shortcut: ShortcutInfo;
}

export interface ShortcutValidation {
  ok: boolean;
  normalized: string;
  message: string;
}

/**
 * ArtKit Host API — ONLY generic host capabilities live here.
 * Tool-specific RPC helpers (e.g. color picker) belong to their plugin's ui/ folder.
 */
export const api = {
  bootstrap: () => invoke<Bootstrap>("app_bootstrap"),
  updateSettings: (settings: AppSettings) => invoke<SettingsUpdateResult>("update_settings", { settings }),
  listPlugins: () => invoke<PluginInfo[]>("list_plugins"),
  /** removeData=false（默认）保留用户数据；true 时同时删除该功能的私有数据目录。 */
  uninstallPlugin: (id: string, removeData = false) => invoke<void>("plugin_uninstall", { id, removeData }),
  enablePlugin: (id: string) => invoke<PluginInfo>("plugin_enable", { id }),
  disablePlugin: (id: string) => invoke<PluginInfo>("plugin_disable", { id }),
  pluginInvoke: <T = unknown>(id: string, method: string, params?: unknown, timeoutMs?: number) =>
    invoke<T>("plugin_invoke", { id, method, params: params ?? null, timeoutMs: timeoutMs ?? null }),
  /** 通过宿主功能通信服务向其他功能发送消息（如 OPEN_REFERENCE_IMAGE）。 */
  commSend: (from: string | null, action: string, payload?: unknown) =>
    invoke<CommResult>("comm_send", { from, action, payload: payload ?? null }),
  /**
   * 打开功能自己的浮动窗口（功能需声明 floating_window 权限）。
   * options 为通用窗口参数（key/width/height/x/y/clickThrough 等）；相同 plugin+view+key 会复用同一窗口。
   */
  pluginWindowOpen: (pluginId: string, view: string, params?: unknown, options?: Partial<PluginWindowOptions>) =>
    invoke<PluginWindowOpenResult>("plugin_window_open", { pluginId, view, params: params ?? null, options: options ?? null }),
  pluginWindowCmd: (label: string, cmd: string, params?: Record<string, unknown>) =>
    invoke<unknown>("plugin_window_cmd", { label, cmd, params: params ?? null }),
  pluginWindowList: (pluginId?: string) => invoke<PluginWindowInfo[]>("plugin_window_list", { pluginId: pluginId ?? null }),
  copyText: (text: string) => invoke<void>("copy_text", { text }),
  fetchPublicText: (url: string) => invoke<string>("fetch_public_text", { url }),
  // —— 取色会话（历史遗留的宿主适配层，见 docs/architecture-review.md「已知债务」）——
  pickerBegin: () => invoke<void>("picker_begin"),
  pickerProbe: async (x: number, y: number, eventMs?: number) => {
    const rpcSentAtMs = perfNowMs();
    const result = await invoke<ProbeResult>("picker_probe", {
      x,
      y,
      eventMs: eventMs ?? rpcSentAtMs,
      rpcSentAtMs,
    });
    return { ...result, clientRttMs: perfNowMs() - rpcSentAtMs };
  },
  pickerPreview: (x: number, y: number, eventMs?: number) =>
    invoke<{ ok?: boolean; hex?: string; queued?: boolean }>("picker_preview", { x, y, eventMs: eventMs ?? perfNowMs() }),
  pickerConfirm: (x: number, y: number, eventMs?: number) =>
    invoke<PickedPayload>("picker_confirm", { x, y, eventMs: eventMs ?? perfNowMs() }),
  pickerCancel: () => invoke<void>("picker_cancel"),
  pickerSessionInfo: () => invoke<SessionPayload>("picker_session_info"),
  resultHide: () => invoke<void>("result_hide"),
  resultPickup: () => invoke<PickedPayload | null>("result_pickup"),
  paletteGetState: () => invoke<PaletteState>("palette_get_state"),
  paletteOpen: () => invoke<PaletteState>("palette_open"),
  paletteHide: () => invoke<void>("palette_hide"),
  paletteSetPin: (mode: "hold" | "long") => invoke<PaletteState>("palette_set_pin", { mode }),
  paletteSetDrawingOnly: (enabled: boolean) => invoke<PaletteState>("palette_set_drawing_only", { enabled }),
  paletteSetAutoShowOnDrawing: (enabled: boolean) => invoke<PaletteState>("palette_set_auto_show_on_drawing", { enabled }),
  paletteSetAppearance: (opts: {
    theme?: "system" | "dark" | "light";
    customLayout?: boolean;
    background?: "solid" | "blur" | "glass" | "transparent";
    followAnchor?: "auto" | "right" | "left" | "above" | "below";
    openPosition?: "last" | "cursor";
  }) => invoke<PaletteState>("palette_set_appearance", opts),
  paletteSetLayout: (left: string[], right: string[]) =>
    invoke<PaletteState>("palette_set_layout", { left, right }),
  paletteSavePreset: (name: string) => invoke<PaletteState>("palette_save_preset", { name }),
  paletteDeletePreset: (id: string) => invoke<PaletteState>("palette_delete_preset", { id }),
  paletteApplyPreset: (id: string) => invoke<PaletteState>("palette_apply_preset", { id }),
  paletteSetLiveSync: (enabled: boolean) => invoke<PaletteState>("palette_set_live_sync", { enabled }),
  paletteSetSize: (width?: number, height?: number) => invoke<PaletteState>("palette_set_size", { width: width ?? null, height: height ?? null }),
  paletteMarkReady: () => invoke<void>("palette_mark_ready"),
  paletteOpenModule: (moduleId: string, width?: number, height?: number) =>
    invoke<{ moduleId: string; side: string; width: number; height: number }>("palette_open_module", {
      moduleId,
      width: width ?? null,
      height: height ?? null,
    }),
  paletteResizeModule: (width: number, height: number) =>
    invoke<{ side?: string; width?: number; height?: number }>("palette_resize_module", { width, height }),
  paletteCloseModule: () => invoke<PaletteState>("palette_close_module"),
  paletteSaveBounds: () => invoke<void>("palette_save_bounds"),
  paletteFocusMain: () => invoke<void>("palette_focus_main"),
  openMainPage: (page: string, params?: unknown) => invoke<void>("open_main_page", { page, params: params ?? null }),
  openDir: (kind: string) => invoke<void>("open_dir", { kind }),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  /** 生成脱敏的问题反馈日志文件，返回文件绝对路径。 */
  prepareFeedbackLog: (extra?: string) => invoke<string>("prepare_feedback_log", { extra: extra ?? null }),
  /** 生成脱敏反馈日志并另存到用户选择的路径。 */
  exportFeedbackLog: (extra: string | undefined, dest: string) =>
    invoke<string>("export_feedback_log", { extra: extra ?? null, dest }),
  openPathInExplorer: (path: string) => invoke<void>("open_path_in_explorer", { path }),
  /** 删除应用：退出后清理安装目录、快捷方式与卸载注册表项；removeData 为 true 时同时删除用户数据。 */
  uninstallApp: (removeData: boolean) => invoke<void>("uninstall_app", { removeData }),
  dialogOpenFolder: (title?: string) => invoke<string | null>("dialog_open_folder", { title: title ?? null }),
  validateShortcut: (shortcut: string) => invoke<ShortcutValidation>("validate_shortcut", { shortcut }),
  listShortcuts: () => invoke<HotkeyBinding[]>("list_shortcuts"),
  setPluginShortcut: (pluginId: string, action: string, shortcut: string) =>
    invoke<HotkeyBinding[]>("set_plugin_shortcut", { pluginId, action, shortcut }),
  dialogOpenFile: (title?: string, extensions?: string[]) =>
    invoke<string | null>("dialog_open_file", { title: title ?? null, extensions: extensions ?? null }),
  dialogOpenFiles: (title?: string, extensions?: string[]) =>
    invoke<string[]>("dialog_open_files", { title: title ?? null, extensions: extensions ?? null }),
  dialogSaveFile: (title?: string, defaultName?: string, extensions?: string[]) =>
    invoke<string | null>("dialog_save_file", { title: title ?? null, defaultName: defaultName ?? null, extensions: extensions ?? null }),
};

export function errText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e && typeof e === "object" && "message" in e) return String((e as { message: unknown }).message);
  return String(e);
}