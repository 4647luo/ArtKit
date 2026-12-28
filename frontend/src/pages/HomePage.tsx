// 首页（已合并原「功能管理」）：只展示当前已安装的功能，取色器、查图排在最前。
// 点击功能卡片直接进入该工具；卡片右侧提供启用 / 禁用 / 卸载，不提供在线安装或重新安装入口。
// 添加或重新安装功能请重新运行 铜锣烧工具箱安装程序。

import { useMemo } from "react";
import { Blocks } from "lucide-react";
import { useApp } from "@/hooks/useApp";
import type { PluginInfo } from "@/types";
import { EmptyState, PageHeader } from "@/components/ui";
import { PluginRow } from "@/components/PluginRow";
import { DEFAULT_TOOL_IDS, TOOL_VIEWS } from "@/plugins/registry";
import { useI18n } from "@/i18n";

export function HomePage({ params }: { params?: { focus?: string } | null }) {
  const { plugins, navigate } = useApp();
  const { t } = useI18n();

  const installed = useMemo(() => {
    const list = plugins.filter((p) => p.installed && p.manifest.stage === "stable");
    return [...list].sort((a, b) => {
      const ia = DEFAULT_TOOL_IDS.indexOf(a.manifest.id);
      const ib = DEFAULT_TOOL_IDS.indexOf(b.manifest.id);
      return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib) || a.manifest.name.localeCompare(b.manifest.name, "zh-CN");
    }) as PluginInfo[];
  }, [plugins]);

  return (
    <div className="mx-auto w-full max-w-[760px] px-6 py-6">
      <PageHeader title={t("app.name")} />

      {installed.length === 0 ? (
        <EmptyState
          icon={<Blocks className="h-5 w-5" />}
          title={t("home.emptyTitle")}
          desc={t("home.emptyDesc")}
        />
      ) : (
        <>
          <div className="mb-2 px-1 text-[11.5px] font-semibold uppercase tracking-wider text-muted">{t("home.installed")}</div>
          <div className="space-y-2">
            {installed.map((p) => (
              <PluginRow
                key={p.manifest.id}
                plugin={p}
                mode="manage"
                highlight={params?.focus === p.manifest.id}
                onOpen={
                  TOOL_VIEWS[p.manifest.id]
                    ? () => navigate("tool", { pluginId: p.manifest.id })
                    : () => navigate("settings", { section: "features", pluginId: p.manifest.id })
                }
              />
            ))}
          </div>
        </>
      )}
    </div>
  );
}