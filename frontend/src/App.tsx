import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { AppProvider, useApp } from "@/hooks/useApp";
import { Sidebar } from "@/components/Sidebar";
import { Toaster } from "@/components/ui";
import { HomePage } from "@/pages/HomePage";
import { PluginGate } from "@/pages/PluginGate";
import { SettingsModal, type SettingsSection } from "@/components/SettingsModal";
import { UpdateDialog } from "@/components/UpdateDialog";
import { COMM_HANDLERS, PLUGIN_ACTION_HANDLERS, PLUGIN_WINDOW_VIEWS, TOOL_VIEWS, WINDOW_VIEWS } from "@/plugins/registry";
import { api, errText } from "@/lib/api";
import {
  checkForUpdates,
  loadSkippedVersion,
  saveSkippedVersion,
  updateDownloadTarget,
  type UpdateRelease,
} from "@/lib/updates";
import type { CommEvent } from "@/types";

function ToolPage({ pluginId }: { pluginId: string | null }) {
  const { plugins } = useApp();
  const view = pluginId ? TOOL_VIEWS[pluginId] : undefined;
  const plugin = pluginId ? plugins.find((p) => p.manifest.id === pluginId) : undefined;

  if (!pluginId || !plugin) {
    return (
      <PluginGate
        pluginId={pluginId ?? ""}
        title="未找到该工具"
        subtitle="它可能已经被卸载，或者还没有安装。"
      />
    );
  }
  if (!plugin.installed || !plugin.enabled) {
    return <PluginGate pluginId={pluginId} />;
  }
  if (!view) {
    return (
      <PluginGate
        pluginId={pluginId}
        title={plugin.manifest.name}
        subtitle="该功能没有注册可在主窗口中打开的工具页面（它可能是一个后台功能或只提供浮动窗口）。"
      />
    );
  }
  const View = view.Component;
  return <View />;
}

function MainShell() {
  const { ready, appVersion, page, pageParams, navigate, toast } = useApp();
  const [autoSaveReminder, setAutoSaveReminder] = useState<{ targetMs: number; text: string } | null>(null);
  const shownReminderRef = useRef<number>(0);
  const [updateRelease, setUpdateRelease] = useState<UpdateRelease | null>(null);
  const updateCheckedRef = useRef(false);

  // 启动后检查一次 GitHub Release 最新版本；有新版本且未被「本版本不提醒」时弹窗提示。
  useEffect(() => {
    if (!ready || !appVersion || updateCheckedRef.current) return;
    updateCheckedRef.current = true;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void checkForUpdates(appVersion)
        .then((res) => {
          if (cancelled || res.status !== "available" || !res.release) return;
          if (loadSkippedVersion() === res.release.version) return;
          setUpdateRelease(res.release);
        })
        .catch(() => undefined);
    }, 1200);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [ready, appVersion]);

  const handleUpdateNow = async () => {
    if (!updateRelease) return;
    const target = updateDownloadTarget(updateRelease);
    try {
      await api.openUrl(target);
      toast(
        "success",
        updateRelease.downloadUrl
          ? `已打开安装包下载链接，下载完成后运行即可更新到 v${updateRelease.version}`
          : `已打开 GitHub Releases 页面，请下载 v${updateRelease.version} 安装包`,
      );
      setUpdateRelease(null);
    } catch (e) {
      toast("error", `打开更新链接失败：${errText(e)}`);
    }
  };

  const handleSkipUpdateVersion = () => {
    if (!updateRelease) return;
    saveSkippedVersion(updateRelease.version);
    toast("info", `已设置 v${updateRelease.version} 不再提醒`);
    setUpdateRelease(null);
  };

  // 自动保存「保存前提醒」：每 5 秒读取一次自动保存状态，进入提醒窗口后在右下角弹出提示（同一轮只弹一次）。
  useEffect(() => {
    let stopped = false;
    const tick = async () => {
      try {
        const s = await api.pluginInvoke<{
          reminderDue?: boolean;
          nextSaveEpochMs?: number;
          nextSaveInSeconds?: number;
        }>("com.artkit.auto-save", "autosave.state", {});
        if (stopped || !s?.reminderDue || !s.nextSaveEpochMs) return;
        if (shownReminderRef.current === s.nextSaveEpochMs) return;
        shownReminderRef.current = s.nextSaveEpochMs;
        const sec = Math.max(0, Number(s.nextSaveInSeconds ?? 0));
        const mins = Math.max(1, Math.ceil(sec / 60));
        setAutoSaveReminder({
          targetMs: s.nextSaveEpochMs,
          text: `自动保存将在约 ${mins} 分钟后执行，请提前确认绘画软件已打开画布并留意可能出现的保存对话框。`,
        });
      } catch {
        /* 自动保存功能未安装或尚未就绪时忽略 */
      }
    };
    void tick();
    const timer = window.setInterval(() => void tick(), 5000);
    return () => {
      stopped = true;
      window.clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    if (!autoSaveReminder) return;
    const timer = window.setTimeout(() => setAutoSaveReminder(null), 15000);
    return () => window.clearTimeout(timer);
  }, [autoSaveReminder]);

  // Plugin-bus broadcasts: let the target plugin's contribution react (e.g. open its board window).
  useEffect(() => {
    let off: (() => void) | undefined;
    void listen<CommEvent>("artkit://comm-message", (e) => {
      const p = e.payload;
      const handler = p?.targetPluginId ? COMM_HANDLERS[p.targetPluginId] : undefined;
      if (handler) void Promise.resolve(handler(p)).catch(() => undefined);
    }).then((fn) => (off = fn));
    return () => off?.();
  }, []);

  // 全局插件快捷键：分发给插件注册的快捷动作处理器。
  useEffect(() => {
    let off: (() => void) | undefined;
    void listen<{ pluginId?: string; action?: string }>("artkit://plugin-action", (e) => {
      const p = e.payload;
      const handler = p?.pluginId ? PLUGIN_ACTION_HANDLERS[p.pluginId] : undefined;
      if (handler && p?.action) {
        void Promise.resolve(handler(p.action)).catch((e) => toast("error", `快捷操作失败：${errText(e)}`));
      }
    }).then((fn) => (off = fn));
    return () => off?.();
  }, [toast]);

  // 性能优化功能的智能资源调度通知：绘画软件高负载时自动关闭主界面动画/毛玻璃等渲染开销。
  useEffect(() => {
    let off: (() => void) | undefined;
    const clear = () => {
      delete document.documentElement.dataset.pressure;
    };
    void listen<{ pluginId?: string; event?: string; data?: { active?: boolean } }>("artkit://plugin-event", (e) => {
      const p = e.payload;
      if (p?.pluginId !== "com.artkit.brush-boost" || p?.event !== "perf.pressure") return;
      if (p.data?.active) document.documentElement.dataset.pressure = "on";
      else clear();
    })
      .then((fn) => (off = fn))
      .catch(() => undefined);
    return () => {
      off?.();
      clear();
    };
  }, []);

  const toolPluginId = useMemo(() => {
    const p = pageParams as { pluginId?: string } | null;
    return p && typeof p === "object" && "pluginId" in p ? (p.pluginId ?? null) : null;
  }, [pageParams]);

  const fullBleed = page === "tool" && !!toolPluginId && !!TOOL_VIEWS[toolPluginId]?.fullBleed;

  // 设置、快捷键、关于都收进同一个分类设置弹窗，底层保留首页内容。
  const settingsOpen = page === "settings" || page === "shortcuts" || page === "about";
  const requestedSection = (pageParams as { section?: SettingsSection } | null)?.section;
  const settingsSection: SettingsSection =
    page === "about"
      ? "about"
      : page === "shortcuts"
        ? "features"
        : requestedSection === "features" || requestedSection === "about" || requestedSection === "support" || requestedSection === "general"
          ? requestedSection
          : "general";
  const settingsToolId =
    page === "settings" ? ((pageParams as { pluginId?: string } | null)?.pluginId ?? null) : null;

  return (
    <div className="flex h-full w-full overflow-hidden bg-background text-foreground">
      <Sidebar />
      <main className={fullBleed ? "min-w-0 flex-1 overflow-hidden" : "min-w-0 flex-1 overflow-y-auto"}>
        {fullBleed ? (
          <div className="h-full w-full">
            <ToolPage pluginId={toolPluginId} />
          </div>
        ) : (
          <div className="mx-auto w-full max-w-[1100px] px-7 pb-10 pt-6">
            {!settingsOpen && (page === "home" || page === "plugin-center") && (
              <HomePage params={pageParams as { focus?: string } | null} />
            )}
            {!settingsOpen && page === "my-plugins" && <HomePage />}
            {!settingsOpen && page === "tool" && <ToolPage pluginId={toolPluginId} />}
            {settingsOpen && <HomePage params={pageParams as { focus?: string } | null} />}
          </div>
        )}
      </main>
      {settingsOpen && (
        <SettingsModal initialSection={settingsSection} initialToolId={settingsToolId} onClose={() => navigate("home")} />
      )}
      {autoSaveReminder && (
        <div className="fixed bottom-5 right-5 z-[9999] w-[340px] rounded-xl border border-border bg-surface p-4 shadow-2xl">
          <div className="flex items-start gap-3">
            <div className="mt-0.5 h-8 w-8 shrink-0 rounded-lg bg-emerald-500/15 text-center text-[17px] leading-8">💾</div>
            <div className="min-w-0 flex-1">
              <div className="text-[13.5px] font-semibold text-foreground">自动保存提醒</div>
              <div className="mt-1 text-[12px] leading-5 text-muted">{autoSaveReminder.text}</div>
              <div className="mt-2.5 flex justify-end gap-2">
                <button
                  type="button"
                  onClick={() => setAutoSaveReminder(null)}
                  className="rounded-lg border border-border px-2.5 py-1 text-[11.5px] text-muted hover:text-foreground"
                >
                  知道了
                </button>
              </div>
            </div>
          </div>
        </div>
      )}
      <UpdateDialog
        open={!!updateRelease}
        release={updateRelease}
        currentVersion={appVersion}
        onClose={() => setUpdateRelease(null)}
        onSkip={handleSkipUpdateVersion}
        onUpdate={() => void handleUpdateNow()}
      />
      <Toaster />
    </div>
  );
}

/** Floating plugin window created by the host (label starts with "pw-"); plugin/view/key come from the injected __ARTKIT_PLUGIN_WINDOW__ object (query string kept only as legacy fallback). */
function PluginWindowHost() {
  const qs = new URLSearchParams(window.location.search);
  // 宿主通过初始化脚本注入路由（Windows WebView2 上比查询串更可靠），旧查询串保留为兜底。
  const injected = (
    window as unknown as {
      __ARTKIT_PLUGIN_WINDOW__?: { plugin?: string; view?: string; key?: string | null };
    }
  ).__ARTKIT_PLUGIN_WINDOW__;
  const plugin = injected?.plugin ?? qs.get("plugin") ?? "";
  const view = injected?.view ?? qs.get("view") ?? "";
  const key = `${plugin}:${view}`;
  const Comp = PLUGIN_WINDOW_VIEWS[key];
  if (!Comp) {
    return (
      <div className="flex h-full items-center justify-center bg-background p-6 text-center text-[13px] text-muted">
        未知的功能窗口（{key}）。请确认对应功能已安装并启用。
      </div>
    );
  }
  return <Comp />;
}

export default function App({ windowLabel }: { windowLabel: string }) {
  if (windowLabel === "result" || windowLabel === "palette" || windowLabel === "palette-module" || windowLabel.startsWith("overlay-")) {
    const key =
      windowLabel === "result"
        ? "result"
        : windowLabel === "palette"
          ? "palette"
          : windowLabel === "palette-module"
            ? "palette-module"
            : "overlay";
    const entry = WINDOW_VIEWS[key];
    if (entry) {
      const Win = entry.Component;
      return <Win />;
    }
  }
  if (windowLabel.startsWith("pw-")) return <PluginWindowHost />;
  return (
    <AppProvider>
      <MainShell />
    </AppProvider>
  );
}