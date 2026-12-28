// 设置 → 功能：左侧功能列表与右侧对应功能设置面板，双栏各自独立滚动。
// 仅负责已安装功能的选择与选中态，具体设置由 FeatureSettingsPanel 承载。

import { useEffect, useMemo, useState } from "react";
import { PluginIcon } from "@/components/PluginIcon";
import { FeatureSettingsPanel } from "@/components/FeatureSettingsPanel";
import { Group } from "@/components/SettingsUI";
import { useApp } from "@/hooks/useApp";
import { COLOR_PICKER_ID, DEFAULT_TOOL_IDS } from "@/plugins/registry";
import { useI18n } from "@/i18n";

export function FeaturesSection({
  initialToolId,
  onOpenTool,
}: {
  initialToolId: string | null;
  onOpenTool: (pluginId: string) => void;
}) {
  const { plugins } = useApp();
  const { t, pluginName } = useI18n();
  const [selectedToolId, setSelectedToolId] = useState<string | null>(initialToolId);

  useEffect(() => {
    if (initialToolId) setSelectedToolId(initialToolId);
  }, [initialToolId]);

  const installedTools = useMemo(
    () =>
      plugins
        .filter((p) => p.installed && p.manifest.stage === "stable")
        .sort((a, b) => {
          const ia = DEFAULT_TOOL_IDS.indexOf(a.manifest.id);
          const ib = DEFAULT_TOOL_IDS.indexOf(b.manifest.id);
          return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
        }),
    [plugins],
  );

  const selectedTool =
    installedTools.find((p) => p.manifest.id === selectedToolId) ??
    installedTools.find((p) => p.manifest.id === COLOR_PICKER_ID) ??
    installedTools[0] ??
    null;

  if (installedTools.length === 0) {
    return (
      <div className="mx-auto flex h-full min-h-0 max-w-[880px] flex-col">
        <Group title={t("section.features")}>
          <div className="px-4 py-8 text-center text-[12.5px] text-muted">{t("features.empty")}</div>
        </Group>
      </div>
    );
  }

  return (
    <div className="mx-auto flex h-full min-h-0 max-w-[880px] flex-col">
      <div className="flex min-h-0 flex-1 gap-5">
        <div className="w-[190px] shrink-0 space-y-1 overflow-y-auto pr-1">
          <div className="px-2 pb-1 text-[11px] font-medium text-muted">{t("features.selectTool")}</div>
          {installedTools.map((p) => {
            const selected = selectedTool?.manifest.id === p.manifest.id;
            return (
              <button
                key={p.manifest.id}
                type="button"
                onClick={() => setSelectedToolId(p.manifest.id)}
                className={
                  "flex w-full items-center gap-2.5 rounded-xl px-3 py-2.5 text-left transition-colors " +
                  (selected ? "bg-accent-soft text-foreground" : "text-foreground/85 hover:bg-surface-secondary")
                }
              >
                <PluginIcon name={p.manifest.icon} className="h-[17px] w-[17px] shrink-0" />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[13px] font-medium">{pluginName(p.manifest.id, p.manifest.name)}</span>
                  <span className="block truncate text-[10.5px] text-muted">
                    {p.enabled ? t("features.enabled") : t("features.disabled")}
                  </span>
                </span>
                {selected && <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-accent" />}
              </button>
            );
          })}
        </div>

        <div className="min-w-0 flex-1 overflow-y-auto pr-1">
          {selectedTool && (
            <FeatureSettingsPanel
              plugin={selectedTool}
              onOpenTool={(pluginId) => onOpenTool(pluginId)}
            />
          )}
        </div>
      </div>
    </div>
  );
}