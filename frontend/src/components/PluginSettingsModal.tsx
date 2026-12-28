// 首页功能卡片「功能设置」弹窗：只显示「设置 - 功能」里的功能设置内容，不展示完整设置页导航。

import { X } from "lucide-react";
import { useApp } from "@/hooks/useApp";
import type { PluginInfo } from "@/types";
import { FeatureSettingsPanel } from "@/components/FeatureSettingsPanel";

export function PluginSettingsModal({ plugin, onClose }: { plugin: PluginInfo | null; onClose: () => void }) {
  const { navigate } = useApp();
  if (!plugin) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/25 p-5 backdrop-blur-[7px]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      role="dialog"
      aria-modal="true"
      aria-label="功能设置"
    >
      <div
        className="flex h-[min(780px,90vh)] w-[min(820px,95vw)] flex-col overflow-hidden rounded-[28px] border border-white/40 bg-surface shadow-[0_28px_80px_rgba(15,23,42,0.28)]"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <header className="relative flex h-[62px] shrink-0 items-center justify-center border-b border-border/50 px-6">
          <div className="text-[15px] font-semibold tracking-wide text-foreground">功能设置</div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭功能设置"
            className="absolute right-4 top-1/2 flex h-9 w-9 -translate-y-1/2 items-center justify-center rounded-full text-muted transition-colors hover:bg-surface-secondary hover:text-foreground"
          >
            <X className="h-[18px] w-[18px]" />
          </button>
        </header>

        <div className="min-h-0 flex-1 overflow-y-auto px-7 pb-7 pt-4">
          <div className="mx-auto max-w-[720px]">
            <FeatureSettingsPanel
              plugin={plugin}
              onOpenTool={(pluginId) => {
                onClose();
                navigate("tool", { pluginId });
              }}
            />
          </div>
        </div>
      </div>
    </div>
  );
}