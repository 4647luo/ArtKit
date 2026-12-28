import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  ArrowUpToLine,
  Check,
  FlipHorizontal2,
  FlipVertical2,
  Grid3x3,
  MousePointerClick,
  Pipette,
  Pin,
  PinOff,
  RotateCcw,
  RotateCw,
  Save,
  Star,
  Trash2,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { api, errText } from "@/plugin-sdk";
import { Spinner, cx } from "@/plugin-sdk";
import { DA_PLUGIN_ID, da, type Board, type BoardItem, type BoardPatch, type GridMode, type ItemPatch, type MarkerColor } from "./da";

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

function timeText(ts: number) {
  const d = new Date(ts);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

const GRID_MODES: Array<{ value: GridMode; label: string }> = [
  { value: "none", label: "无" },
  { value: "grid", label: "网格" },
  { value: "thirds", label: "九宫格" },
  { value: "center", label: "中心十字" },
];

/**
 * 绘画辅助 · 透明参考画板窗口（由宿主 plugin_window_open 创建）。
 * 通过宿主功能通信总线（OPEN_REFERENCE_IMAGE）接收参考图：后端负责存图入库，
 * 本窗口监听 artkit://comm-message 后重新读取当前画板。
 */
export function BoardWindow() {
  const label = getCurrentWindow().label;
  const injected = (
    window as unknown as { __ARTKIT_PLUGIN_WINDOW__?: { boardId?: string | null } }
  ).__ARTKIT_PLUGIN_WINDOW__;
  const initialBoardId = useMemo(
    () => injected?.boardId ?? new URLSearchParams(window.location.search).get("boardId"),
    [injected],
  );
  const boardIdRef = useRef<string | null>(initialBoardId);
  const [board, setBoard] = useState<Board | null>(null);
  const [items, setItems] = useState<BoardItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [flash, setFlash] = useState<string | null>(null);
  const [savedAt, setSavedAt] = useState<number | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [panelOpen, setPanelOpen] = useState(false);
  const [clickThrough, setClickThrough] = useState(false);
  const [alwaysOnTop, setAlwaysOnTop] = useState(true);
  const [dragRegion, setDragRegion] = useState(false);
  // —— 参考图取色（采样图片自身像素，不截屏）与取色器联动 ——
  const [pickMode, setPickMode] = useState(false);
  const [picked, setPicked] = useState<{ hex: string; r: number; g: number; b: number; title: string } | null>(null);
  const [pickBusy, setPickBusy] = useState(false);
  const [marker, setMarker] = useState<MarkerColor | null>(null);
  const pixelCache = useRef<Map<string, { canvas: HTMLCanvasElement; w: number; h: number }>>(new Map());

  const refreshMarker = useCallback(() => {
    void da
      .getMarker()
      .then((r) => setMarker(r.color ?? null))
      .catch(() => undefined);
  }, []);

  useEffect(() => {
    refreshMarker();
  }, [refreshMarker]);

  /** 解码参考图到离屏画布（按最长边 2400px 预缩放），缓存像素数据用于真实取色。 */
  const loadPixels = (it: BoardItem): Promise<{ canvas: HTMLCanvasElement; w: number; h: number } | null> =>
    new Promise((resolve) => {
      const cached = pixelCache.current.get(it.id);
      if (cached) return resolve(cached);
      if (!it.dataUrl) return resolve(null);
      const img = new Image();
      img.onload = () => {
        const nw = img.naturalWidth || it.width || 1;
        const nh = img.naturalHeight || it.height || 1;
        const k = Math.min(1, 2400 / Math.max(nw, nh));
        const w = Math.max(1, Math.round(nw * k));
        const h = Math.max(1, Math.round(nh * k));
        const canvas = document.createElement("canvas");
        canvas.width = w;
        canvas.height = h;
        const ctx = canvas.getContext("2d", { willReadFrequently: true });
        if (!ctx) return resolve(null);
        ctx.drawImage(img, 0, 0, w, h);
        const entry = { canvas, w, h };
        pixelCache.current.set(it.id, entry);
        resolve(entry);
      };
      img.onerror = () => resolve(null);
      img.src = it.dataUrl;
    });

  const pickFromItem = async (it: BoardItem, localX: number, localY: number) => {
    const dispW = Math.max(40, it.width);
    const dispH = it.width > 0 && it.height > 0 ? dispW * (it.height / it.width) : dispW;
    const u = localX / dispW;
    const v = localY / dispH;
    if (u < 0 || u > 1 || v < 0 || v > 1) {
      showFlash("请点击参考图图片区域（图片外的透明区域不采样）");
      return;
    }
    const px = await loadPixels(it);
    if (!px) {
      showFlash("无法读取这张参考图的像素数据");
      return;
    }
    const ctx = px.canvas.getContext("2d", { willReadFrequently: true });
    if (!ctx) return;
    const x = Math.min(px.w - 1, Math.max(0, Math.floor(u * px.w)));
    const y = Math.min(px.h - 1, Math.max(0, Math.floor(v * px.h)));
    const d = ctx.getImageData(x, y, 1, 1).data;
    if (d[3] === 0) {
      showFlash("该位置是透明像素，未取到颜色");
      return;
    }
    const hex = "#" + [d[0], d[1], d[2]].map((c) => c.toString(16).padStart(2, "0")).join("").toUpperCase();
    setPicked({ hex, r: d[0], g: d[1], b: d[2], title: it.title || "参考图" });
    setPickMode(false);
    showFlash(`已从图片像素取色 ${hex}`);
  };

  /** 通过宿主功能总线把取到的颜色发给取色器（不直接调用取色器内部函数）。 */
  const sendPickedToPicker = async (favorite: boolean) => {
    if (!picked || pickBusy) return;
    setPickBusy(true);
    try {
      const res = await api.commSend(DA_PLUGIN_ID, "COLOR_PICKED", {
        color: { hex: picked.hex, source: "drawing-assistant", sourceImage: picked.title },
        hex: picked.hex,
        source: "drawing-assistant",
        sourceImage: picked.title,
        favorite,
      });
      if (res.ok) {
        const names = res.delivered.map((d) => d.name).join("、") || "屏幕取色器";
        showFlash(`已发送 ${picked.hex} 到「${names}」${favorite ? "（存入历史并收藏）" : "（存入历史）"}`);
      } else {
        showFlash(
          res.reason === "not_installed"
            ? "取色器功能未安装：请重新运行 ArtKit 安装程序并勾选「屏幕取色器」"
            : res.reason === "disabled"
              ? "取色器功能已被禁用：请在「功能管理」中启用后再试"
              : res.message || "发送颜色失败，请稍后重试",
        );
      }
    } catch (e) {
      showFlash(`发送颜色失败：${errText(e)}`);
    } finally {
      setPickBusy(false);
    }
  };
  const itemsRef = useRef<BoardItem[]>([]);
  const boardRef = useRef<Board | null>(null);
  const dragRef = useRef<{ itemId: string; startX: number; startY: number; origX: number; origY: number; moved: boolean } | null>(null);

  useEffect(() => {
    itemsRef.current = items;
  }, [items]);
  useEffect(() => {
    boardRef.current = board;
  }, [board]);

  // 让这个独立窗口的背景真正透明（叠在绘图软件之上）。
  useEffect(() => {
    const htmlBg = document.documentElement.style.background;
    const bodyBg = document.body.style.background;
    document.documentElement.style.background = "transparent";
    document.body.style.background = "transparent";
    return () => {
      document.documentElement.style.background = htmlBg;
      document.body.style.background = bodyBg;
    };
  }, []);

  const showFlash = useCallback((text: string) => {
    setFlash(text);
    window.setTimeout(() => setFlash((cur) => (cur === text ? null : cur)), 2600);
  }, []);

  const load = useCallback(async (explicitId?: string | null) => {
    try {
      let id = explicitId || boardIdRef.current;
      if (!id) {
        const s = await da.stats();
        id = s.lastBoardId;
      }
      if (!id) {
        setError("还没有画板。请回到 ArtKit 主程序「绘画辅助」中新建画板，或直接发送参考图。");
        setBoard(null);
        setItems([]);
        return;
      }
      boardIdRef.current = id;
      const res = await da.getBoard(id);
      setBoard(res.board);
      setItems(res.items ?? []);
      setError(null);
    } catch (e) {
      setError(errText(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load(initialBoardId);
  }, [load, initialBoardId]);

  useEffect(() => {
    const unsubs: Array<Promise<() => void>> = [];
    unsubs.push(
      listen<{ boardId?: string }>("artkit://plugin-window-params", (e) => {
        const p = e.payload;
        void load(p?.boardId ?? null);
      }),
    );
    unsubs.push(
      listen<{ action: string; targetPluginId: string; payload: { images?: unknown[]; color?: { hex?: string } } }>("artkit://comm-message", (e) => {
        const p = e.payload;
        if (p?.targetPluginId !== DA_PLUGIN_ID) return;
        if (p.action === "OPEN_REFERENCE_IMAGE" || p.action === "reference.image.send" || p.action === "reference.images.send" || p.action === "reference.board.send" || p.action === "reference.group.send") {
          const n = Array.isArray(p.payload?.images) ? p.payload.images.length : 0;
          void load().then(() => showFlash(`收到 ${n} 张参考图`));
        } else if (p.action === "COLOR_MARKER_SET" || p.action === "COLOR_INJECTION_COMPLETED") {
          // 后端已把颜色写入 marker.json；稍等片刻后重新读取并提示。
          window.setTimeout(refreshMarker, 120);
          const hex = p.payload?.color?.hex ?? "";
          showFlash(p.action === "COLOR_MARKER_SET" ? `取色器设置标记色 ${hex}` : `取色器完成颜色注入 ${hex}`);
        }
      }),
    );
    return () => {
      for (const u of unsubs) void u.then((off) => off());
    };
  }, [load, showFlash, refreshMarker]);

  const persistBoard = async (patch: BoardPatch) => {
    const b = boardRef.current;
    if (!b) return;
    setBoard((prev) => (prev ? { ...prev, ...patch } as Board : prev));
    try {
      const updated = await da.updateBoard(b.id, patch);
      setBoard(updated);
      setSavedAt(Date.now());
    } catch (e) {
      showFlash(`保存失败：${errText(e)}`);
      void load(b.id);
    }
  };

  const patchItem = async (itemId: string, patch: ItemPatch, silent = false) => {
    const b = boardRef.current;
    if (!b) return;
    const updater = (it: BoardItem) => ({ ...it, ...patch });
    setItems((prev) => prev.map((it) => (it.id === itemId ? updater(it) : it)));
    try {
      await da.updateItem(b.id, itemId, patch);
      if (!silent) setSavedAt(Date.now());
    } catch (e) {
      showFlash(`保存失败：${errText(e)}`);
      void load(b.id);
    }
  };

  const selected = useMemo(() => items.find((it) => it.id === selectedId) ?? null, [items, selectedId]);

  const onItemPointerDown = (e: React.PointerEvent<HTMLDivElement>, it: BoardItem) => {
    if (clickThrough) return;
    if (pickMode) {
      // 取色模式：只对图片自身的像素采样，不触发拖动、不读取窗口截图。
      e.stopPropagation();
      e.preventDefault();
      void pickFromItem(it, e.nativeEvent.offsetX, e.nativeEvent.offsetY);
      return;
    }
    e.stopPropagation();
    setSelectedId(it.id);
    e.currentTarget.setPointerCapture(e.pointerId);
    dragRef.current = { itemId: it.id, startX: e.clientX, startY: e.clientY, origX: it.x, origY: it.y, moved: false };
  };

  const onItemPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    if (!d) return;
    const dx = e.clientX - d.startX;
    const dy = e.clientY - d.startY;
    if (Math.abs(dx) + Math.abs(dy) > 2) d.moved = true;
    setItems((prev) => prev.map((it) => (it.id === d.itemId ? { ...it, x: d.origX + dx, y: d.origY + dy } : it)));
  };

  const onItemPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    dragRef.current = null;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    if (!d || !d.moved) return;
    const cur = itemsRef.current.find((it) => it.id === d.itemId);
    if (cur) void patchItem(cur.id, { x: cur.x, y: cur.y });
  };

  const bringToFront = (it: BoardItem) => {
    const maxZ = itemsRef.current.reduce((m, x) => Math.max(m, x.z), 0);
    void patchItem(it.id, { z: maxZ + 1 });
  };

  const removeItem = async (it: BoardItem) => {
    const b = boardRef.current;
    if (!b) return;
    try {
      await da.removeItem(b.id, it.id);
      setItems((prev) => prev.filter((x) => x.id !== it.id));
      setSelectedId(null);
      showFlash("已移除参考图");
    } catch (e) {
      showFlash(`移除失败：${errText(e)}`);
    }
  };

  /** 把画板上的参考图发送回「参考图查找」收藏（经宿主消息总线 drawing.reference.favorite）。 */
  const favoriteToReferenceFinder = async (list: BoardItem[]) => {
    const items = list
      .filter((it) => !!it.dataUrl)
      .map((it) => ({
        title: it.title || "参考图",
        author: it.author || "",
        pageUrl: it.pageUrl || "",
        dataUrl: it.dataUrl,
        width: it.width,
        height: it.height,
        sourceBoard: board?.name || "",
      }));
    if (items.length === 0) {
      showFlash("没有可收藏的参考图");
      return;
    }
    try {
      const res = await api.commSend(DA_PLUGIN_ID, "drawing.reference.favorite", { items, boardId: board?.id, boardName: board?.name || "" });
      if (res?.ok) showFlash(items.length > 1 ? `已收藏 ${items.length} 张参考图到「参考图查找」` : "已收藏到「参考图查找」图库");
      else showFlash(res?.message || "收藏失败：请确认「参考图查找」功能已安装并启用");
    } catch (e) {
      showFlash(`收藏失败：${errText(e)}`);
    }
  };

  const saveLayout = async () => {
    const b = boardRef.current;
    if (!b) return;
    try {
      const res = await da.saveLayout(b.id);
      setSavedAt(res.savedAt || Date.now());
      showFlash("布局已保存");
    } catch (e) {
      showFlash(`保存失败：${errText(e)}`);
    }
  };

  const toggleClickThrough = async () => {
    try {
      await api.pluginWindowCmd(label, "setClickThrough", { enabled: true });
      setClickThrough(true);
      setDragRegion(false);
      setPanelOpen(false);
    } catch (e) {
      showFlash(`无法开启鼠标穿透：${errText(e)}`);
    }
  };

  const toggleAlwaysOnTop = async () => {
    const next = !alwaysOnTop;
    try {
      await api.pluginWindowCmd(label, "setAlwaysOnTop", { enabled: next });
      setAlwaysOnTop(next);
    } catch (e) {
      showFlash(errText(e));
    }
  };

  const closeWindow = async () => {
    try {
      await api.pluginWindowCmd(label, "close", {});
    } catch {
      void getCurrentWindow().close();
    }
  };

  const bgOpacity = board?.bgOpacity ?? 0.55;
  const gridMode = (board?.gridMode ?? "thirds") as GridMode;
  const gridSize = board?.gridSize ?? 80;

  const gridStyle = useMemo<React.CSSProperties>(() => {
    if (gridMode !== "grid") return {};
    const line = "rgba(255,255,255,0.22)";
    return {
      backgroundImage: `linear-gradient(to right, ${line} 1px, transparent 1px), linear-gradient(to bottom, ${line} 1px, transparent 1px)`,
      backgroundSize: `${gridSize}px ${gridSize}px`,
    };
  }, [gridMode, gridSize]);

  const gridLines = useMemo(() => {
    if (gridMode !== "thirds") return [];
    const xs = ["33.3333%", "66.6666%"];
    const lines: Array<{ left?: string; top?: string; vertical: boolean }> = [];
    for (const p of xs) {
      lines.push({ left: p, vertical: true });
      lines.push({ top: p, vertical: false });
    }
    return lines;
  }, [gridMode]);

  return (
    <div
      className="fixed inset-0 select-none overflow-hidden text-white"
      style={{ background: `rgba(14, 16, 26, ${clamp(bgOpacity, 0, 1)})` }}
      onPointerDown={() => setSelectedId(null)}
    >
      {/* 参考图与参考线 */}
      <div className="pointer-events-none absolute inset-0" style={gridStyle}>
        {gridMode === "thirds" &&
          gridLines.map((l, i) => (
            <div
              key={i}
              className="absolute bg-white/25"
              style={l.vertical ? { left: l.left, top: 0, bottom: 0, width: 1 } : { top: l.top, left: 0, right: 0, height: 1 }}
            />
          ))}
        {gridMode === "center" && (
          <>
            <div className="absolute left-1/2 top-0 bottom-0 w-px bg-white/35" />
            <div className="absolute top-1/2 left-0 right-0 h-px bg-white/35" />
          </>
        )}
        {board?.guides && (
          <svg className="absolute inset-0 h-full w-full" preserveAspectRatio="none" viewBox="0 0 100 100">
            <line x1="0" y1="0" x2="100" y2="100" stroke="rgba(255,214,102,0.55)" strokeWidth="0.2" strokeDasharray="1.2 1.2" vectorEffect="non-scaling-stroke" />
            <line x1="100" y1="0" x2="0" y2="100" stroke="rgba(255,214,102,0.55)" strokeWidth="0.2" strokeDasharray="1.2 1.2" vectorEffect="non-scaling-stroke" />
            <line x1="38.2" y1="0" x2="38.2" y2="100" stroke="rgba(120,200,255,0.45)" strokeWidth="0.2" vectorEffect="non-scaling-stroke" />
            <line x1="61.8" y1="0" x2="61.8" y2="100" stroke="rgba(120,200,255,0.45)" strokeWidth="0.2" vectorEffect="non-scaling-stroke" />
          </svg>
        )}
      </div>

      {/* 图片 */}
      {items.map((it) => (
        <div
          key={it.id}
          className={cx(
            "absolute left-0 top-0 origin-top-left",
            !clickThrough && (pickMode ? "cursor-crosshair" : "cursor-move"),
            selectedId === it.id && !clickThrough && "outline outline-2 outline-offset-2 outline-[#7aa2ff]",
          )}
          style={{
            transform: `translate(${it.x}px, ${it.y}px) rotate(${it.rotation}deg) scale(${it.scale * (it.flipH ? -1 : 1)}, ${it.scale * (it.flipV ? -1 : 1)})`,
            transformOrigin: "top left",
            opacity: it.opacity,
            zIndex: it.z,
            pointerEvents: clickThrough ? "none" : "auto",
            touchAction: "none",
          }}
          title={it.title}
          onPointerDown={(e) => onItemPointerDown(e, it)}
          onPointerMove={onItemPointerMove}
          onPointerUp={onItemPointerUp}
          onPointerCancel={onItemPointerUp}
          onDoubleClick={(e) => {
            e.stopPropagation();
            bringToFront(it);
          }}
        >
          {it.dataUrl ? (
            <img
              src={it.dataUrl}
              alt={it.title}
              draggable={false}
              style={{ width: Math.max(40, it.width), height: "auto", display: "block" }}
              className="pointer-events-none rounded-md shadow-[0_10px_30px_rgba(0,0,0,0.45)]"
            />
          ) : (
            <div className="flex items-center justify-center rounded-md bg-white/10 text-[12px] text-white/70" style={{ width: Math.max(40, it.width), height: 120 }}>
              缺少图片数据
            </div>
          )}
        </div>
      ))}

      {/* 顶部工具条 */}
      {!clickThrough && (
        <div
          className="absolute inset-x-0 top-0 z-50 flex h-11 items-center justify-between gap-2 border-b border-white/10 bg-[#0f1120]/85 px-2 backdrop-blur"
          data-tauri-drag-region
          style={{ cursor: "grab" }}
          onPointerDown={() => setDragRegion(true)}
          onPointerUp={() => setDragRegion(false)}
        >
          <div className="pointer-events-none flex min-w-0 flex-1 items-center gap-2 px-1">
            <span className="truncate text-[12.5px] font-semibold">{board?.name ?? "参考画板"}</span>
            <span className="shrink-0 text-[11px] text-white/55">{items.length} 张参考图</span>
            {savedAt && (
              <span className="hidden shrink-0 items-center gap-1 text-[11px] text-[#8be9c0] sm:inline-flex">
                <Check className="h-3 w-3" /> 已保存 {timeText(savedAt)}
              </span>
            )}
            {marker && (
              <span className="inline-flex shrink-0 items-center gap-1 rounded-full border border-white/15 bg-white/10 px-1.5 py-0.5 text-[10.5px] text-white/85" title="取色器发送的辅助标记颜色">
                <span className="h-2.5 w-2.5 rounded-sm ring-1 ring-white/40" style={{ background: marker.hex }} />
                标记 <span className="font-mono">{marker.hex}</span>
              </span>
            )}
            {dragRegion && <span className="shrink-0 text-[11px] text-white/40">拖动窗口…</span>}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <button title="保存布局" onClick={() => void saveLayout()} className="focus-ring flex h-8 items-center gap-1 rounded-lg px-2 text-[11.5px] text-white/85 hover:bg-white/10">
              <Save className="h-3.5 w-3.5" /> 保存
            </button>
            <button
              title="对参考图取色（采样图片原始像素，不截屏）；取到的颜色可发送到「屏幕取色器」"
              onClick={() => {
                setPickMode((v) => !v);
                setPicked(null);
              }}
              className={cx("focus-ring flex h-8 items-center gap-1 rounded-lg px-2 text-[11.5px] hover:bg-white/10", pickMode ? "bg-[#4b6bff]/70 text-white" : "text-white/85")}
            >
              <Pipette className="h-3.5 w-3.5" /> 图片取色
            </button>
            <button
              title="网格与参考线"
              onClick={() => setPanelOpen((v) => !v)}
              className={cx("focus-ring flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/10", panelOpen ? "bg-white/15 text-[#9bb8ff]" : "text-white/85")}
            >
              <Grid3x3 className="h-4 w-4" />
            </button>
            <button
              title={alwaysOnTop ? "取消置顶" : "窗口置顶"}
              onClick={() => void toggleAlwaysOnTop()}
              className={cx("focus-ring flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/10", alwaysOnTop ? "text-[#9bb8ff]" : "text-white/70")}
            >
              {alwaysOnTop ? <Pin className="h-4 w-4" /> : <PinOff className="h-4 w-4" />}
            </button>
            <button title="鼠标穿透（开启后请在主程序关闭）" onClick={() => void toggleClickThrough()} className="focus-ring flex h-8 items-center gap-1 rounded-lg px-2 text-[11.5px] text-white/85 hover:bg-white/10">
              <MousePointerClick className="h-3.5 w-3.5" /> 穿透
            </button>
            <button title="关闭画板" onClick={() => void closeWindow()} className="focus-ring flex h-8 w-8 items-center justify-center rounded-lg text-white/85 hover:bg-danger">
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>
      )}

      {/* 参考图取色浮层：采样图片自身像素，结果经功能总线发送到取色器 */}
      {(pickMode || picked) && !clickThrough && (
        <div
          className="absolute bottom-3 left-1/2 z-50 flex -translate-x-1/2 flex-wrap items-center gap-2 rounded-2xl border border-white/15 bg-[#141629]/95 px-3 py-2 text-[12px] text-white shadow-2xl backdrop-blur"
          onPointerDown={(e) => e.stopPropagation()}
        >
          {pickMode ? (
            <>
              <Pipette className="h-4 w-4 text-[#9bb8ff]" />
              <span>取色模式：点击任意参考图的图片区域采样其真实像素（透明区域不采样）</span>
              <button className="focus-ring rounded-lg bg-white/10 px-2 py-1 text-[11.5px] hover:bg-white/20" onClick={() => setPickMode(false)}>
                取消
              </button>
            </>
          ) : (
            picked && (
              <>
                <span className="h-7 w-7 shrink-0 rounded-lg ring-1 ring-white/30" style={{ background: picked.hex }} />
                <div className="mr-1 leading-4">
                  <div className="font-mono text-[13px] font-semibold">{picked.hex}</div>
                  <div className="text-[10.5px] text-white/55">
                    rgb({picked.r}, {picked.g}, {picked.b}) · 来自「{picked.title}」的图片像素
                  </div>
                </div>
                <button
                  className="focus-ring rounded-lg bg-[#4b6bff] px-2.5 py-1 text-[11.5px] font-medium hover:bg-[#5c79ff] disabled:opacity-50"
                  disabled={pickBusy}
                  onClick={() => void sendPickedToPicker(false)}
                >
                  发送到取色器
                </button>
                <button
                  className="focus-ring rounded-lg bg-white/10 px-2.5 py-1 text-[11.5px] hover:bg-white/20 disabled:opacity-50"
                  disabled={pickBusy}
                  onClick={() => void sendPickedToPicker(true)}
                >
                  收藏并发送
                </button>
                <button className="focus-ring rounded-lg px-2 py-1 text-[11.5px] text-white/70 hover:bg-white/10" onClick={() => setPicked(null)}>
                  关闭
                </button>
              </>
            )
          )}
        </div>
      )}

      {/* 网格 / 背景设置面板 */}
      {panelOpen && !clickThrough && board && (
        <div className="absolute right-2 top-12 z-50 w-[260px] space-y-3 rounded-xl border border-white/15 bg-[#141629]/95 p-3 text-[12px] shadow-2xl backdrop-blur">
          <div>
            <div className="mb-1.5 text-white/65">辅助网格</div>
            <div className="grid grid-cols-4 gap-1">
              {GRID_MODES.map((m) => (
                <button
                  key={m.value}
                  onClick={() => void persistBoard({ gridMode: m.value })}
                  className={cx(
                    "focus-ring rounded-lg px-1 py-1.5 text-[11.5px]",
                    gridMode === m.value ? "bg-[#4b6bff] text-white" : "bg-white/8 text-white/75 hover:bg-white/15",
                  )}
                >
                  {m.label}
                </button>
              ))}
            </div>
          </div>
          {gridMode === "grid" && (
            <label className="block">
              <div className="mb-1 flex justify-between text-white/65">
                <span>网格间距</span>
                <span className="font-mono">{gridSize}px</span>
              </div>
              <input
                type="range"
                min={20}
                max={200}
                step={10}
                value={gridSize}
                onChange={(e) => void persistBoard({ gridSize: Number(e.target.value) })}
                className="w-full accent-[#4b6bff]"
              />
            </label>
          )}
          <label className="flex items-center justify-between">
            <span className="text-white/75">绘画辅助线（对角 + 黄金分割）</span>
            <input type="checkbox" checked={board.guides} onChange={(e) => void persistBoard({ guides: e.target.checked })} className="accent-[#4b6bff]" />
          </label>
          <label className="block">
            <div className="mb-1 flex justify-between text-white/65">
              <span>画板背景不透明度</span>
              <span className="font-mono">{Math.round(bgOpacity * 100)}%</span>
            </div>
            <input
              type="range"
              min={0}
              max={100}
              step={5}
              value={Math.round(bgOpacity * 100)}
              onChange={(e) => void persistBoard({ bgOpacity: Number(e.target.value) / 100 })}
              className="w-full accent-[#4b6bff]"
            />
          </label>
        </div>
      )}

      {/* 选中图片的工具条 */}
      {selected && !clickThrough && (
        <div
          className="absolute bottom-3 left-1/2 z-50 flex -translate-x-1/2 flex-wrap items-center justify-center gap-1 rounded-xl border border-white/15 bg-[#141629]/95 px-2 py-1.5 text-[11.5px] shadow-2xl backdrop-blur"
          onPointerDown={(e) => e.stopPropagation()}
        >
          <span className="max-w-[140px] truncate px-1.5 text-white/70" title={selected.title}>
            {selected.title || "参考图"}
          </span>
          <IconBtn title="缩小" onClick={() => void patchItem(selected.id, { scale: clamp(selected.scale - 0.1, 0.05, 8) })}>
            <ZoomOut className="h-4 w-4" />
          </IconBtn>
          <span className="w-10 text-center font-mono text-white/80">{Math.round(selected.scale * 100)}%</span>
          <IconBtn title="放大" onClick={() => void patchItem(selected.id, { scale: clamp(selected.scale + 0.1, 0.05, 8) })}>
            <ZoomIn className="h-4 w-4" />
          </IconBtn>
          <Divider />
          <IconBtn title="逆时针旋转 15°" onClick={() => void patchItem(selected.id, { rotation: selected.rotation - 15 })}>
            <RotateCcw className="h-4 w-4" />
          </IconBtn>
          <span className="w-10 text-center font-mono text-white/80">{Math.round(selected.rotation)}°</span>
          <IconBtn title="顺时针旋转 15°" onClick={() => void patchItem(selected.id, { rotation: selected.rotation + 15 })}>
            <RotateCw className="h-4 w-4" />
          </IconBtn>
          <Divider />
          <IconBtn title="水平翻转" active={selected.flipH} onClick={() => void patchItem(selected.id, { flipH: !selected.flipH })}>
            <FlipHorizontal2 className="h-4 w-4" />
          </IconBtn>
          <IconBtn title="垂直翻转" active={selected.flipV} onClick={() => void patchItem(selected.id, { flipV: !selected.flipV })}>
            <FlipVertical2 className="h-4 w-4" />
          </IconBtn>
          <Divider />
          <label className="flex items-center gap-1.5 px-1" title="透明度">
            <span className="text-white/60">透明</span>
            <input
              type="range"
              min={10}
              max={100}
              step={5}
              value={Math.round(selected.opacity * 100)}
              onChange={(e) => void patchItem(selected.id, { opacity: Number(e.target.value) / 100 }, true)}
              onPointerUp={() => void patchItem(selected.id, { opacity: selected.opacity })}
              className="w-20 accent-[#4b6bff]"
            />
            <span className="w-8 text-right font-mono text-white/75">{Math.round(selected.opacity * 100)}%</span>
          </label>
          <Divider />
          <IconBtn title="置于顶层" onClick={() => bringToFront(selected)}>
            <ArrowUpToLine className="h-4 w-4" />
          </IconBtn>
          <IconBtn title="收藏到参考图查找（写入其本地图库，经宿主总线联动）" onClick={() => void favoriteToReferenceFinder([selected])}>
            <Star className="h-4 w-4" />
          </IconBtn>
          <IconBtn title="移除参考图" danger onClick={() => void removeItem(selected)}>
            <Trash2 className="h-4 w-4" />
          </IconBtn>
        </div>
      )}

      {/* 状态提示 */}
      {clickThrough && (
        <div className="pointer-events-none absolute left-2 top-2 z-50 rounded-lg bg-black/65 px-2.5 py-1 text-[11.5px] text-white/85">
          鼠标穿透已开启 · 请回到 ArtKit「绘画辅助」主页面关闭
        </div>
      )}
      {flash && (
        <div className="pointer-events-none absolute left-1/2 top-14 z-50 -translate-x-1/2 rounded-lg bg-black/75 px-3 py-1.5 text-[12px] text-white">
          {flash}
        </div>
      )}
      {!clickThrough && !loading && !error && items.length === 0 && board && (
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
          <div className="rounded-xl bg-black/45 px-4 py-3 text-center text-[12.5px] text-white/80">
            画板还是空的
            <div className="mt-1 text-[11.5px] text-white/55">在「参考图查找」中点击「发送到绘画辅助」，参考图会出现在这里。</div>
          </div>
        </div>
      )}
      {loading && (
        <div className="absolute inset-0 z-40 flex items-center justify-center bg-black/35">
          <Spinner className="h-5 w-5 text-white" />
        </div>
      )}
      {error && !loading && (
        <div className="absolute inset-x-0 top-16 z-40 mx-auto max-w-[420px] rounded-xl border border-danger/40 bg-danger/20 px-3 py-2 text-center text-[12px] text-white">
          {error}
        </div>
      )}
    </div>
  );
}

function IconBtn({
  title,
  onClick,
  children,
  active = false,
  danger = false,
}: {
  title: string;
  onClick: () => void;
  children: React.ReactNode;
  active?: boolean;
  danger?: boolean;
}) {
  return (
    <button
      title={title}
      onClick={onClick}
      className={cx(
        "focus-ring flex h-7 w-7 items-center justify-center rounded-lg hover:bg-white/12",
        active ? "bg-[#4b6bff]/70 text-white" : danger ? "text-[#ff9b9b] hover:bg-danger/70 hover:text-white" : "text-white/85",
      )}
    >
      {children}
    </button>
  );
}

function Divider() {
  return <span className="mx-0.5 h-5 w-px bg-white/15" />;
}