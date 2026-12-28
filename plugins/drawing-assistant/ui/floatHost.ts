// Helpers that translate Drawing Assistant backend state into generic host
// floating windows (single-image `float` windows and `guides` overlay windows).
// Only generic host window APIs are used here (plugin_window_open / _cmd / _list).
import { api, errText } from "@/plugin-sdk";
import type { MonitorInfo, PluginWindowInfo } from "@/plugin-sdk";
import { DA_PLUGIN_ID, da, type FloatItem, type GuidesConfig } from "./da";

export const FLOAT_VIEW = "float";
export const GUIDES_VIEW = "guides";

export function floatWindowKey(id: string): string {
  return id;
}

export function guideWindowKey(monitorIndex: number): string {
  return `mon${monitorIndex}`;
}

/** Opens (or focuses) the independent floating window of a float record. */
export async function ensureFloatWindow(f: FloatItem): Promise<{ label: string; reused: boolean }> {
  const opts: Record<string, unknown> = {
    key: floatWindowKey(f.id),
    width: Math.max(160, f.winW ?? 480),
    height: Math.max(120, f.winH ?? 420),
    minWidth: 160,
    minHeight: 120,
    transparent: true,
    alwaysOnTop: f.alwaysOnTop !== false,
    skipTaskbar: true,
    resizable: true,
    // 穿透状态不随窗口恢复而自动开启，避免出现无法操作的窗口；运行中可在工具栏切换。
    clickThrough: false,
  };
  if (typeof f.winX === "number" && typeof f.winY === "number") {
    opts.x = f.winX;
    opts.y = f.winY;
  }
  const res = await api.pluginWindowOpen(DA_PLUGIN_ID, FLOAT_VIEW, { id: f.id }, opts as never);
  return { label: res.label, reused: res.reused };
}

/**
 * Opens every float id queued by the backend (bus message / restored layout).
 * `waitMs` > 0 retries briefly: the host broadcasts the comm message right after
 * handing it to the plugin process, so the backend may not have queued the ids yet.
 */
export async function openPendingFloatWindows(waitMs = 0): Promise<number> {
  const deadline = Date.now() + Math.max(0, waitMs);
  let ids: string[] = [];
  for (;;) {
    try {
      ids = (await da.floatTakePending()).ids ?? [];
    } catch {
      ids = [];
    }
    if (ids.length > 0 || Date.now() >= deadline) break;
    await new Promise((r) => setTimeout(r, 160));
  }
  let opened = 0;
  for (const id of ids) {
    try {
      const { float } = await da.floatGet(id);
      await ensureFloatWindow(float);
      opened += 1;
    } catch {
      /* skip broken records; the tool page shows the error when the user retries */
    }
  }
  return opened;
}

/** Resolves which monitors should host a guide overlay for the current config. */
export function targetMonitors(guides: GuidesConfig, monitors: MonitorInfo[]): Array<{ index: number; monitor: MonitorInfo }> {
  if (!guides.visible) return [];
  const all = monitors.map((m, index) => ({ index, monitor: m }));
  if (all.length === 0) return [];
  if (guides.display === "primary") {
    const p = all.find((x) => x.monitor.isPrimary);
    return p ? [p] : [all[0]];
  }
  if (guides.display.startsWith("m")) {
    const idx = Number(guides.display.slice(1));
    const hit = all.find((x) => x.index === idx);
    return hit ? [hit] : [all[0]];
  }
  return all;
}

/**
 * Synchronises the transparent guide overlay windows with the saved settings:
 * opens/moves one full-monitor click-through window per target display and
 * closes overlays that are no longer needed.
 */
export async function syncGuideWindows(): Promise<{ opened: number; closed: number; error: string | null }> {
  let opened = 0;
  let closed = 0;
  let error: string | null = null;
  let guides: GuidesConfig;
  try {
    guides = (await da.guidesGet()).guides;
  } catch (e) {
    return { opened, closed, error: errText(e) };
  }
  let monitors: MonitorInfo[] = [];
  try {
    monitors = (await api.bootstrap()).monitors ?? [];
  } catch (e) {
    error = `读取显示器信息失败：${errText(e)}`;
  }
  const targets = targetMonitors(guides, monitors);
  const desiredKeys = new Set(targets.map((t) => guideWindowKey(t.index)));
  let wins: PluginWindowInfo[] = [];
  try {
    wins = await api.pluginWindowList(DA_PLUGIN_ID);
  } catch {
    wins = [];
  }
  for (const w of wins) {
    if (w.view !== GUIDES_VIEW) continue;
    if (!w.key || !desiredKeys.has(w.key)) {
      try {
        await api.pluginWindowCmd(w.label, "close", {});
        closed += 1;
      } catch {
        /* window already gone */
      }
    }
  }
  for (const { index, monitor } of targets) {
    const key = guideWindowKey(index);
    const existing = wins.find((w) => w.view === GUIDES_VIEW && w.key === key);
    const scale = monitor.scaleFactor > 0 ? monitor.scaleFactor : 1;
    try {
      let label: string;
      if (existing) {
        label = existing.label;
      } else {
        const res = await api.pluginWindowOpen(
          DA_PLUGIN_ID,
          GUIDES_VIEW,
          { monitor: index },
          {
            key,
            // 先按逻辑像素近似定位，随后用物理像素精确铺满显示器（适配混合 DPI 多屏）。
            x: monitor.x / scale,
            y: monitor.y / scale,
            width: Math.max(64, monitor.width / scale),
            height: Math.max(48, monitor.height / scale),
            minWidth: 64,
            minHeight: 48,
            transparent: true,
            alwaysOnTop: true,
            skipTaskbar: true,
            resizable: false,
            focused: false,
            clickThrough: true,
          },
        );
        label = res.label;
        opened += 1;
      }
      await api.pluginWindowCmd(label, "setPhysicalBounds", {
        x: monitor.x,
        y: monitor.y,
        width: monitor.width,
        height: monitor.height,
      });
      await api.pluginWindowCmd(label, "setAlwaysOnTop", { enabled: true });
      await api.pluginWindowCmd(label, "setClickThrough", { enabled: true });
    } catch (e) {
      error = `打开辅助线覆盖窗口失败：${errText(e)}`;
    }
  }
  return { opened, closed, error };
}

/** Toggles guide visibility from a global shortcut handler. */
export async function toggleGuidesVisibility(): Promise<boolean | null> {
  try {
    const { guides } = await da.guidesGet();
    const next = !guides.visible;
    await da.guidesSet({ visible: next });
    await syncGuideWindows();
    return next;
  } catch {
    return null;
  }
}