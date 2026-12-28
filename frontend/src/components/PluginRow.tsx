// 宿主通用「功能卡片」：Card + Chip + Button + Dropdown + Checkbox + ConfirmDialog + ProgressBar 全部来自 HeroUI。
// 首页与功能管理已合并：点击卡片主体直接进入对应工具；右侧管理启用 / 禁用 / 卸载。
// 只接收已安装功能；不提供重新安装，重新安装由 铜锣烧工具箱安装程序负责。

import { useState, type Key } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  Button as HButton,
  Card as HCard,
  Checkbox,
  Chip,
  Dropdown,
  Label,
  ProgressBar,
  Separator,
} from "@heroui/react";
import { ChevronRight, Ellipsis, Power, Settings, Trash2 } from "lucide-react";
import { api, errText } from "@/lib/api";
import { useApp } from "@/hooks/useApp";
import type { PluginInfo } from "@/types";
import { Button, ConfirmDialog, cx } from "@/components/ui";
import { PluginIcon } from "@/components/PluginIcon";
import { PluginSettingsModal } from "@/components/PluginSettingsModal";
import { FEATURE_SUMMARIES, TOOL_VIEWS } from "@/plugins/registry";
import { useI18n } from "@/i18n";

export function PluginStateBadge({ p }: { p: PluginInfo }) {
  const { t } = useI18n();
  if (!p.installed) return <Chip size="sm" variant="soft" color="default">{t("pluginRow.notInstalled")}</Chip>;
  if (p.error) {
    return (
      <Chip size="sm" variant="soft" color="danger">
        {p.error.length > 26 ? `${p.error.slice(0, 26)}…` : p.error}
      </Chip>
    );
  }
  if (p.running) return <Chip size="sm" variant="soft" color="success">{t("pluginRow.running")}</Chip>;
  if (p.enabled) return <Chip size="sm" variant="soft" color="warning">{t("pluginRow.enabledIdle")}</Chip>;
  return <Chip size="sm" variant="soft" color="default">{t("pluginRow.disabled")}</Chip>;
}

export function PluginRow({
  plugin,
  onOpen,
  mode = "manage",
  highlight = false,
}: {
  plugin: PluginInfo;
  onOpen?: () => void;
  /** 兼容旧参数：首页与功能管理合并后统一按 manage 渲染。 */
  mode?: "home" | "manage";
  highlight?: boolean;
}) {
  void mode;
  const { toast, reloadPlugins } = useApp();
  const { t, pluginName, pluginSummary } = useI18n();
  const [busy, setBusy] = useState<string | null>(null);
  const [confirmUninstall, setConfirmUninstall] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [removeData, setRemoveData] = useState(false);
  const [uninstallProgress, setUninstallProgress] = useState<{ percent: number; message: string } | null>(null);
  const [uninstallError, setUninstallError] = useState("");

  const m = plugin.manifest;
  const openable = plugin.installed && !!onOpen;
  const opensSettings = !TOOL_VIEWS[m.id];
  const name = pluginName(m.id, m.name);
  const summary = pluginSummary(m.id, FEATURE_SUMMARIES[m.id] ?? m.description);

  const run = async (key: string, fn: () => Promise<unknown>, okMsg?: string) => {
    if (busy) return;
    setBusy(key);
    try {
      await fn();
      if (okMsg) toast("success", okMsg);
      await reloadPlugins();
    } catch (e) {
      toast("error", errText(e));
    } finally {
      setBusy(null);
    }
  };

  const runUninstall = async () => {
    if (busy) return;
    setBusy("uninstall");
    setUninstallError("");
    setUninstallProgress({ percent: 5, message: "正在准备卸载…" });
    let unlisten: UnlistenFn | undefined;
    try {
      unlisten = await listen<{ pluginId: string; percent: number; message: string }>(
        "artkit://uninstall-progress",
        (event) => {
          if (event.payload.pluginId === m.id) {
            setUninstallProgress({ percent: event.payload.percent, message: event.payload.message });
          }
        },
      );
      await api.uninstallPlugin(m.id, removeData);
      setUninstallProgress({ percent: 100, message: "功能卸载完成" });
      toast("success", `已卸载「${m.name}」；如需重新安装，请重新运行 铜锣烧工具箱安装程序`);
      setConfirmUninstall(false);
      await reloadPlugins();
    } catch (e) {
      const msg = errText(e);
      setUninstallError(msg);
      toast("error", msg);
    } finally {
      unlisten?.();
      setBusy(null);
      setUninstallProgress(null);
    }
  };

  const onMenuAction = (key: Key) => {
    if (key === "settings") setSettingsOpen(true);
    else if (key === "disable") void run("disable", () => api.disablePlugin(m.id), `已禁用「${m.name}」`);
    else if (key === "uninstall") {
      setRemoveData(false);
      setUninstallError("");
      setUninstallProgress(null);
      setConfirmUninstall(true);
    }
  };

  return (
    <HCard
      className={cx(
        "group flex-row items-center gap-3 px-4 py-2.5 transition-colors",
        openable && "hover:border-accent/35",
        highlight && "ring-2 ring-accent/50",
      )}
    >
      <button
        type="button"
        disabled={!openable}
        onClick={openable ? onOpen : undefined}
        title={openable ? (opensSettings ? `${t("pluginRow.open")} ${name} ${t("pluginRow.settings")}` : `${t("pluginRow.open")} ${name}`) : name}
        className={cx(
          "flex min-w-0 flex-1 items-center gap-3 rounded-lg text-left outline-none focus-visible:ring-2 focus-visible:ring-accent/40",
          openable && "cursor-pointer",
        )}
      >
        <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-[11px] bg-surface-secondary text-accent">
          <PluginIcon name={m.icon} className="h-[19px] w-[19px]" />
        </div>

        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <span className="text-[14px] font-semibold leading-5 text-foreground">{name}</span>
            <PluginStateBadge p={plugin} />
          </div>
          <div className="mt-0.5 line-clamp-1 text-[12.5px] leading-5 text-muted" title={summary}>
            {summary}
          </div>
        </div>

        {openable && (
          <ChevronRight className="h-4 w-4 shrink-0 text-muted/60 transition-colors group-hover:text-accent" />
        )}
      </button>

      <div className="flex shrink-0 items-center gap-1.5">
        {!plugin.enabled && (
          <Button
            size="sm"
            variant="primary"
            loading={busy === "enable"}
            icon={<Power className="h-3.5 w-3.5" />}
            onClick={() => void run("enable", () => api.enablePlugin(m.id), `已启用「${m.name}」`)}
          >
            {t("pluginRow.enable")}
          </Button>
        )}
        <Dropdown>
          <HButton isIconOnly size="sm" variant="ghost" aria-label={`${name} ${t("pluginRow.settings")}`}>
            <Ellipsis className="h-4 w-4" />
          </HButton>
          <Dropdown.Popover>
            <Dropdown.Menu onAction={onMenuAction}>
              <Dropdown.Item id="settings" textValue={t("pluginRow.settings")}>
                <Settings className="h-4 w-4 text-muted" />
                <Label>{t("pluginRow.settings")}</Label>
              </Dropdown.Item>
              {plugin.enabled && (
                <Dropdown.Item id="disable" textValue={t("pluginRow.disableAction")}>
                  <Power className="h-4 w-4 text-muted" />
                  <Label>{t("pluginRow.disableAction")}</Label>
                </Dropdown.Item>
              )}
              <Separator />
              <Dropdown.Item id="uninstall" textValue={t("pluginRow.uninstallAction")} variant="danger">
                <Trash2 className="h-4 w-4" />
                <Label>{t("pluginRow.uninstallAction")}</Label>
              </Dropdown.Item>
            </Dropdown.Menu>
          </Dropdown.Popover>
        </Dropdown>
      </div>

      <ConfirmDialog
        open={confirmUninstall}
        title={t("pluginRow.uninstallTitle", { name })}
        message={
          <div className="space-y-3">
            <p>{t("pluginRow.uninstallMessage", { name })}</p>
            <Checkbox isSelected={removeData} onChange={setRemoveData}>
              <Checkbox.Content>
                <Checkbox.Control>
                  <Checkbox.Indicator />
                </Checkbox.Control>
                <span className="text-foreground">{t("pluginRow.removeData")}</span>
              </Checkbox.Content>
            </Checkbox>
            {busy === "uninstall" && uninstallProgress && (
              <div className="rounded-lg border border-border bg-surface-secondary px-3 py-2.5">
                <div className="mb-1.5 flex items-center justify-between gap-3 text-[12px] text-muted">
                  <span className="truncate">{uninstallProgress.message}</span>
                  <span className="tabular-nums text-foreground">{Math.round(uninstallProgress.percent)}%</span>
                </div>
                <ProgressBar value={uninstallProgress.percent} aria-label="卸载进度" className="w-full">
                  <ProgressBar.Track>
                    <ProgressBar.Fill />
                  </ProgressBar.Track>
                </ProgressBar>
              </div>
            )}
            {uninstallError && (
              <div className="rounded-lg border border-danger/30 bg-danger/10 px-3 py-2 text-[12px] leading-5 text-danger">
                {t("pluginRow.uninstallFailed", { error: uninstallError })}
              </div>
            )}
          </div>
        }
        confirmLabel={busy === "uninstall" ? t("delete.deleting") : t("pluginRow.uninstallAction")}
        danger
        loading={busy === "uninstall"}
        onCancel={() => {
          if (busy !== "uninstall") setConfirmUninstall(false);
        }}
        onConfirm={() => void runUninstall()}
      />

      <PluginSettingsModal plugin={settingsOpen ? plugin : null} onClose={() => setSettingsOpen(false)} />
    </HCard>
  );
}