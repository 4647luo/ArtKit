import { useEffect, useState } from "react";
import { AppWindow, Grid3x3, History, Lock, RotateCcw, Trash2, X } from "lucide-react";
import { api, errText } from "@/plugin-sdk";
import { formatTime } from "@/plugin-sdk";
import { Badge, Button, Card, Segmented, Select, Spinner, Switch, cx } from "@/plugin-sdk";
import type { MonitorInfo, PluginWindowInfo } from "@/plugin-sdk";
import { da, type FloatItem, type GuidesConfig, type GuidesPatch } from "./da";

/* ----------------------------- 单图悬浮参考图 ----------------------------- */

export function FloatingImagesPanel({
  floats,
  history,
  windows,
  busyLabel,
  onChanged,
  onDisableClickThrough,
  onCloseWindow,
  ensureFloatWindow,
}: {
  floats: FloatItem[];
  history: FloatItem[];
  windows: PluginWindowInfo[];
  busyLabel: string | null;
  onChanged: () => void;
  onDisableClickThrough: (label: string) => void;
  onCloseWindow: (label: string) => void;
  ensureFloatWindow: (f: FloatItem) => Promise<{ label: string; reused: boolean }>;
}) {
  const [busy, setBusy] = useState<string | null>(null);
  const [msg, setMsg] = useState<string | null>(null);

  const windowOf = (id: string) => windows.find((w) => w.key === id) ?? null;

  const openFloat = async (f: FloatItem) => {
    setBusy(f.id);
    setMsg(null);
    try {
      await ensureFloatWindow(f);
      onChanged();
    } catch (e) {
      setMsg(`打开悬浮窗口失败：${errText(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const closeFloat = async (f: FloatItem) => {
    setBusy(f.id);
    setMsg(null);
    try {
      const w = windowOf(f.id);
      if (w) {
        onCloseWindow(w.label);
      } else {
        await da.floatClose(f.id);
        onChanged();
      }
    } catch (e) {
      setMsg(errText(e));
    } finally {
      setBusy(null);
    }
  };

  const restoreFloat = async (f: FloatItem) => {
    setBusy(f.id);
    setMsg(null);
    try {
      const restored = await da.floatRestore(f.id);
      await ensureFloatWindow(restored);
      onChanged();
    } catch (e) {
      setMsg(`恢复悬浮失败：${errText(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const restoreAll = async () => {
    setBusy("__all__");
    setMsg(null);
    try {
      const items = history.slice(0, 8);
      for (const f of items) {
        try {
          const restored = await da.floatRestore(f.id);
          await ensureFloatWindow(restored);
        } catch {
          /* skip broken record */
        }
      }
      onChanged();
    } finally {
      setBusy(null);
    }
  };

  const deleteRecord = async (f: FloatItem) => {
    setBusy(f.id);
    try {
      await da.floatDelete(f.id);
      onChanged();
    } catch (e) {
      setMsg(errText(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <section className="mt-6">
      <Card padded={false} className="p-4">
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <AppWindow className="h-4 w-4 text-accent" />
            <h2 className="text-[15px] font-semibold text-fg">单图悬浮参考图</h2>
            <span className="text-[12px] text-muted">每张参考图一个独立置顶窗口 · 已打开 {windows.length} / 记录 {floats.length}</span>
          </div>
          {history.length > 0 && (
            <Button size="sm" icon={<History className="h-3.5 w-3.5" />} loading={busy === "__all__"} onClick={() => void restoreAll()}>
              恢复最近 {Math.min(8, history.length)} 张悬浮
            </Button>
          )}
        </div>

        {msg && <div className="mb-2 rounded-lg border border-danger/30 bg-danger/10 px-3 py-2 text-[12px] text-danger">{msg}</div>}

        {floats.length === 0 ? (
          <div className="rounded-xl border border-dashed border-border px-4 py-5 text-center text-[12.5px] text-muted">
            还没有悬浮参考图。在「参考图查找」的搜索结果或本地图库里点击「悬浮参考」，即可为每张图打开一个独立的置顶悬浮窗口。
          </div>
        ) : (
          <div className="grid grid-cols-1 gap-2 lg:grid-cols-2">
            {floats.map((f) => {
              const w = windowOf(f.id);
              const running = !!w;
              return (
                <div key={f.id} className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-border bg-surface2/60 px-3 py-2.5">
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-1.5">
                      <span className="truncate text-[13px] font-medium text-fg" title={f.title}>
                        {f.title || "参考图"}
                      </span>
                      {running ? (
                        <Badge tone="ok" dot>
                          运行中
                        </Badge>
                      ) : (
                        <Badge tone="muted">未打开窗口</Badge>
                      )}
                    </div>
                    <div className="mt-0.5 truncate text-[11px] text-muted">
                      {f.width > 0 && f.height > 0 ? `${f.width}×${f.height}` : "尺寸未知"} · 透明度 {Math.round(f.opacity * 100)}% ·{" "}
                      {f.alwaysOnTop ? "置顶" : "不置顶"}
                      {f.locked ? " · 已锁定" : ""}
                      {f.author ? ` · ${f.author}` : ""}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    {running && w ? (
                      <>
                        <Button size="sm" loading={busy === f.id} onClick={() => void openFloat(f)} title="把该悬浮窗口带到前面">
                          定位
                        </Button>
                        <Button
                          size="sm"
                          loading={busyLabel === w.label}
                          onClick={() => onDisableClickThrough(w.label)}
                          title="开启鼠标穿透后无法点击窗口时，在这里关闭穿透"
                        >
                          关闭穿透
                        </Button>
                        <Button size="sm" icon={<X className="h-3.5 w-3.5" />} loading={busy === f.id} onClick={() => void closeFloat(f)}>
                          关闭
                        </Button>
                      </>
                    ) : (
                      <Button size="sm" variant="primary" icon={<AppWindow className="h-3.5 w-3.5" />} loading={busy === f.id} onClick={() => void openFloat(f)}>
                        打开窗口
                      </Button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {history.length > 0 && (
          <div className="mt-4">
            <div className="mb-2 flex items-center gap-1.5 text-[12.5px] font-medium text-muted">
              <History className="h-3.5 w-3.5" /> 最近悬浮记录（可恢复上次窗口位置与缩放）
            </div>
            <div className="space-y-1">
              {history.slice(0, 8).map((f) => (
                <div key={f.id} className="flex items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-[12px] hover:bg-surface2">
                  <div className="flex min-w-0 flex-1 items-center gap-2">
                    <span className="truncate text-fg" title={f.title}>
                      {f.title || "参考图"}
                    </span>
                    <span className="shrink-0 text-muted">{f.closedAt ? formatTime(f.closedAt) : ""}</span>
                    {f.winW && f.winH ? (
                      <span className="hidden shrink-0 font-mono text-[11px] text-muted sm:inline">
                        {Math.round(f.winW)}×{Math.round(f.winH)} @ {Math.round(f.winX ?? 0)},{Math.round(f.winY ?? 0)}
                      </span>
                    ) : null}
                  </div>
                  <div className="flex shrink-0 gap-1">
                    <Button size="sm" icon={<RotateCcw className="h-3 w-3" />} loading={busy === f.id} onClick={() => void restoreFloat(f)}>
                      恢复悬浮
                    </Button>
                    <Button size="sm" variant="ghost" icon={<Trash2 className="h-3 w-3" />} loading={busy === f.id} onClick={() => void deleteRecord(f)} title="删除这条悬浮记录及素材" />
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}
      </Card>
    </section>
  );
}

/* ----------------------------- 绘画辅助线覆盖层 ----------------------------- */

function Row({
  label,
  hint,
  children,
  disabled,
}: {
  label: string;
  hint?: string;
  children: React.ReactNode;
  disabled?: boolean;
}) {
  return (
    <div className={cx("flex items-center justify-between gap-3", disabled && "opacity-50")}>
      <span className="shrink-0 text-[12.5px] text-fg">{label}</span>
      <div className="flex min-w-0 flex-1 items-center justify-end gap-2">{children}</div>
    </div>
  );
}

function Slider({
  value,
  min,
  max,
  step,
  disabled,
  onChange,
  suffix,
}: {
  value: number;
  min: number;
  max: number;
  step: number;
  disabled?: boolean;
  onChange: (v: number) => void;
  suffix?: string;
}) {
  return (
    <div className="flex min-w-0 flex-1 items-center justify-end gap-2">
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(Number(e.target.value))}
        className="min-w-0 flex-1 accent-accent disabled:cursor-not-allowed"
      />
      <span className="w-12 text-right font-mono text-[11.5px] text-muted">
        {Math.round(value * 10) / 10}
        {suffix ?? ""}
      </span>
    </div>
  );
}

const GUIDE_ITEMS: Array<{ key: keyof Pick<GuidesConfig, "grid" | "thirds" | "center" | "diagonal" | "golden" | "horizontal" | "vertical" | "symmetry" | "parallel" | "custom" | "ruler">; label: string; desc: string }> = [
  { key: "grid", label: "网格", desc: "等距方格，可调间距" },
  { key: "thirds", label: "九宫格", desc: "三分法构图线" },
  { key: "center", label: "中心十字", desc: "画面水平 + 垂直中线" },
  { key: "golden", label: "黄金分割线", desc: "38.2% / 61.8% 构图线" },
  { key: "diagonal", label: "对角线", desc: "两条 45° 构图对角线" },
  { key: "horizontal", label: "水平辅助线", desc: "一条可调位置的水平线" },
  { key: "vertical", label: "垂直辅助线", desc: "一条可调位置的垂直线" },
  { key: "symmetry", label: "对称线", desc: "垂直 / 水平中轴对称参考" },
  { key: "parallel", label: "多条平行线", desc: "自定义角度、数量与间距" },
  { key: "custom", label: "自定义角度线", desc: "任意角度单线" },
  { key: "ruler", label: "标尺", desc: "屏幕边缘像素刻度" },
];

export function GuidesPanel({
  guides,
  guideWindows,
  busyLabel,
  onToggle,
  onPatch,
  onReset,
  onDisableClickThrough,
}: {
  guides: GuidesConfig | null;
  guideWindows: PluginWindowInfo[];
  busyLabel: string | null;
  onToggle: (visible: boolean) => void | Promise<void>;
  onPatch: (patch: GuidesPatch, resync?: boolean) => void;
  onReset: () => void;
  onDisableClickThrough: (label: string) => void;
}) {
  const [monitors, setMonitors] = useState<MonitorInfo[]>([]);
  useEffect(() => {
    void api
      .bootstrap()
      .then((b) => setMonitors(b.monitors ?? []))
      .catch(() => undefined);
  }, []);

  if (!guides) {
    return (
      <section className="mt-6">
        <Card className="flex items-center justify-center gap-2 py-8 text-[13px] text-muted">
          <Spinner /> 正在读取辅助线设置…
        </Card>
      </section>
    );
  }

  const locked = guides.locked;

  return (
    <section className="mt-6">
      <Card padded={false} className="p-4">
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Grid3x3 className="h-4 w-4 text-accent" />
            <h2 className="text-[15px] font-semibold text-fg">绘画辅助线（独立透明覆盖层）</h2>
            {guides.visible && guideWindows.length > 0 ? (
              <Badge tone="ok" dot>
                {guideWindows.length} 个覆盖窗口
              </Badge>
            ) : (
              <Badge tone="muted">未显示</Badge>
            )}
          </div>
          <div className="flex items-center gap-2">
            <span className="text-[12px] text-muted">显示辅助线</span>
            <Switch checked={guides.visible} onChange={(v) => void onToggle(v)} />
            <Button size="sm" icon={<RotateCcw className="h-3.5 w-3.5" />} onClick={onReset}>
              恢复默认
            </Button>
          </div>
        </div>

        <div className="space-y-2 rounded-xl border border-border bg-surface2/50 p-3">
          <Row label="辅助线锁定" hint="锁定后禁止修改位置与样式">
            <Switch checked={guides.locked} onChange={(v) => onPatch({ locked: v })} />
          </Row>
          <Row label="颜色" disabled={locked}>
            <input
              type="color"
              value={guides.color}
              disabled={locked}
              onChange={(e) => onPatch({ color: e.target.value.toUpperCase() })}
              className="h-7 w-10 cursor-pointer rounded border border-border bg-transparent disabled:cursor-not-allowed"
            />
            <span className="w-16 font-mono text-[11.5px] text-muted">{guides.color}</span>
          </Row>
          <Row label="透明度" disabled={locked}>
            <Slider value={Math.round(guides.opacity * 100)} min={10} max={100} step={5} disabled={locked} suffix="%" onChange={(v) => onPatch({ opacity: v / 100 })} />
          </Row>
          <Row label="粗细" disabled={locked}>
            <Slider value={guides.thickness} min={0.5} max={6} step={0.5} disabled={locked} suffix="px" onChange={(v) => onPatch({ thickness: v })} />
          </Row>
          <Row label="显示屏幕" disabled={locked}>
            <Select
              value={guides.display}
              disabled={locked}
              onChange={(e) => onPatch({ display: e.target.value }, true)}
              className="h-8 text-[12.5px]"
            >
              <option value="all">所有显示器</option>
              <option value="primary">主显示器</option>
              {monitors.map((m, i) => (
                <option key={i} value={`m${i}`}>
                  显示器 {i + 1}：{m.name || m.device}（{m.width}×{m.height}
                  {m.isPrimary ? "，主屏" : ""}）
                </option>
              ))}
            </Select>
          </Row>
        </div>

        <div className="mt-3 grid grid-cols-1 gap-2 lg:grid-cols-2">
          {GUIDE_ITEMS.map((it) => {
            const cfg = guides[it.key] as { enabled: boolean } & Record<string, unknown>;
            const enabled = !!cfg.enabled;
            return (
              <div key={it.key} className={cx("rounded-xl border px-3 py-2.5 transition-colors", enabled ? "border-accent/40 bg-accent/6" : "border-border bg-surface2/40")}>
                <div className="flex items-center justify-between gap-2">
                  <div className="min-w-0">
                    <div className="text-[13px] font-medium text-fg">{it.label}</div>
                    <div className="text-[11px] text-muted">{it.desc}</div>
                  </div>
                  <Switch checked={enabled} onChange={(v) => onPatch({ [it.key]: { enabled: v } } as GuidesPatch)} />
                </div>

                {enabled && it.key === "grid" && (
                  <div className="mt-2">
                    <Row label="网格间距" disabled={locked}>
                      <Slider value={guides.grid.size} min={20} max={240} step={10} disabled={locked} suffix="px" onChange={(v) => onPatch({ grid: { size: v } })} />
                    </Row>
                  </div>
                )}
                {enabled && it.key === "horizontal" && (
                  <div className="mt-2">
                    <Row label="水平位置" disabled={locked}>
                      <Slider value={Math.round(guides.horizontal.pos * 100)} min={0} max={100} step={1} disabled={locked} suffix="%" onChange={(v) => onPatch({ horizontal: { pos: v / 100 } })} />
                    </Row>
                  </div>
                )}
                {enabled && it.key === "vertical" && (
                  <div className="mt-2">
                    <Row label="垂直位置" disabled={locked}>
                      <Slider value={Math.round(guides.vertical.pos * 100)} min={0} max={100} step={1} disabled={locked} suffix="%" onChange={(v) => onPatch({ vertical: { pos: v / 100 } })} />
                    </Row>
                  </div>
                )}
                {enabled && it.key === "symmetry" && (
                  <div className="mt-2 flex justify-end">
                    <Segmented<"v" | "h" | "both">
                      value={guides.symmetry.axis}
                      disabled={locked}
                      options={[
                        { value: "v", label: "垂直轴" },
                        { value: "h", label: "水平轴" },
                        { value: "both", label: "双轴" },
                      ]}
                      onChange={(v) => onPatch({ symmetry: { axis: v } })}
                    />
                  </div>
                )}
                {enabled && it.key === "parallel" && (
                  <div className="mt-2 space-y-1.5">
                    <Row label="线条数量" disabled={locked}>
                      <Slider value={guides.parallel.count} min={1} max={12} step={1} disabled={locked} onChange={(v) => onPatch({ parallel: { count: Math.round(v) } })} />
                    </Row>
                    <Row label="角度" disabled={locked}>
                      <Slider value={guides.parallel.angle} min={-90} max={90} step={5} disabled={locked} suffix="°" onChange={(v) => onPatch({ parallel: { angle: v } })} />
                    </Row>
                    <Row label="间距" disabled={locked}>
                      <Slider value={guides.parallel.spacing} min={20} max={600} step={10} disabled={locked} suffix="px" onChange={(v) => onPatch({ parallel: { spacing: v } })} />
                    </Row>
                    <Row label="整体偏移" disabled={locked}>
                      <Slider value={guides.parallel.offset} min={-500} max={500} step={10} disabled={locked} suffix="px" onChange={(v) => onPatch({ parallel: { offset: v } })} />
                    </Row>
                  </div>
                )}
                {enabled && it.key === "custom" && (
                  <div className="mt-2 space-y-1.5">
                    <Row label="角度" disabled={locked}>
                      <Slider value={guides.custom.angle} min={0} max={180} step={5} disabled={locked} suffix="°" onChange={(v) => onPatch({ custom: { angle: v } })} />
                    </Row>
                    <Row label="偏移" disabled={locked}>
                      <Slider value={guides.custom.offset} min={-800} max={800} step={10} disabled={locked} suffix="px" onChange={(v) => onPatch({ custom: { offset: v } })} />
                    </Row>
                  </div>
                )}
                {enabled && it.key === "ruler" && (
                  <div className="mt-2 flex justify-end">
                    <Segmented<"top" | "left" | "both">
                      value={guides.ruler.edges}
                      disabled={locked}
                      options={[
                        { value: "top", label: "顶部" },
                        { value: "left", label: "左侧" },
                        { value: "both", label: "顶部+左侧" },
                      ]}
                      onChange={(v) => onPatch({ ruler: { edges: v } })}
                    />
                  </div>
                )}
              </div>
            );
          })}
        </div>

        {guideWindows.length > 0 && (
          <div className="mt-3 space-y-1.5">
            {guideWindows.map((w) => (
              <div key={w.label} className="flex items-center justify-between gap-2 rounded-lg bg-surface2/60 px-3 py-1.5 text-[11.5px]">
                <span className="flex items-center gap-2 text-muted">
                  <Lock className="h-3 w-3" />
                  覆盖窗口 <span className="font-mono">{w.label}</span> · 始终鼠标穿透，不拦截绘画软件输入
                </span>
                <Button size="sm" variant="ghost" loading={busyLabel === w.label} onClick={() => onDisableClickThrough(w.label)}>
                  检查状态
                </Button>
              </div>
            ))}
          </div>
        )}

        <div className="mt-3 text-[11.5px] leading-5 text-muted">
          · 辅助线绘制在独立的透明覆盖窗口里，不会修改 Photoshop / Clip Studio Paint / 优动漫 PAINT / SAI 2 的画布内容，也不能控制这些软件内部的笔刷对称或图层镜像功能。
          · 覆盖窗口始终启用鼠标穿透，完全不影响在绘画软件上落笔；每个显示器一个窗口，位置与尺寸按物理像素对齐。
          · 全局快捷键「显示 / 隐藏辅助线」可在 ArtKit 的「快捷键」页面自定义（默认 Ctrl+Alt+G）。
        </div>
      </Card>
    </section>
  );
}