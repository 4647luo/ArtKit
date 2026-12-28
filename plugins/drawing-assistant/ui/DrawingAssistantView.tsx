import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AppWindow,
  Grid3x3,
  Image as ImageIcon,
  Layers,
  MousePointerClick,
  Pencil,
  Plus,
  RefreshCw,
  Send,
  Trash2,
  X,
} from "lucide-react";
import { useApp } from "@/plugin-sdk";
import { api, errText } from "@/plugin-sdk";
import { formatTime } from "@/plugin-sdk";
import {
  Badge,
  Button,
  Card,
  ConfirmDialog,
  EmptyState,
  Input,
  Modal,
  PageHeader,
  Spinner,
  cx,
} from "@/plugin-sdk";
import type { PluginWindowInfo } from "@/plugin-sdk";
import { DA_PLUGIN_ID, da, type Board, type FloatItem, type GuidesConfig, type GuidesPatch, type StatsOverview } from "./da";
import { GUIDES_VIEW, ensureFloatWindow, syncGuideWindows } from "./floatHost";
import { FloatingImagesPanel, GuidesPanel } from "./AssistantPanels";

const RF_PLUGIN_ID = "com.artkit.reference-finder";

const GRID_LABEL: Record<string, string> = {
  none: "无网格",
  grid: "网格",
  thirds: "九宫格",
  center: "中心十字",
};

/** Tool view contributed by the Drawing Assistant plugin. */
export function DrawingAssistantView() {
  const { toast, navigate, plugins, reloadPlugins, dataVersion } = useApp();
  const [boards, setBoards] = useState<Board[]>([]);
  const [stats, setStats] = useState<StatsOverview | null>(null);
  const [windows, setWindows] = useState<PluginWindowInfo[]>([]);
  const [floats, setFloats] = useState<FloatItem[]>([]);
  const [floatHistory, setFloatHistory] = useState<FloatItem[]>([]);
  const [guides, setGuides] = useState<GuidesConfig | null>(null);
  const [loading, setLoading] = useState(true);
  const [ready, setReady] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [newName, setNewName] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<Board | null>(null);
  const [renameText, setRenameText] = useState("");
  const [deleting, setDeleting] = useState<Board | null>(null);
  const [windowBusy, setWindowBusy] = useState<string | null>(null);
  const autoSyncedGuides = useRef(false);
  const toastRef = useRef(toast);
  toastRef.current = toast;

  const rfPlugin = useMemo(() => plugins.find((p) => p.manifest.id === RF_PLUGIN_ID), [plugins]);
  const rfReady = !!rfPlugin?.installed && rfPlugin.enabled;

  const load = useCallback(async (silent = false) => {
    if (!silent) setLoading(true);
    try {
      const [list, s, wins, activeFloats, closedFloats, g] = await Promise.all([
        da.listBoards(),
        da.stats(),
        api.pluginWindowList(DA_PLUGIN_ID),
        da.floatList(false),
        da.floatList(true, 16),
        da.guidesGet(),
      ]);
      setBoards(list.boards ?? []);
      setStats(s);
      setWindows(wins ?? []);
      setFloats(activeFloats.floats ?? []);
      setFloatHistory((closedFloats.floats ?? []).filter((f) => f.closedAt != null));
      setGuides(g.guides);
      setError(null);
    } catch (e) {
      setError(errText(e));
    } finally {
      setLoading(false);
      setReady(true);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, dataVersion]);

  // 应用重启后：如果辅助线设置为“显示”，但覆盖窗口已不存在，则自动重新打开。
  useEffect(() => {
    if (!ready || !guides || autoSyncedGuides.current) return;
    autoSyncedGuides.current = true;
    if (guides.visible && !windows.some((w) => w.view === GUIDES_VIEW)) {
      void syncGuideWindows().then(() => load(true));
    }
  }, [ready, guides, windows, load]);

  // 其他功能通过宿主通信总线发来的参考图（OPEN_REFERENCE_IMAGE）与热键动作
  useEffect(() => {
    const unsubs: Array<Promise<() => void>> = [];
    unsubs.push(
      listen<{ action: string; targetPluginId: string; payload: { images?: unknown[]; mode?: string }; from?: string }>(
        "artkit://comm-message",
        (e) => {
          const p = e.payload;
          if (p?.targetPluginId !== DA_PLUGIN_ID) return;
          if (p.action === "OPEN_REFERENCE_IMAGE" || p.action === "reference.image.send" || p.action === "reference.images.send" || p.action === "reference.board.send" || p.action === "reference.group.send") {
            const n = Array.isArray(p.payload?.images) ? p.payload.images.length : 0;
            if (p.payload?.mode === "float") {
              toastRef.current("success", `收到 ${n} 张来自「参考图查找」的悬浮参考图，已打开独立悬浮窗口`);
            } else {
              toastRef.current("success", `收到 ${n} 张来自「参考图查找」的参考图，已加入画板`);
            }
            void load(true);
          }
        },
      ),
    );
    unsubs.push(
      listen<{ pluginId?: string; action?: string }>("artkit://plugin-action", (e) => {
        if (e.payload?.pluginId === DA_PLUGIN_ID && e.payload.action === "guides.toggle") void load(true);
      }),
    );
    unsubs.push(listen("artkit://plugin-windows-changed", () => void load(true)));
    return () => {
      for (const u of unsubs) void u.then((off) => off());
    };
  }, [load]);

  const createBoard = async () => {
    const name = newName.trim();
    setBusy("create");
    try {
      const board = await da.createBoard(name || undefined);
      setNewName("");
      toast("success", `已新建画板「${board.name}」`);
      await load(true);
    } catch (e) {
      toast("error", `新建画板失败：${errText(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const openBoard = async (board?: Board) => {
    const id = board?.id ?? "";
    setBusy(`open-${id}`);
    try {
      await api.pluginWindowOpen(DA_PLUGIN_ID, "board", id ? { boardId: id } : {});
      await load(true);
      toast("success", board ? `已打开画板「${board.name}」` : "已打开最近使用的画板");
    } catch (e) {
      toast("error", `打开画板窗口失败：${errText(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const renameBoard = async () => {
    if (!renaming) return;
    const name = renameText.trim();
    if (!name) {
      toast("info", "画板名称不能为空");
      return;
    }
    try {
      await da.updateBoard(renaming.id, { name });
      setRenaming(null);
      toast("success", "画板已重命名");
      await load(true);
    } catch (e) {
      toast("error", errText(e));
    }
  };

  const deleteBoard = async (board: Board) => {
    try {
      await da.deleteBoard(board.id);
      setDeleting(null);
      toast("success", `已删除画板「${board.name}」`);
      await load(true);
    } catch (e) {
      toast("error", errText(e));
    }
  };

  const closeWindow = async (label: string) => {
    setWindowBusy(label);
    try {
      const meta = windows.find((w) => w.label === label);
      await api.pluginWindowCmd(label, "close", {});
      if (meta?.view === "float" && meta.key) {
        try {
          await da.floatClose(meta.key);
        } catch {
          /* record may already be closed */
        }
      }
      await load(true);
    } catch (e) {
      toast("error", errText(e));
    } finally {
      setWindowBusy(null);
    }
  };

  const disableClickThrough = async (label: string, what = "画板窗口") => {
    setWindowBusy(label);
    try {
      await api.pluginWindowCmd(label, "setClickThrough", { enabled: false });
      // 辅助线覆盖窗保持穿透；其它窗口恢复交互。
      const meta = windows.find((w) => w.label === label);
      if (meta?.view === GUIDES_VIEW) {
        toast("info", "辅助线覆盖窗始终为鼠标穿透，不会拦截绘画软件的输入");
      } else {
        toast("success", `已关闭该${what}的鼠标穿透，现在可以正常操作`);
      }
    } catch (e) {
      toast("error", errText(e));
    } finally {
      setWindowBusy(null);
    }
  };

  const patchGuides = async (patch: GuidesPatch, resync = false) => {
    if (!guides) return;
    // 乐观更新，界面即时响应；后端保存失败时回滚为后端返回值。
    setGuides((prev) => (prev ? ({ ...prev, ...patch } as GuidesConfig) : prev));
    try {
      const { guides: next } = await da.guidesSet(patch);
      setGuides(next);
      if (resync || "visible" in patch || "display" in patch) {
        const r = await syncGuideWindows();
        if (r.error) toast("error", r.error);
        await load(true);
      }
    } catch (e) {
      toast("error", `保存辅助线设置失败：${errText(e)}`);
      void load(true);
    }
  };

  const toggleGuides = async (visible: boolean) => {
    await patchGuides({ visible }, true);
    if (visible) toast("success", "已显示绘画辅助线覆盖层（鼠标穿透，不会影响绘画软件操作）");
  };

  const resetGuides = async () => {
    try {
      const { guides: next } = await da.guidesReset();
      setGuides(next);
      const r = await syncGuideWindows();
      if (r.error) toast("error", r.error);
      await load(true);
      toast("success", "辅助线设置已恢复默认");
    } catch (e) {
      toast("error", errText(e));
    }
  };

  const guideWindows = windows.filter((w) => w.view === GUIDES_VIEW);
  const floatWindows = windows.filter((w) => w.view === "float");

  const cardStats = [
    { label: "画板数量", value: stats?.boards ?? 0, icon: Layers, tint: "text-accent bg-accent/12" },
    { label: "画板参考图", value: stats?.items ?? 0, icon: ImageIcon, tint: "text-ok bg-ok/12" },
    { label: "单图悬浮窗口", value: floatWindows.length, icon: AppWindow, tint: "text-warn bg-warn/12" },
    { label: "辅助线覆盖层", value: guideWindows.length, icon: Grid3x3, tint: "text-accent bg-accent/12" },
  ];

  return (
    <div className="ak-fade-in">
      <PageHeader
        title="绘画辅助"
        subtitle="参考图悬浮：单图独立悬浮窗口 + 多图参考画板；独立透明的绘画辅助线覆盖层。全部悬浮在绘画软件上方，不修改画布内容。"
        actions={
          <Button
            icon={<RefreshCw className="h-3.5 w-3.5" />}
            onClick={() => {
              void load();
              void reloadPlugins();
            }}
          >
            刷新
          </Button>
        }
      />

      <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
        {cardStats.map((s) => {
          const Icon = s.icon;
          return (
            <Card key={s.label} className="flex items-center gap-3 p-4" padded={false}>
              <div className={cx("flex h-9 w-9 items-center justify-center rounded-lg", s.tint)}>
                <Icon className="h-4.5 w-4.5" />
              </div>
              <div>
                <div className="text-[24px] font-semibold leading-7 tabular-nums tracking-tight text-fg">{s.value}</div>
                <div className="text-[12px] text-muted">{s.label}</div>
              </div>
            </Card>
          );
        })}
      </div>

      {stats?.lastComm && (
        <div className="mt-4 flex items-center justify-between gap-3 rounded-xl border border-accent/25 bg-accent/8 px-4 py-2.5 text-[12.5px]">
          <span className="text-fg">
            最近收到参考图：{stats.lastComm.count ?? 0} 张
            {stats.lastComm.mode === "float" ? "（单图悬浮）" : stats.lastComm.mode === "board" ? "（加入画板）" : ""}
            {stats.lastComm.at ? ` · ${formatTime(stats.lastComm.at)}` : ""}
          </span>
          <span className="text-muted">来源：参考图查找（通过 ArtKit 功能通信服务发送）</span>
        </div>
      )}

      {/* 取色器联动：辅助标记颜色 */}
      <div className="mt-4 flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-surface2/60 px-4 py-2.5 text-[12.5px]">
        <div className="flex items-center gap-2 text-fg">
          <span>取色器标记色：</span>
          {stats?.markerColor?.hex ? (
            <>
              <span className="h-4 w-4 rounded ring-1 ring-black/15" style={{ background: stats.markerColor.hex }} />
              <span className="font-mono font-semibold">{stats.markerColor.hex}</span>
              {stats.markerColor.at ? <span className="text-muted">· {formatTime(stats.markerColor.at)}</span> : null}
            </>
          ) : (
            <span className="text-muted">尚未设置（可在「屏幕取色器 → 功能联动」里把当前颜色设为标记色）</span>
          )}
        </div>
        <span className="text-muted">在悬浮画板点击「图片取色」可直接从参考图原始像素取色，并发送到「屏幕取色器」</span>
      </div>

      {error && <div className="mt-4 rounded-xl border border-danger/30 bg-danger/10 px-4 py-3 text-[12.5px] text-danger">{error}</div>}

      {/* 单图悬浮参考图 + 最近悬浮记录 */}
      <FloatingImagesPanel
        floats={floats}
        history={floatHistory}
        windows={floatWindows}
        busyLabel={windowBusy}
        onChanged={() => void load(true)}
        onDisableClickThrough={(label) => void disableClickThrough(label, "悬浮参考图")}
        onCloseWindow={(label) => void closeWindow(label)}
        ensureFloatWindow={ensureFloatWindow}
      />

      {/* 绘画辅助线覆盖层 */}
      <GuidesPanel
        guides={guides}
        guideWindows={guideWindows}
        busyLabel={windowBusy}
        onToggle={toggleGuides}
        onPatch={(patch, resync) => void patchGuides(patch, resync)}
        onReset={() => void resetGuides()}
        onDisableClickThrough={(label) => void disableClickThrough(label, "辅助线窗口")}
      />

      {/* 新建与快速打开画板 */}
      <h2 className="mb-3 mt-6 text-[15px] font-semibold text-fg">多图参考画板</h2>
      <Card className="flex flex-wrap items-center gap-2">
        <Input
          value={newName}
          onChange={(e) => setNewName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void createBoard();
          }}
          placeholder="新画板名称（留空自动命名，如：角色三视图参考）"
          className="min-w-[220px] flex-1"
        />
        <Button variant="primary" icon={<Plus className="h-3.5 w-3.5" />} loading={busy === "create"} onClick={() => void createBoard()}>
          新建画板
        </Button>
        <Button
          icon={<AppWindow className="h-3.5 w-3.5" />}
          loading={busy === "open-"}
          onClick={() => void openBoard()}
          title="打开最近使用的画板；还没有画板时会自动创建一个"
        >
          快速打开画板
        </Button>
      </Card>

      {/* 已打开的浮动窗口 */}
      {windows.length > 0 && (
        <section className="mt-6">
          <h2 className="mb-3 text-[15px] font-semibold text-fg">已打开的浮动窗口</h2>
          <div className="space-y-2">
            {windows.map((w) => (
              <div key={w.label} className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-border bg-surface px-4 py-2.5 shadow-[var(--ak-shadow)]">
                <div className="flex items-center gap-2">
                  <Badge tone="ok" dot>
                    运行中
                  </Badge>
                  <span className="text-[13px] font-medium text-fg">
                    {w.view === "board" ? "参考画板" : w.view === "float" ? "单图悬浮" : w.view === "guides" ? "辅助线覆盖层" : w.view}
                  </span>
                  {w.key && <span className="font-mono text-[11px] text-muted">{w.key}</span>}
                  <span className="font-mono text-[11px] text-muted">{w.label}</span>
                </div>
                <div className="flex items-center gap-2">
                  {w.view !== GUIDES_VIEW && (
                    <Button
                      size="sm"
                      icon={<MousePointerClick className="h-3.5 w-3.5" />}
                      loading={windowBusy === w.label}
                      onClick={() => void disableClickThrough(w.label)}
                      title="如果窗口开启了鼠标穿透导致无法点击，点这里恢复"
                    >
                      关闭鼠标穿透
                    </Button>
                  )}
                  <Button size="sm" icon={<X className="h-3.5 w-3.5" />} onClick={() => void closeWindow(w.label)}>
                    关闭窗口
                  </Button>
                </div>
              </div>
            ))}
          </div>
        </section>
      )}

      {/* 画板列表 */}
      <section className="mt-6">
        <div className="mb-3 flex items-center justify-between">
          <h2 className="text-[15px] font-semibold text-fg">我的画板</h2>
          <span className="text-[12px] text-muted">共 {boards.length} 个</span>
        </div>

        {loading ? (
          <div className="flex items-center justify-center gap-2 py-10 text-[13px] text-muted">
            <Spinner /> 正在读取画板…
          </div>
        ) : boards.length === 0 ? (
          <EmptyState
            icon={<Layers className="h-5 w-5" />}
            title="还没有参考画板"
            desc={
              rfReady
                ? "新建一个画板，再到「参考图查找」里把喜欢的图片发送到绘画辅助。"
                : "新建一个画板，或者安装「参考图查找」功能后一键发送参考图到这里。"
            }
            action={
              <div className="flex gap-2">
                <Button variant="primary" icon={<Plus className="h-3.5 w-3.5" />} onClick={() => void createBoard()}>
                  新建画板
                </Button>
                {!rfReady && (
                  <Button icon={<Send className="h-3.5 w-3.5" />} onClick={() => navigate("plugin-center", { focus: RF_PLUGIN_ID })}>
                    去安装参考图查找
                  </Button>
                )}
              </div>
            }
          />
        ) : (
          <div className="grid grid-cols-2 gap-3 xl:grid-cols-3">
            {boards.map((b) => (
              <Card key={b.id} className="flex flex-col gap-3 p-4" padded={false}>
                <div className="flex items-start justify-between gap-2 px-4 pt-4">
                  <div className="min-w-0">
                    <div className="truncate text-[14px] font-semibold text-fg" title={b.name}>
                      {b.name}
                    </div>
                    <div className="mt-0.5 text-[11.5px] text-muted">
                      {b.itemCount} 张参考图 · {GRID_LABEL[b.gridMode] ?? b.gridMode}
                    </div>
                  </div>
                  <div className="flex shrink-0 gap-1">
                    <button
                      title="重命名"
                      onClick={() => {
                        setRenaming(b);
                        setRenameText(b.name);
                      }}
                      className="focus-ring flex h-7 w-7 items-center justify-center rounded-lg text-muted hover:bg-surface3 hover:text-fg"
                    >
                      <Pencil className="h-3.5 w-3.5" />
                    </button>
                    <button
                      title="删除画板"
                      onClick={() => setDeleting(b)}
                      className="focus-ring flex h-7 w-7 items-center justify-center rounded-lg text-muted hover:bg-danger/15 hover:text-danger"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
                <div className="px-4 text-[11.5px] text-muted">最近保存：{formatTime(b.updatedAt)}</div>
                <div className="border-t border-border px-4 py-3">
                  <Button
                    size="sm"
                    variant="primary"
                    icon={<AppWindow className="h-3.5 w-3.5" />}
                    loading={busy === `open-${b.id}`}
                    onClick={() => void openBoard(b)}
                  >
                    打开悬浮画板
                  </Button>
                </div>
              </Card>
            ))}
          </div>
        )}
      </section>

      <Card className="mt-6 text-[12.5px] leading-6 text-muted">
        <div className="mb-1.5 text-[13.5px] font-semibold text-fg">如何接收参考图</div>
        <div>· 在「参考图查找」的搜索结果或本地图库中，点击卡片 / 详情里的「悬浮参考」：每张图打开一个独立的置顶悬浮窗口。</div>
        <div>· 点击「发送到画板」：图片加入多图参考画板（可自由排列、重叠、对照）。</div>
        <div>· 两个功能通过 ArtKit 宿主的功能通信服务（消息动作 <span className="font-mono text-fg">OPEN_REFERENCE_IMAGE</span>）协作，彼此不直接读写对方的数据。</div>
        <div>· 主程序最小化到托盘时，悬浮窗口与辅助线覆盖层仍会保留在绘画软件上方；退出 ArtKit 时随主程序一起关闭。</div>
      </Card>

      {/* 重命名 */}
      <Modal
        open={!!renaming}
        title="重命名画板"
        width={420}
        onClose={() => setRenaming(null)}
        footer={
          <>
            <Button onClick={() => setRenaming(null)}>取消</Button>
            <Button variant="primary" onClick={() => void renameBoard()}>
              保存
            </Button>
          </>
        }
      >
        <Input
          value={renameText}
          onChange={(e) => setRenameText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void renameBoard();
          }}
          className="w-full"
          autoFocus
        />
      </Modal>

      <ConfirmDialog
        open={!!deleting}
        title="删除画板？"
        message={deleting ? `将删除画板「${deleting.name}」及其中的 ${deleting.itemCount} 张参考图素材，此操作不可恢复。` : ""}
        confirmLabel="删除画板"
        danger
        onCancel={() => setDeleting(null)}
        onConfirm={() => deleting && void deleteBoard(deleting)}
      />
    </div>
  );
}