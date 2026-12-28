// 可展开 / 收起的侧栏：首页 + 已启用功能 + 底部（展开收起按钮 + 设置）。
// 收起时只显示图标（62px），展开时显示图标与文字（188px）；不显示品牌名与版本号。

import { useState } from "react";
import { Heart, House, PanelLeftClose, PanelLeftOpen, Settings } from "lucide-react";
import { Button } from "@heroui/react";
import { useApp } from "@/hooks/useApp";
import type { PageKey } from "@/types";
import { cx } from "@/components/ui";
import { PluginIcon } from "@/components/PluginIcon";
import { DEFAULT_TOOL_IDS, TOOL_VIEWS } from "@/plugins/registry";
import { useI18n } from "@/i18n";

const SETTINGS_PAGES: PageKey[] = ["settings", "shortcuts", "about"];
const STORAGE_EXPANDED = "artkit.sidebar.expanded";

function loadExpanded(): boolean {
  try {
    return localStorage.getItem(STORAGE_EXPANDED) === "1";
  } catch {
    return false;
  }
}

export function Sidebar() {
  const { page, pageParams, navigate, plugins } = useApp();
  const { t, pluginName } = useI18n();
  const [expanded, setExpanded] = useState(loadExpanded);

  const toggleExpanded = () => {
    setExpanded((v) => {
      const next = !v;
      try {
        localStorage.setItem(STORAGE_EXPANDED, next ? "1" : "0");
      } catch {
        /* ignore */
      }
      return next;
    });
  };

  // 「功能」由已安装、已启用的工具功能动态生成（默认按取色器、找参考、参考画布、素材库排序）。
  // 取色器、自动保存、性能优化仍保留在首页与设置里，但不在左侧栏重复占位。
  const SIDEBAR_HIDDEN = new Set([
    "com.artkit.color-picker",
    "com.artkit.auto-save",
    "com.artkit.brush-boost",
  ]);
  const tools = plugins
    .filter((p) => p.installed && p.enabled && p.manifest.stage === "stable" && !SIDEBAR_HIDDEN.has(p.manifest.id))
    .sort((a, b) => {
      const ia = DEFAULT_TOOL_IDS.indexOf(a.manifest.id);
      const ib = DEFAULT_TOOL_IDS.indexOf(b.manifest.id);
      return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
    });
  const activeToolId = page === "tool" ? ((pageParams as { pluginId?: string } | null)?.pluginId ?? null) : null;
  const settingsToolId =
    page === "settings" ? ((pageParams as { pluginId?: string } | null)?.pluginId ?? null) : null;
  const homeActive = page === "home" || page === "plugin-center" || page === "my-plugins";
  const supportActive = page === "settings" && (pageParams as { section?: string } | null)?.section === "support";
  const settingsActive = SETTINGS_PAGES.includes(page) && !supportActive;

  const itemClass = (active: boolean) =>
    cx(
      "h-10 rounded-[13px] transition-colors",
      expanded ? "w-full justify-start gap-2.5 px-3" : "w-10 justify-center px-0",
      active
        ? "bg-accent-soft text-accent"
        : "text-muted hover:bg-surface-secondary hover:text-foreground",
    );

  return (
    <aside
      className={cx(
        "flex h-full shrink-0 flex-col border-r border-border bg-surface py-3 transition-[width] duration-200",
        expanded ? "w-[188px] items-stretch px-2.5" : "w-[62px] items-center",
      )}
    >
      <div className={cx("flex flex-col gap-1.5", expanded ? "items-stretch" : "items-center")}>
        <span className={expanded ? "block w-full" : "inline-flex"} title={expanded ? undefined : t("nav.home")}>
          <Button
            variant="ghost"
            aria-label={t("nav.home")}
            className={itemClass(homeActive)}
            onPress={() => navigate("home")}
          >
            <House className="h-[19px] w-[19px] shrink-0" strokeWidth={2} />
            {expanded && <span className="truncate text-[13px] font-medium">{t("nav.home")}</span>}
          </Button>
        </span>
      </div>

      {tools.length > 0 && <div className={cx("my-3 h-px shrink-0 bg-border", expanded ? "w-full" : "w-7")} />}

      <nav className={cx("flex min-h-0 flex-1 flex-col gap-1.5 overflow-y-auto", expanded ? "items-stretch" : "items-center")}>
        {tools.map((p) => {
          const active = activeToolId === p.manifest.id || settingsToolId === p.manifest.id;
          const hasPage = !!TOOL_VIEWS[p.manifest.id];
          return (
            <span key={p.manifest.id} className={expanded ? "block w-full" : "inline-flex"} title={expanded ? undefined : pluginName(p.manifest.id, p.manifest.name)}>
              <Button
                variant="ghost"
                aria-label={pluginName(p.manifest.id, p.manifest.name)}
                className={itemClass(active)}
                onPress={() =>
                  hasPage
                    ? navigate("tool", { pluginId: p.manifest.id })
                    : navigate("settings", { section: "features", pluginId: p.manifest.id })
                }
              >
                <PluginIcon name={p.manifest.icon} className="h-[19px] w-[19px] shrink-0" />
                {expanded && <span className="truncate text-[13px] font-medium">{pluginName(p.manifest.id, p.manifest.name)}</span>}
              </Button>
            </span>
          );
        })}
      </nav>

      <div className={cx("mt-2 flex flex-col gap-1.5", expanded ? "items-stretch" : "items-center")}>
        <div className={cx("mb-1 h-px shrink-0 bg-border", expanded ? "w-full" : "w-7")} />
        <span className={expanded ? "block w-full" : "inline-flex"} title={expanded ? undefined : t("nav.expand")}>
          <Button
            variant="ghost"
            aria-label={expanded ? t("nav.collapse") : t("nav.expand")}
            className={itemClass(false)}
            onPress={toggleExpanded}
          >
            {expanded ? (
              <PanelLeftClose className="h-[19px] w-[19px] shrink-0" strokeWidth={2} />
            ) : (
              <PanelLeftOpen className="h-[19px] w-[19px] shrink-0" strokeWidth={2} />
            )}
            {expanded && <span className="truncate text-[13px] font-medium">{t("nav.collapse")}</span>}
          </Button>
        </span>
        <span className={expanded ? "block w-full" : "inline-flex"} title={expanded ? undefined : t("nav.support")}>
          <Button
            variant="ghost"
            aria-label={t("nav.support")}
            className={itemClass(supportActive)}
            onPress={() => navigate("settings", { section: "support" })}
          >
            <Heart className="h-[19px] w-[19px] shrink-0" strokeWidth={2} />
            {expanded && <span className="truncate text-[13px] font-medium">{t("nav.support")}</span>}
          </Button>
        </span>
        <span className={expanded ? "block w-full" : "inline-flex"} title={expanded ? undefined : t("nav.settings")}>
          <Button
            variant="ghost"
            aria-label={t("nav.settings")}
            className={itemClass(settingsActive)}
            onPress={() => navigate("settings")}
          >
            <Settings className="h-[19px] w-[19px] shrink-0" strokeWidth={2} />
            {expanded && <span className="truncate text-[13px] font-medium">{t("nav.settings")}</span>}
          </Button>
        </span>
      </div>
    </aside>
  );
}