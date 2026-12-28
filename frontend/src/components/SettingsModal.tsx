// 分类设置弹窗：左侧搜索与分组导航，右侧按分类渲染独立设置页。
// 本文件只负责弹窗外壳、分类导航和删除应用确认；各设置页各自维护状态。

import { useEffect, useMemo, useState } from "react";
import { Heart, Info, LayoutGrid, Search, Settings2, Sparkles, X, type LucideIcon } from "lucide-react";
import { api, errText } from "@/lib/api";
import { useApp } from "@/hooks/useApp";
import { Button, Switch, Modal } from "@/components/ui";
import { IconBadge } from "@/components/SettingsUI";
import { SupportPanel } from "@/components/settings/SupportPanel";
import { AboutSection } from "@/components/settings/AboutSection";
import { GeneralSection } from "@/components/settings/GeneralSection";
import { FeaturesSection } from "@/components/settings/FeaturesSection";
import { useI18n } from "@/i18n";

export type SettingsSection = "general" | "features" | "about" | "support";

const SECTION_META: Array<{ id: SettingsSection; label: string; icon: LucideIcon; color: string; keywords: string }> = [
  { id: "general", label: "通用", icon: Settings2, color: "#3B82F6", keywords: "通用 外观 主题 深色 浅色 启动 托盘 目录 数据 日志 程序 窗口" },
  { id: "features", label: "功能", icon: LayoutGrid, color: "#10B981", keywords: "功能 工具 取色器 找参考 参考画布 素材库 快捷键 热键 录制 全局 调色板 绘画软件" },
  { id: "support", label: "赞赏", icon: Heart, color: "#EC4899", keywords: "赞赏 打赏 喜欢 支持 赞赏码 赞赏人员 爱心" },
  { id: "about", label: "关于", icon: Info, color: "#F59E0B", keywords: "关于 版本 信息 架构 隐私 许可 免责声明 QQ 讨论群 反馈 邮箱" },
];

export function SettingsModal({
  initialSection = "general",
  initialToolId = null,
  onClose,
}: {
  initialSection?: SettingsSection;
  initialToolId?: string | null;
  onClose: () => void;
}) {
  const { navigate, plugins, toast } = useApp();
  const { t } = useI18n();
  const [section, setSection] = useState<SettingsSection>(initialSection);
  const [query, setQuery] = useState("");
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [deleteData, setDeleteData] = useState(false);

  useEffect(() => {
    setSection(initialSection);
  }, [initialSection]);



  const runDeleteApp = async () => {
    if (deleteBusy) return;
    setDeleteBusy(true);
    try {
      await api.uninstallApp(deleteData);
      toast("success", deleteData ? "正在删除应用与用户数据并退出…" : "正在删除应用并退出，用户数据已保留…");
      setDeleteOpen(false);
    } catch (e) {
      toast("error", errText(e));
      setDeleteBusy(false);
    }
  };

  const sections = useMemo(() => SECTION_META.map((item) => ({ ...item, label: t(`section.${item.id}`) })), [t]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return sections;
    return sections.filter((s) => s.label.toLowerCase().includes(q) || s.keywords.toLowerCase().includes(q));
  }, [query, sections]);

  // 搜索命中但当前选中的分类不在结果里时，自动跳到第一个命中项。
  useEffect(() => {
    if (filtered.length && !filtered.some((s) => s.id === section)) {
      setSection(filtered[0].id);
    }
  }, [filtered, section]);

  const active = sections.find((s) => s.id === section) ?? sections[0];

  const toolCount = plugins.filter((p) => p.installed && p.manifest.stage === "stable").length;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/25 p-5 backdrop-blur-[7px]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      role="dialog"
      aria-modal="true"
      aria-label="设置"
    >
      <div
        className="flex h-[min(760px,90vh)] w-[min(1080px,95vw)] overflow-hidden rounded-[28px] border border-white/40 bg-surface shadow-[0_28px_80px_rgba(15,23,42,0.28)]"
        onMouseDown={(e) => e.stopPropagation()}
      >
        {/* 左侧：搜索 + 分组导航 */}
        <aside className="flex w-[268px] shrink-0 flex-col border-r border-border/60 bg-surface/95">
          <div className="px-4 pb-2 pt-4">
            <div className="flex h-10 items-center gap-2 rounded-xl border border-border bg-surface-secondary/60 px-3 focus-within:border-accent">
              <Search className="h-4 w-4 shrink-0 text-muted" />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("settings.search")}
                aria-label={t("settings.searchAria")}
                className="h-full min-w-0 flex-1 bg-transparent text-[13px] text-foreground outline-none placeholder:text-muted"
              />
              {query && (
                <button type="button" aria-label={t("settings.clearSearch")} onClick={() => setQuery("")} className="rounded p-0.5 text-muted hover:text-foreground">
                  <X className="h-3.5 w-3.5" />
                </button>
              )}
            </div>
          </div>

          <nav className="min-h-0 flex-1 overflow-y-auto px-3 pb-4 pt-2">
            <div className="px-2 pb-1.5 pt-3 text-[11px] font-semibold tracking-wide text-muted/80">{t("settings.categories")}</div>
            {filtered.length === 0 ? (
              <div className="px-2 py-6 text-[12px] text-muted">{t("settings.noResults")}</div>
            ) : (
              <div className="space-y-1">
                {filtered.map((s) => {
                  const selected = s.id === active?.id;
                  return (
                    <button
                      key={s.id}
                      type="button"
                      onClick={() => setSection(s.id)}
                      className={
                        "flex w-full items-center gap-3 rounded-xl px-2.5 py-2 text-left transition-colors " +
                        (selected ? "bg-accent-soft text-foreground" : "text-foreground/85 hover:bg-surface-secondary")
                      }
                    >
                      <IconBadge icon={s.icon} color={s.color} size="sm" />
                      <span className="min-w-0 flex-1">
                        <span className="block truncate text-[13px] font-medium">{s.label}</span>
                      </span>
                      {selected && <span className="h-1.5 w-1.5 rounded-full bg-accent" />}
                    </button>
                  );
                })}
              </div>
            )}

            <div className="mt-6 rounded-2xl border border-border/60 bg-surface-secondary/50 px-3 py-3">
              <div className="flex items-center gap-2 text-[12px] font-medium text-foreground">
                <Sparkles className="h-3.5 w-3.5 text-accent" />
                {t("app.name")}
              </div>
              <div className="mt-1 text-[11px] leading-5 text-muted">
                {t("settings.installedSummary", { count: toolCount })}
              </div>
            </div>
          </nav>
        </aside>

        {/* 右侧：内容 */}
        <div className="relative flex min-w-0 flex-1 flex-col bg-background">
          <header className="relative flex h-[62px] shrink-0 items-center justify-center px-6">
            <div className="text-[15px] font-semibold tracking-wide text-foreground">{active?.label}</div>
            <button
              type="button"
              onClick={onClose}
              aria-label={t("settings.close")}
              className="absolute right-4 top-1/2 flex h-9 w-9 -translate-y-1/2 items-center justify-center rounded-full text-muted transition-colors hover:bg-surface-secondary hover:text-foreground"
            >
              <X className="h-[18px] w-[18px]" />
            </button>
          </header>

          <div className={"min-h-0 flex-1 px-7 pb-7 pt-1 " + (section === "features" ? "overflow-hidden" : "overflow-y-auto")}>
            {section === "general" && (
              <GeneralSection
                onRequestDelete={() => { setDeleteData(false); setDeleteOpen(true); }}
                onOpenHome={() => { onClose(); navigate("home"); }}
              />
            )}

            {section === "features" && (
              <FeaturesSection
                initialToolId={initialToolId}
                onOpenTool={(pluginId) => { onClose(); navigate("tool", { pluginId }); }}
              />
            )}

            {section === "support" && <SupportPanel active />}

            {section === "about" && <AboutSection />}
          </div>
        </div>
      </div>

      <Modal
        open={deleteOpen}
        title={t("delete.title")}
        width={460}
        onClose={() => {
          if (!deleteBusy) setDeleteOpen(false);
        }}
        footer={
          <>
            <Button variant="ghost" disabled={deleteBusy} onClick={() => setDeleteOpen(false)}>
              取消
            </Button>
            <Button variant="danger" loading={deleteBusy} onClick={() => void runDeleteApp()}>
              {deleteBusy ? t("delete.deleting") : t("delete.confirm")}
            </Button>
          </>
        }
      >
        <div className="space-y-3 text-[13px] leading-6 text-foreground">
          <p>{t("delete.desc")}</p>
          <div className="flex items-start justify-between gap-3 rounded-xl border border-border bg-surface-secondary/60 px-3 py-2.5">
            <div className="min-w-0">
              <div className="text-[12.5px] font-medium text-foreground">{t("delete.userData")}</div>
              <div className="text-[11.5px] leading-5 text-muted">{t("delete.userDataDesc")}</div>
            </div>
            <Switch checked={deleteData} ariaLabel={t("delete.userData")} onChange={setDeleteData} />
          </div>
        </div>
      </Modal>

    </div>
  );
}
