// 设置 → 通用：界面语言、主题、启动与托盘、性能模式、文件目录、功能入口和删除应用入口。
// 仅保留界面与状态绑定，删除确认弹窗由 SettingsModal 统一承载。

import {
  AppWindow,
  Bell,
  Clock,
  FolderOpen,
  Globe,
  Languages,
  Palette,
  Power,
  Trash2,
  Zap,
} from "lucide-react";
import { Button as HButton, ListBox, Select } from "@heroui/react";
import { api } from "@/lib/api";
import { useApp } from "@/hooks/useApp";
import type { Theme } from "@/types";
import { Button, Switch } from "@/components/ui";
import { Group, Row } from "@/components/SettingsUI";
import { UI_LANGUAGES, normalizeLanguage, useI18n } from "@/i18n";

export function GeneralSection({
  onRequestDelete,
  onOpenHome,
}: {
  onRequestDelete: () => void;
  onOpenHome: () => void;
}) {
  const { settings, paths, patchSettings, plugins } = useApp();
  const { t, lang, setLang } = useI18n();
  const g = settings.general;

  const themes: Array<{ id: Theme; label: string }> = [
    { id: "system", label: t("general.themeSystem") },
    { id: "light", label: t("general.themeLight") },
    { id: "dark", label: t("general.themeDark") },
  ];

  const dirRows: Array<[string, string, string]> = [
    [t("general.dataDir"), t("general.dataDirDesc"), paths.dataDir],
    [t("general.exeDir"), t("general.exeDirDesc"), paths.exeDir],
    [t("general.logsDir"), t("general.logsDirDesc"), paths.logsDir],
  ];

  const toolCount = plugins.filter((p) => p.installed && p.manifest.stage === "stable").length;
  const enabledCount = plugins.filter((p) => p.installed && p.enabled && p.manifest.stage === "stable").length;

  return (
    <div className="mx-auto max-w-[720px]">
      <Group title={t("general.preferences")}>
        <Row icon={Languages} color="#0EA5E9" title={t("general.language")} desc={t("general.languageDesc")}>
          <Select
            className="w-[148px]"
            aria-label={t("general.language")}
            value={normalizeLanguage(g.language)}
            onChange={(value) => {
              if (!value) return;
              const next = normalizeLanguage(String(value));
              setLang(next);
              void patchSettings((d) => {
                d.general.language = next;
              });
            }}
          >
            <Select.Trigger>
              <Select.Value />
              <Select.Indicator />
            </Select.Trigger>
            <Select.Popover>
              <ListBox>
                {UI_LANGUAGES.map((item) => (
                  <ListBox.Item key={item.id} id={item.id} textValue={item.native}>
                    {item.native}
                    <ListBox.ItemIndicator />
                  </ListBox.Item>
                ))}
              </ListBox>
            </Select.Popover>
          </Select>
        </Row>
        <Row icon={Palette} color="#3B82F6" title={t("general.theme")} desc={t("general.themeDesc")}>
          <Select
            className="w-[132px]"
            aria-label={t("general.theme")}
            value={g.theme}
            onChange={(value) => {
              if (value) void patchSettings((d) => { d.general.theme = String(value) as Theme; });
            }}
          >
            <Select.Trigger>
              <Select.Value />
              <Select.Indicator />
            </Select.Trigger>
            <Select.Popover>
              <ListBox>
                {themes.map((item) => (
                  <ListBox.Item key={item.id} id={item.id} textValue={item.label}>
                    {item.label}
                    <ListBox.ItemIndicator />
                  </ListBox.Item>
                ))}
              </ListBox>
            </Select.Popover>
          </Select>
        </Row>
        <Row icon={Power} color="#22C55E" title={t("general.startup")} desc={t("general.startupDesc")}>
          <Switch checked={g.launchAtStartup} ariaLabel={t("general.startup")} onChange={(v) => void patchSettings((d) => { d.general.launchAtStartup = v; })} />
        </Row>
        <Row icon={Bell} color="#3B82F6" title={t("general.tray")} desc={t("general.trayDesc")}>
          <Switch checked={g.trayEnabled} ariaLabel={t("general.tray")} onChange={(v) => void patchSettings((d) => { d.general.trayEnabled = v; })} />
        </Row>
        <Row icon={AppWindow} color="#6366F1" title={t("general.minimizeTray")} desc={t("general.minimizeTrayDesc")}>
          <Switch
            checked={g.minimizeToTray}
            ariaLabel={t("general.minimizeTray")}
            disabled={!g.trayEnabled}
            onChange={(v) => void patchSettings((d) => { d.general.minimizeToTray = v; })}
          />
        </Row>
        <Row icon={Zap} color="#F59E0B" title={t("general.perf")} desc={t("general.perfDesc")}>
          <Switch
            checked={!!g.performanceMode}
            ariaLabel={t("general.perf")}
            onChange={(v) => void patchSettings((d) => { d.general.performanceMode = v; })}
          />
        </Row>
      </Group>

      <Group title={t("general.files")}>
        {dirRows.map(([label, desc, dir]) => (
          <Row key={label} icon={FolderOpen} color="#F59E0B" title={label} desc={desc}>
            <span className="max-w-[230px] truncate font-mono text-[11px] text-muted" title={dir}>{dir}</span>
            <HButton
              size="sm"
              variant="ghost"
              isIconOnly
              aria-label={`${t("pluginRow.open")} ${label}`}
              onPress={() => void api.openPathInExplorer(dir).catch(() => undefined)}
            >
              <FolderOpen className="h-3.5 w-3.5" />
            </HButton>
          </Row>
        ))}
      </Group>

      <Group title={t("general.featuresUpdates")}>
        <Row icon={Clock} color="#64748B" title={t("general.enabledFeatures")} desc={t("general.enabledFeaturesDesc")}>
          <span className="text-[12.5px] text-muted">{enabledCount} / {toolCount}{lang === "zh-CN" ? " 个" : ""}</span>
        </Row>
        <Row
          icon={Globe}
          color="#14B8A6"
          title={t("general.manageFeatures")}
          desc={t("general.manageFeaturesDesc")}
          onClick={onOpenHome}
        >
          <span className="text-[12px] text-muted">{t("general.openHome")}</span>
        </Row>
      </Group>

      <Group title={t("general.removeApp")}>
        <Row icon={Trash2} color="#EF4444" title={`${t("general.removeApp")} ${t("app.name")}`} desc={t("general.removeAppDesc")}>
          <Button size="sm" variant="danger" onClick={onRequestDelete}>
            {t("general.removeApp")}
          </Button>
        </Row>
      </Group>
    </div>
  );
}