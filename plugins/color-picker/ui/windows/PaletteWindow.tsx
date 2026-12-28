// 独立调色小窗（宿主 palette 窗口）：
// - 深色界面；HSL / HSV / V-HSV 色轮、藏色盘与 RGB / HSL / HSV / V-HSV / LAB / LCH / CMYK 滑块均为独立模块
// - 模块可自由加入、移出、拖动排序，布局持久化；内置多套模块预设并支持保存自定义预设一键切换
// - 扁平平铺不加卡片边框，也不提供上下移动箭头
// - 面板宽度可自定义；高度随模块内容自动适应，无内部纵向滚动条，有多少模块就完整显示多少
// - 临时固定 / 长期固定；快捷键可在面板内直接修改
// - 可开启「仅绘画软件运行时允许快捷键呼出」
// - 颜色变化可实时同步到已连接的绘画软件；支持复制 HEX/RGB 与保存到最近记录

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { DragEvent as ReactDragEvent, PointerEvent as ReactPointerEvent } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { PhysicalPosition } from "@tauri-apps/api/dpi";
import { Button, Input } from "@heroui/react";
import { Switch } from "@/plugin-sdk";
import {
  Check,
  GripVertical,
  LayoutGrid,
  Lock,
  Plus,
  RotateCcw,
  Ruler,
  Settings2,
  Unlock,
  X,
} from "lucide-react";
import { api, errText } from "@/plugin-sdk";
import { useI18n } from "@/i18n";
import { applyTheme } from "@/plugin-sdk";
import { GradientPicker } from "../paletteWidgets";
import { ColorWheel, FgBgSwatches, SquareShapeIcon, TriangleShapeIcon } from "./palette/PaletteColorWheel";
import { CangseBoard } from "./palette/CangseBoard";
import { PaletteTitleBar } from "./palette/PaletteTitleBar";
import { PaletteModuleCard } from "./palette/PaletteModuleCard";
import { PaletteModuleBody } from "./palette/PaletteModuleBody";
import { usePaletteFreeLayout } from "./palette/usePaletteFreeLayout";
import { usePaletteWriteSync } from "./palette/usePaletteWriteSync";
import { PaletteSettingsPopover } from "./palette/PaletteSettingsPopover";
import { SLIDER_THUMB_CLASS, type ColorSlot, type RGB, type WheelShape } from "./palette/paletteTypes";
import type { HotkeyBinding, PaletteState } from "@/plugin-sdk";
import {
  CHANNELS,
  COLOR_MODELS,
  COLOR_WHEEL_MODES,
  channelGradientFromValues,
  clamp,
  clamp255,
  hexToRgb,
  hslToRgb,
  hsvToRgb,
  labToRgbGamut,
  modelToRgb,
  nearestInGamutLab,
  normHue,
  rgbToHex,
  rgbToLab,
  rgbToModel,
  rgbToVhsv,
  vhsvToRgb,
  type ColorModel,
  type ColorWheelMode,
} from "../colorMath";
import { useHueMemory } from "../hueMemory";
import {
  adapterLabel,
  changeToColor,
  cp,
  isConnected,
  type AdapterStatus,
  type HistoryListResult,
  type LinkColorChange,
  type SoftwarePollResult,
  type SoftwareStatuses,
  type WriteResult,
} from "../cp";


import {
  EV_COLOR_PICKED,
  EV_PALETTE_STATE,
  EV_PALETTE_COLOR,
  EV_PALETTE_MODULE,
  EV_PALETTE_MODULE_READY,
  EV_PALETTE_SWATCHES,
  EV_PALETTE_LIBRARY_DRAG,
  EV_PALETTE_LIBRARY_CLOSE,
  EV_PALETTE_FADE,
  PANEL_BASE_W,
  PANEL_BASE_W_SINGLE,
  PANEL_SCALE_MIN,
  PANEL_SCALE_MAX,
  STORAGE_PANEL_SCALE,
  loadPanelScale,
  EV_COMM_MESSAGE,
  EV_PLUGIN_EVENT,
  STORAGE_LAYOUT_CACHE,
  STORAGE_SWATCHES,
  STORAGE_CURRENT_RGB,
  STORAGE_FREE_LAYOUT,
  STORAGE_WHEEL_SHAPES,
  STORAGE_WHEEL_SHAPE,
  STORAGE_HISTORY,
  STORAGE_HISTORY_MIGRATED,
  STORAGE_BG_RGB,
  PICKER_ID,
  PALETTE_ACTION,
  PALETTE_THEME_VARS,
  loadFreeLayout,
  paletteSurfaceVars,
  SLIDER_MODEL_IDS,
  MODULE_DEFS,
  MODULE_MAP,
  DEFAULT_LAYOUT,
  normalizeList,
  normalizeLayout,
  sameLayout,
  looksLikeLegacyDefaultLayout,
  loadLayoutCache,
  cacheLayout,
  loadSwatches,
  colorText,
  mixToward,
  roundRgb,
  sameRgb,
  writeId,
  loadWheelShape,
  HISTORY_MAX,
  loadHistory,
  saveHistory,
  loadBgRgb,
  type FreeCardPos,
  type SliderModuleId,
  type ModuleId,
  type ModuleDef,
  type PanelColumn,
  type PanelLayout,
  type CopyKind,
} from "./palette/paletteStorage";
export * from "./palette/paletteStorage";
/* ============================== 主窗口组件 ============================== */

export function PaletteWindow() {
  const { t: uiT } = useI18n();
  const [rgb, setRgbState] = useState<RGB>({ r: 70, g: 110, b: 210 });
  const [layout, setLayout] = useState<PanelLayout>(loadLayoutCache);
  const layoutRef = useRef<PanelLayout>(layout);
  layoutRef.current = layout;
  const modules = useMemo<ModuleId[]>(() => [...layout.left, ...layout.right], [layout]);
  const [editMode, setEditMode] = useState(false);
  const [dragModule, setDragModule] = useState<ModuleId | null>(null);
  const [dropTarget, setDropTarget] = useState<{ col: PanelColumn; id: ModuleId | null } | null>(null);
  const [adapters, setAdapters] = useState<AdapterStatus[]>([]);
  const [paletteState, setPaletteState] = useState<PaletteState | null>(null);
  const liveSync = paletteState?.liveSync ?? true;
  const [panelW, setPanelW] = useState(400);
  const [panelH, setPanelH] = useState(640);
  const [panelScale, setPanelScale] = useState<number>(loadPanelScale);
  const panelScaleRef = useRef(panelScale);
  panelScaleRef.current = panelScale;
  const scaleWrapRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const fitRafRef = useRef<number | null>(null);
  const paletteReadySentRef = useRef(false);
  const [showSize, setShowSize] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [libDragCol, setLibDragCol] = useState<PanelColumn | null>(null);
  const libDragDepthRef = useRef(0);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const [shortcutBinding, setShortcutBinding] = useState<HotkeyBinding | null>(null);
  const [shortcutDraft, setShortcutDraft] = useState("");
  const [shortcutSaving, setShortcutSaving] = useState(false);
  const [shortcutMsg, setShortcutMsg] = useState<{ tone: "ok" | "err"; text: string } | null>(null);
  const [swatches, setSwatches] = useState<string[]>(() => loadSwatches());
  const [history, setHistory] = useState<string[]>(loadHistory);
  const [fgRgb, setFgRgb] = useState<RGB>({ r: 70, g: 110, b: 210 });
  const [bgRgb, setBgRgb] = useState<RGB>(() => loadBgRgb());
  const [activeSlot, setActiveSlot] = useState<ColorSlot>("fg");
  const [wheelShape, setWheelShape] = useState<WheelShape>(loadWheelShape);
  const [status, setStatus] = useState<string>("");
  const [writing, setWriting] = useState(false);
  const [copiedHex, setCopiedHex] = useState(false);
  const copiedTimerRef = useRef<number | null>(null);
  const [systemDark, setSystemDark] = useState(() => {
    try {
      return window.matchMedia("(prefers-color-scheme: dark)").matches;
    } catch {
      return true;
    }
  });
  const [freeLayout, setFreeLayout] = useState<Record<string, FreeCardPos>>(loadFreeLayout);
  const freeLayoutRef = useRef<Record<string, FreeCardPos>>(freeLayout);
  freeLayoutRef.current = freeLayout;
  const [canvasHeight, setCanvasHeight] = useState(240);
  const [movingCard, setMovingCard] = useState<ModuleId | null>(null);
  const canvasRef = useRef<HTMLDivElement | null>(null);
  const cardRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const stackTopsRef = useRef<Record<string, number>>({});
  const customLayoutPrevRef = useRef(false);

  const paletteThemePref = paletteState?.theme ?? "system";
  const effectiveTheme: "dark" | "light" = paletteThemePref === "system" ? (systemDark ? "dark" : "light") : paletteThemePref;
  // 调色面板固定使用左右两栏卡片布局（旧「自由摆放」模式不再生效）。
  const customLayout = false;
  const bgMode = paletteState?.background ?? "transparent";
  const frosted = bgMode === "blur" || bgMode === "glass";
  const solidBg = bgMode === "solid";

  const rgbRef = useRef(rgb);
  rgbRef.current = rgb;
  const fgRef = useRef<RGB>(rgb);
  const bgRef = useRef<RGB>(bgRgb);
  const activeSlotRef = useRef<ColorSlot>("fg");
  const adaptersRef = useRef(adapters);
  adaptersRef.current = adapters;
  const lastSyncedRef = useRef<string>("");
  /** 最近一次已应用到面板的屏幕取色结果，避免重复应用或覆盖用户后续手动调色。 */
  const lastPickedRef = useRef<string>("");
  // 调色面板被宿主隐藏时暂停定时轮询：面板窗口常驻隐藏，不能让后台 1.2s 轮询持续存在。
  const paletteVisibleRef = useRef(false);
  const liveSyncRef = useRef(liveSync);
  liveSyncRef.current = liveSync;
  const initialRef = useRef(true);
  // 初始历史色就绪后，允许第一次 software.poll 用前台绘画软件实时色对齐面板一次。
  const initialSyncPendingRef = useRef(false);
  const sizeTimerRef = useRef<number | null>(null);
  // 最终确认写入失败时的有限重试状态（只补发失败适配器，最多 2 次；改色自动取消）。
  const confirmRetryRef = useRef<{ timer: number | null; attempts: number; key: string }>({ timer: null, attempts: 0, key: "" });
  // 外部绘画软件改色后，把颜色从调色面板广播到其余已连接的绘画软件；由下方 writeToSoftware 绑定。
  const broadcastExternalRef = useRef<(targetHex: string, slot: ColorSlot, sourceId?: string) => void>(() => undefined);
  const pendingBroadcastRef = useRef<{ targetHex: string; slot: ColorSlot; sourceId?: string } | null>(null);
  const lastBroadcastRef = useRef<{ key: string; at: number }>({ key: "", at: 0 });
  // 新连接上的绘画软件自动补发当前调色面板颜色（首次连接基线不主动改写软件当前色）。
  const knownConnectedRef = useRef<Set<string> | null>(null);
  const pushTargetsRef = useRef<(targetHex: string, slot: ColorSlot, targets: string[]) => void>(() => undefined);

  const hex = rgbToHex(rgb.r, rgb.g, rgb.b);
  const hexRef = useRef(hex);
  hexRef.current = hex;
  // 灰/白/黑时 RGB 无法表示色相；由面板统一记住最近一次有效色相，色轮与色相/饱和度滑块共用。
  const { hue: preservedHue, rememberHue } = useHueMemory(rgb);
  const connected = useMemo(() => adapters.filter(isConnected), [adapters]);
  // 双栏 400 基准宽；只有一栏有模块时收窄到 240，不再强制撑满双栏宽度。
  const twoColumns = layout.left.length > 0 && layout.right.length > 0;
  const baseW = twoColumns ? PANEL_BASE_W : PANEL_BASE_W_SINGLE;

  // 当前正在编辑的是前景色还是背景色；所有调色入口都写进选中的槽位。
  const setRgb = useCallback((next: RGB) => {
    if (activeSlotRef.current === "bg") {
      bgRef.current = next;
      setBgRgb(next);
    } else {
      fgRef.current = next;
      setFgRgb(next);
    }
    setRgbState(next);
  }, []);

  const selectSlot = useCallback((slot: ColorSlot) => {
    if (activeSlotRef.current === slot) return;
    activeSlotRef.current = slot;
    setActiveSlot(slot);
    const next = slot === "fg" ? fgRef.current : bgRef.current;
    const nextHex = rgbToHex(next.r, next.g, next.b);
    lastSyncedRef.current = nextHex;
    hexRef.current = nextHex;
    setRgbState(next);
    setStatus(`编辑${slot === "fg" ? "前景" : "背景"} ${nextHex}`);
  }, []);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_BG_RGB, rgbToHex(bgRgb.r, bgRgb.g, bgRgb.b));
    } catch {
      /* ignore */
    }
  }, [bgRgb]);

  /* --------------------------- 主题 / 窗口透明底 --------------------------- */

  // 跟随系统时监听系统深浅色变化。
  useEffect(() => {
    let mq: MediaQueryList | null = null;
    try {
      mq = window.matchMedia("(prefers-color-scheme: dark)");
    } catch {
      return;
    }
    const onChange = () => setSystemDark(!!mq?.matches);
    onChange();
    try {
      mq.addEventListener("change", onChange);
    } catch {
      mq.addListener(onChange);
    }
    return () => {
      try {
        mq?.removeEventListener("change", onChange);
      } catch {
        mq?.removeListener(onChange);
      }
    };
  }, []);

  useEffect(() => {
    const root = document.documentElement;
    const body = document.body;
    const prevRootBg = root.style.background;
    const prevBodyBg = body.style.background;
    const prevVars = new Map<string, string>();
    const themeVars = { ...PALETTE_THEME_VARS[effectiveTheme], ...paletteSurfaceVars(effectiveTheme, bgMode) };
    for (const key of Object.keys(themeVars)) prevVars.set(key, root.style.getPropertyValue(key));
    root.style.background = "transparent";
    body.style.background = "transparent";
    applyTheme(effectiveTheme);
    for (const [key, value] of Object.entries(themeVars)) root.style.setProperty(key, value);
    return () => {
      root.style.background = prevRootBg;
      body.style.background = prevBodyBg;
      for (const [key, value] of prevVars) {
        if (value) root.style.setProperty(key, value);
        else root.style.removeProperty(key);
      }
    };
  }, [effectiveTheme, bgMode]);

  useEffect(() => {
    return () => {
      if (sizeTimerRef.current) window.clearTimeout(sizeTimerRef.current);
      if (copiedTimerRef.current) window.clearTimeout(copiedTimerRef.current);
      if (fitRafRef.current !== null) window.cancelAnimationFrame(fitRafRef.current);
      if (confirmRetryRef.current.timer !== null) window.clearTimeout(confirmRetryRef.current.timer);
    };
  }, []);

  /* --------------------- 自定义窗口：模块卡片自由摆放 --------------------- */

  const {
    estimateModuleHeight,
    updateCardPos,
    persistFreeLayout,
    startCardMove,
    startCardResize,
    resetFreeLayout,
  } = usePaletteFreeLayout({
    customLayout,
    modules,
    freeLayout,
    setFreeLayout,
    freeLayoutRef,
    stackTopsRef,
    customLayoutPrevRef,
    panelW,
    swatchesLength: swatches.length,
    editMode,
    setMovingCard,
    canvasRef,
    cardRefs,
    setCanvasHeight,
    effectiveTheme,
    bgMode,
    setStatus,
  });

  /* --------------------------- 面板高度随内容自适应 --------------------------- */

  // 整体等比缩放：内容始终以固定基准宽度排版，通过 CSS transform 缩放；
  // 高度读取不受 transform 影响的 offsetHeight，乘以同一缩放比例得到窗口目标高度。
  const scaleDragRef = useRef(false);
  const fitHeightToContent = useCallback((scaleOverride?: number) => {
    const box = scaleWrapRef.current;
    if (!box || scaleDragRef.current) return;
    const s = scaleOverride ?? panelScaleRef.current;
    const minH = paletteState?.minHeight ?? 200;
    const maxH = paletteState?.maxHeight ?? 4000;
    const measuredCss = Math.ceil(box.offsetHeight);
    // 布局尚未完成/被隐藏时可能读到 0 或很小的高度，不能拿它去缩窗口，否则面板会被裁成一小条。
    if (measuredCss < 60) return;
    const nw = Math.round(clamp(baseW * s, 240, 560));
    // 高度按实际缩放后的像素向上取整，避免小数像素向下舍入导致底部 1px 被裁；
    // 同时不超过当前显示器可用高度，模块较多时也不会长出屏幕被裁掉底部。
    const screenCap = typeof window !== "undefined" && window.screen?.availHeight
      ? Math.max(minH, Math.floor(window.screen.availHeight - 8))
      : maxH;
    const effectiveMaxH = Math.max(minH, Math.min(maxH, screenCap));
    const nh = Math.round(clamp(Math.ceil(measuredCss * s - 0.001), minH, effectiveMaxH));
    setPanelH(nh);
    if (Math.abs(window.innerHeight - nh) > 2 || Math.abs(window.innerWidth - nw) > 2) {
      void api
        .paletteSetSize(nw, nh)
        .then((st) => {
          setPaletteState(st);
        })
        .catch(() => undefined);
    }
  }, [baseW, paletteState?.minHeight, paletteState?.maxHeight]);

  useEffect(() => {
    const el = contentRef.current;
    if (!el) return;
    let disposed = false;
    const schedule = () => {
      if (disposed) return;
      if (fitRafRef.current !== null) window.cancelAnimationFrame(fitRafRef.current);
      fitRafRef.current = window.requestAnimationFrame(() => {
        fitRafRef.current = null;
        fitHeightToContent();
      });
    };
    const ro = new ResizeObserver(schedule);
    ro.observe(el);
    schedule();
    return () => {
      disposed = true;
      ro.disconnect();
      if (fitRafRef.current !== null) {
        window.cancelAnimationFrame(fitRafRef.current);
        fitRafRef.current = null;
      }
    };
  }, [fitHeightToContent]);

  // 首帧稳定后再通知宿主“面板可显示”：等字体与状态加载完成、两次 RAF 排版结束、并完成一次尺寸同步。
  // 这样宿主不会在 WebView2 尚未画完时把窗口显示出来，避免空白或只显示半截内容。
  useEffect(() => {
    if (paletteReadySentRef.current) return;
    let cancelled = false;
    const finish = async () => {
      if (cancelled || paletteReadySentRef.current) return;
      try {
        await document.fonts?.ready;
      } catch {
        /* ignore */
      }
      await new Promise<void>((resolve) => {
        window.requestAnimationFrame(() => window.requestAnimationFrame(() => resolve()));
      });
      if (cancelled || paletteReadySentRef.current) return;
      fitHeightToContent();
      window.setTimeout(() => {
        if (cancelled || paletteReadySentRef.current) return;
        paletteReadySentRef.current = true;
        void api.paletteMarkReady().catch(() => undefined);
      }, 70);
    };
    const timer = window.setTimeout(() => void finish(), paletteState ? 60 : 500);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [fitHeightToContent, paletteState]);

  /* ----------------------------- 状态 / 初始颜色 ---------------------------- */

  const applyPaletteState = useCallback((st: PaletteState) => {
    paletteVisibleRef.current = !!st.visible;
    setPaletteState(st);
    // 屏幕取色确认后宿主会把结果写进状态快照；面板被取色挂起、隐藏重建或错过事件时，
    // 在这里补齐同步到前景色，保证取色结果一定进入调色面板。
    const picked = (st.lastPickedHex ?? "").trim().toUpperCase();
    if (picked && picked !== lastPickedRef.current) {
      const next = hexToRgb(picked);
      if (next) {
        lastPickedRef.current = picked;
        fgRef.current = next;
        setRgb(next);
      }
    }
    setPanelW(Math.round(st.width));
    setPanelH(Math.round(st.height));
    if (st.layout) {
      // normalizeLayout 会自动合并旧 wheel-hsl、剔除已下线的 wheel-vhsv / sliders-vhsv。
      const next = normalizeLayout(st.layout);
      if (!sameLayout(next, layoutRef.current)) {
        layoutRef.current = next;
        setLayout(next);
        cacheLayout(next);
      }
    }
  }, []);

  const refreshState = useCallback(async () => {
    try {
      const st = await api.paletteGetState();
      applyPaletteState(st);
      let next = normalizeLayout(st.layout ?? layoutRef.current);
      if (looksLikeLegacyDefaultLayout(next)) next = DEFAULT_LAYOUT;
      // 一次性把「历史颜色」模块补进已有布局（紧跟在色板后面）。
      if (!localStorage.getItem(STORAGE_HISTORY_MIGRATED)) {
        try { localStorage.setItem(STORAGE_HISTORY_MIGRATED, "1"); } catch { /* ignore */ }
        if (!next.left.includes("history") && !next.right.includes("history")) {
          const left = [...next.left];
          const at = left.indexOf("swatches");
          if (at >= 0) left.splice(at + 1, 0, "history");
          else left.push("history");
          next = { left, right: next.right };
        }
      }
      const rawIds = [...(st.layout?.left ?? []), ...(st.layout?.right ?? [])];
      const cleanIds = [...next.left, ...next.right];
      if (rawIds.length !== cleanIds.length || rawIds.some((x, i) => x !== cleanIds[i])) {
        layoutRef.current = next;
        setLayout(next);
        cacheLayout(next);
        void api.paletteSetLayout(next.left, next.right).catch(() => undefined);
      }
    } catch {
      /* ignore */
    }
  }, [applyPaletteState]);

  const loadShortcut = useCallback(async () => {
    try {
      const list = await api.listShortcuts();
      const b = list.find((x) => x.pluginId === PICKER_ID && x.action === PALETTE_ACTION) ?? null;
      setShortcutBinding(b);
      setShortcutDraft(b?.shortcut ?? "");
    } catch {
      /* ignore */
    }
  }, []);

  useEffect(() => {
    void loadShortcut();
  }, [loadShortcut]);

  const loadSoftware = useCallback(async () => {
    try {
      const res = await cp<SoftwareStatuses>("software.status", {});
      setAdapters((res.adapters ?? []).filter((a) => a.id !== "sai1"));
    } catch {
      setAdapters([]);
    }
  }, []);

  const labelForAdapter = useCallback((id: string): string => {
    const a = adaptersRef.current.find((x) => x.id === id);
    const base = a ? adapterLabel(a) : id || "绘画软件";
    return a?.version ? `${base} v${a.version}` : base;
  }, []);

  // 绘画软件里改了颜色：前景 / 背景色都同步回调色面板；默认再把新颜色广播到其余已打开的软件。
  const applyExternalChange = useCallback(
    (ch: LinkColorChange | null | undefined, propagate = true) => {
      const c = changeToColor(ch);
      if (!c) return;
      const fgNext = { r: c.r, g: c.g, b: c.b };
      fgRef.current = fgNext;
      setFgRgb((prev) => (sameRgb(prev, fgNext) ? prev : fgNext));
      let changed = false;
      let broadcastHex: string | null = null;
      const broadcastSlot = activeSlotRef.current;
      if (broadcastSlot === "fg") {
        lastSyncedRef.current = c.hex;
        if (hexRef.current !== c.hex) {
          hexRef.current = c.hex;
          setRgbState(fgNext);
          changed = true;
          broadcastHex = c.hex;
        }
      }
      const bgParsed = ch?.color?.bgHex ? hexToRgb(ch.color.bgHex) : null;
      if (bgParsed) {
        const bgNext = { r: bgParsed.r, g: bgParsed.g, b: bgParsed.b };
        const bgHexNext = rgbToHex(bgNext.r, bgNext.g, bgNext.b);
        bgRef.current = bgNext;
        setBgRgb((prev) => (sameRgb(prev, bgNext) ? prev : bgNext));
        if (broadcastSlot === "bg") {
          lastSyncedRef.current = bgHexNext;
          if (hexRef.current !== bgHexNext) {
            hexRef.current = bgHexNext;
            setRgbState(bgNext);
            changed = true;
            broadcastHex = bgHexNext;
          }
        }
      }
      if (changed) {
        setStatus(`已从 ${labelForAdapter(c.adapterId)} 同步颜色`);
        if (propagate && broadcastHex) {
          const key = `${broadcastSlot}|${broadcastHex}|${c.adapterId}`;
          const now = Date.now();
          if (lastBroadcastRef.current.key !== key || now - lastBroadcastRef.current.at > 120) {
            lastBroadcastRef.current = { key, at: now };
            broadcastExternalRef.current(broadcastHex, broadcastSlot, c.adapterId);
          }
        }
      }
    },
    [labelForAdapter],
  );

  const softwarePollBusyRef = useRef(false);
  const pollSoftware = useCallback(async () => {
    if (softwarePollBusyRef.current) return;
    softwarePollBusyRef.current = true;
    try {
      const res = await cp<SoftwarePollResult>("software.poll", {});
      if (Array.isArray(res.adapters)) setAdapters(res.adapters.filter((a) => a.id !== "sai1"));
      if (Array.isArray(res.adapters)) {
        const connectedIds = res.adapters.filter((a) => a.id !== "sai1" && isConnected(a)).map((a) => a.id);
        const known = knownConnectedRef.current;
        if (!known) {
          knownConnectedRef.current = new Set(connectedIds);
        } else {
          const fresh = connectedIds.filter((id) => !known.has(id));
          for (const id of connectedIds) known.add(id);
          for (const id of [...known]) if (!connectedIds.includes(id)) known.delete(id);
          // 新打开/新连接的软件自动跟随当前调色面板颜色；首次挂载时先走下面的实时色对齐，不主动覆盖。
          if (fresh.length && !initialSyncPendingRef.current && liveSyncRef.current) {
            pushTargetsRef.current(hexRef.current, activeSlotRef.current, fresh);
          }
        }
      }
      // changes 已由后端同步广播为 link.color 事件统一处理，这里不再重复 applyExternalChange。
      // 首次挂载：在历史颜色初始化完成后，用前台绘画软件当前实时色对齐面板一次，
      // 避免“软件里已经是新颜色，但刚打开面板仍显示历史旧色”。
      if (initialSyncPendingRef.current) {
        initialSyncPendingRef.current = false;
        const cur = res.current;
        const snap = cur?.snapshot;
        const fg = snap?.fg;
        if (cur && fg && Number.isFinite(fg.r) && Number.isFinite(fg.g) && Number.isFinite(fg.b)) {
          const fgHex = (fg.hex || rgbToHex(fg.r, fg.g, fg.b)).toUpperCase();
          applyExternalChange({
            adapter: cur.adapter,
            hex: fgHex,
            color: {
              r: fg.r,
              g: fg.g,
              b: fg.b,
              hex: fgHex,
              bgHex: snap?.bg?.hex,
              active: snap?.active ?? 0,
            },
          }, false);
        }
      }
    } catch {
      // 旧版后端没有 software.poll 时回退到只刷新连接状态。
      try {
        const st = await cp<SoftwareStatuses>("software.status", {});
        setAdapters((st.adapters ?? []).filter((a) => a.id !== "sai1"));
      } catch {
        /* ignore */
      }
    } finally {
      softwarePollBusyRef.current = false;
    }
  }, [applyExternalChange]);

  useEffect(() => {
    void refreshState();
    let cancelled = false;
    void (async () => {
      try {
        const hist = await cp<HistoryListResult>("history.list", { limit: 1 });
        if (cancelled) return;
        const first = hist.entries?.[0];
        if (first) {
          const c = { r: first.r, g: first.g, b: first.b };
          setRgb(c);
          lastSyncedRef.current = rgbToHex(c.r, c.g, c.b);
        } else {
          lastSyncedRef.current = rgbToHex(rgbRef.current.r, rgbRef.current.g, rgbRef.current.b);
        }
      } catch {
        lastSyncedRef.current = hexRef.current;
      } finally {
        if (!cancelled) {
          initialRef.current = false;
          // 历史色就绪后再做首次软件轮询：先用软件实时色对齐，避免把软件当前色当外部变更写乱。
          initialSyncPendingRef.current = true;
          void pollSoftware();
        }
      }
    })();
    // 合并后端已有的取色历史到「历史颜色」模块。
    void cp<HistoryListResult>("history.list", { limit: HISTORY_MAX })
      .then((res) => {
        if (!res || !Array.isArray(res.entries)) return;
        const hexes = res.entries
          .map((e) => (typeof e.hex === "string" ? e.hex : rgbToHex(e.r, e.g, e.b)).toUpperCase())
          .filter((h) => /^#[0-9A-F]{6}$/.test(h));
        if (!hexes.length) return;
        setHistory((prev) => {
          const next = [...prev, ...hexes].filter((v, i, arr) => arr.indexOf(v) === i).slice(0, HISTORY_MAX);
          saveHistory(next);
          return next;
        });
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [refreshState, pollSoftware]);

  // 当前颜色稳定 700ms 后记入历史颜色（去重、最多 30 条，本地持久化并同步后端记录）。
  useEffect(() => {
    const t = window.setTimeout(() => {
      setHistory((prev) => {
        const next = [hex, ...prev.filter((c) => c !== hex)].slice(0, HISTORY_MAX);
        if (prev.length === next.length && prev.every((v, i) => v === next[i])) return prev;
        saveHistory(next);
        return next;
      });
      void cp("history.add", { color: hex, source: "palette" }).catch(() => undefined);
    }, 700);
    return () => window.clearTimeout(t);
  }, [hex]);

  // 外部事件：调色面板状态 / 屏幕取色结果 / 素材库等发来的颜色
  useEffect(() => {
    let disposed = false;
    const offs: Array<() => void> = [];
    void listen<PaletteState>(EV_PALETTE_STATE, (e) => {
      if (!e.payload) return;
      applyPaletteState(e.payload);
    }).then((f) => (disposed ? f() : offs.push(f)));

    void listen<{ color?: { r: number; g: number; b: number }; hex?: string }>(EV_COLOR_PICKED, (e) => {
      const c = e.payload?.color;
      if (!c) return;
      const next = { r: c.r, g: c.g, b: c.b };
      setRgb(next);
      const h = rgbToHex(next.r, next.g, next.b);
      lastPickedRef.current = h;
      setStatus(`已接收屏幕取色 ${h}`);
    }).then((f) => (disposed ? f() : offs.push(f)));

    void listen<{ targetPluginId?: string; action?: string; payload?: { color?: { r: number; g: number; b: number } } }>(EV_COMM_MESSAGE, (e) => {
      const p = e.payload;
      if (!p || p.targetPluginId !== "com.artkit.color-picker") return;
      if (p.action === "COLOR_PICKED" || p.action === "COLOR_UPDATED") {
        const c = p.payload?.color;
        if (!c) return;
        const next = { r: c.r, g: c.g, b: c.b };
        setRgb(next);
        setStatus(`已接收 ${rgbToHex(next.r, next.g, next.b)}`);
      }
    }).then((f) => (disposed ? f() : offs.push(f)));

    // 后端 software.poll 检测到外部绘画软件改色时广播 link.color：两个窗口都会收到，实时回传颜色。
    void listen<{ pluginId?: string; event?: string; data?: LinkColorChange }>(EV_PLUGIN_EVENT, (e) => {
      const p = e.payload;
      if (!p || p.pluginId !== PICKER_ID || p.event !== "link.color") return;
      applyExternalChange(p.data);
    }).then((f) => (disposed ? f() : offs.push(f)));

    // 长按呼出 / 松开收起的快速渐变（WAAPI 动画不受 React 批量渲染影响，连续重按也不会闪跳）。
    void listen<{ visible?: boolean; instant?: boolean }>(EV_PALETTE_FADE, (e) => {
      paletteVisibleRef.current = !!e.payload?.visible;
      const el = rootRef.current;
      if (!el) return;
      for (const a of el.getAnimations()) a.cancel();
      // 性能模式下完全跳过透明度动画，直接显示/隐藏，减少 GPU 合成开销。
      const perfMode = document.documentElement.dataset.perf === "on";
      if (!e.payload?.visible) {
        if (e.payload?.instant || perfMode) {
          el.style.opacity = "0";
        } else {
          el.style.opacity = "1";
          el.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 70, easing: "ease-in", fill: "forwards" });
        }
        return;
      }
      if (e.payload?.instant || perfMode) {
        el.style.opacity = "1";
        return;
      }
      el.style.opacity = "1";
      // 只做纯透明度快速渐变（90ms），不做缩放/位移，避免弹窗“动一下”。
      el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 90, easing: "ease-out" });
    }).then((f) => (disposed ? f() : offs.push(f)));

    const win = getCurrentWindow();
    let saveTimer: number | null = null;
    const scheduleSave = () => {
      if (saveTimer) window.clearTimeout(saveTimer);
      saveTimer = window.setTimeout(() => {
        setPanelW(Math.round(window.innerWidth));
        setPanelH(Math.round(window.innerHeight));
        void api.paletteSaveBounds().catch(() => undefined);
      }, 420);
    };
    let offMoved: (() => void) | undefined;
    let offResized: (() => void) | undefined;
    void win.onMoved(scheduleSave).then((f) => (disposed ? f() : (offMoved = f))).catch(() => undefined);
    void win.onResized(scheduleSave).then((f) => (disposed ? f() : (offResized = f))).catch(() => undefined);

    const onFocus = () => void pollSoftware();
    window.addEventListener("focus", onFocus);
    // 颜色反向同步现在由后端每款软件独立的快速监听线程通过 link.color 实时推送；
    // 这里只低频刷新连接状态与兜底，避免轮询与实时同步争抢适配器锁。
    const poll = window.setInterval(() => {
      if (paletteVisibleRef.current && document.visibilityState === "visible") void pollSoftware();
    }, 1500);
    return () => {
      disposed = true;
      window.clearInterval(poll);
      window.removeEventListener("focus", onFocus);
      offs.forEach((f) => f());
      offMoved?.();
      offResized?.();
      if (saveTimer) window.clearTimeout(saveTimer);
    };
  }, [loadSoftware, pollSoftware, applyExternalChange, applyPaletteState]);

  /* ------------------------------ 写入绘画软件 ----------------------------- */

  /* ------------------------------ 写入绘画软件 ----------------------------- */

  const { writeToSoftware } = usePaletteWriteSync({
    adaptersRef,
    lastSyncedRef,
    hexRef,
    activeSlotRef,
    liveSyncRef,
    confirmRetryRef,
    pendingBroadcastRef,
    broadcastExternalRef,
    pushTargetsRef,
    initialRef,
    setAdapters,
    setWriting,
    setStatus,
    hex,
    activeSlot,
    liveSync,
    connectedLength: connected.length,
  });

  /* --------------------------------- 操作 --------------------------------- */

  const addSwatch = () => {
    if (swatches.includes(hex)) {
      setStatus(`${hex} 已在色板中`);
      return;
    }
    const next = [hex, ...swatches].slice(0, 32);
    setSwatches(next);
    try {
      localStorage.setItem(STORAGE_SWATCHES, JSON.stringify(next));
    } catch {
      /* ignore */
    }
    setStatus(`已收藏 ${hex} 到色板（${next.length}/32）`);
  };

  const removeSwatch = (value: string) => {
    const next = swatches.filter((s) => s !== value);
    setSwatches(next);
    try {
      localStorage.setItem(STORAGE_SWATCHES, JSON.stringify(next));
    } catch {
      /* ignore */
    }
    setStatus(`已从色板移除 ${value}`);
  };

  const setChannelFor = (targetModel: ColorModel, index: number, value: number) => {
    const hueModel = targetModel === "hsl" || targetModel === "hsv" || targetModel === "vhsv";
    const vals = rgbToModel(rgb, targetModel).slice();
    if (hueModel) {
      // 从 RGB 反推灰阶颜色会得到 H=0；所有色调色都先补回面板记住的色相，
      // 否则在灰色上拖 S / V 会突然变成红色。
      vals[0] = preservedHue;
      if (index === 0) rememberHue(value);
    }
    vals[index] = value;
    setRgb(roundRgb(modelToRgb(vals, targetModel)));
  };

  const toggleWheelShape = () => {
    setWheelShape((cur) => {
      const next: WheelShape = cur === "triangle" ? "square" : "triangle";
      try {
        localStorage.setItem(STORAGE_WHEEL_SHAPE, next);
      } catch {
        /* ignore */
      }
      return next;
    });
  };

  
  /* ------------------------------ 模块布局管理 ----------------------------- */

  const updateLayout = (next: PanelLayout) => {
    const clean = normalizeLayout(next);
    layoutRef.current = clean;
    setLayout(clean);
    cacheLayout(clean);
    void api
      .paletteSetLayout(clean.left, clean.right)
      .then((st) => {
        setPaletteState((prev) => (prev ? { ...prev, layout: st.layout ?? prev.layout } : st));
      })
      .catch((e) => setStatus(`保存面板布局失败：${errText(e)}`));
  };

  const addModuleTo = (id: ModuleId, col: PanelColumn) => {
    if (layoutRef.current.left.includes(id) || layoutRef.current.right.includes(id)) return;
    const cur = layoutRef.current;
    const next: PanelLayout = { ...cur, [col]: [...cur[col], id] };
    updateLayout(next);
    setStatus(`已添加「${MODULE_MAP.get(id)?.title ?? id}」到${col === "left" ? "左" : "右"}面板`);
  };

  const removeModule = (id: ModuleId) => {
    const cur = layoutRef.current;
    updateLayout({ left: cur.left.filter((m) => m !== id), right: cur.right.filter((m) => m !== id) });
  };

  /** 把模块移动到目标栏：targetId 为空时追加到末尾，否则插到 targetId 前面。 */
  const moveModule = (source: ModuleId, sourceCol: PanelColumn, targetCol: PanelColumn, targetId: ModuleId | null) => {
    setDropTarget(null);
    setDragModule(null);
    const cur = layoutRef.current;
    const next: PanelLayout = {
      left: cur.left.filter((m) => m !== source),
      right: cur.right.filter((m) => m !== source),
    };
    const list = next[targetCol].slice();
    const at = targetId ? list.indexOf(targetId) : -1;
    if (at >= 0) list.splice(at, 0, source);
    else list.push(source);
    next[targetCol] = list;
    if (sourceCol === targetCol && cur[targetCol].join("|") === list.join("|")) return;
    updateLayout(next);
  };

  // 编辑模式下用指针拖动整张卡片（比 HTML5 拖小把手在 WebView2 中可靠得多），支持左右栏互移。
  const startCardPointerDrag = (e: ReactPointerEvent<HTMLDivElement>, id: ModuleId, sourceCol: PanelColumn) => {
    if (!editMode || e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button, input")) return;
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const startY = e.clientY;
    let moved = false;
    let lastDrop: { col: PanelColumn; id: ModuleId | null } | null = null;
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.userSelect = "none";

    const computeDrop = (clientX: number, clientY: number): { col: PanelColumn; id: ModuleId | null } | null => {
      const panelEls = Array.from(document.querySelectorAll<HTMLElement>("[data-panel]"));
      const dropBars = Array.from(document.querySelectorAll<HTMLElement>("[data-drop-col]"));
      for (const bar of dropBars) {
        const r = bar.getBoundingClientRect();
        if (clientX >= r.left - 6 && clientX <= r.right + 6 && clientY >= r.top - 8 && clientY <= r.bottom + 8) {
          return { col: bar.getAttribute("data-drop-col") as PanelColumn, id: null };
        }
      }
      let targetEl: HTMLElement | null = null;
      for (const el of panelEls) {
        const r = el.getBoundingClientRect();
        if (clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom) {
          targetEl = el;
          break;
        }
      }
      if (!targetEl) {
        // 靠近某栏附近时也算作指向该栏，避免落在缝隙里丢目标。
        let bestDist = Infinity;
        for (const el of panelEls) {
          const r = el.getBoundingClientRect();
          const dx = Math.max(r.left - clientX, 0, clientX - r.right);
          const dy = Math.max(r.top - clientY, 0, clientY - r.bottom);
          const d = Math.hypot(dx, dy);
          if (d < bestDist) {
            bestDist = d;
            if (d < 48) targetEl = el;
          }
        }
      }
      if (!targetEl) return lastDrop;
      const col = targetEl.getAttribute("data-panel") as PanelColumn;
      const cards = Array.from(targetEl.querySelectorAll<HTMLElement>("[data-module]")).filter(
        (el) => el.getAttribute("data-module") !== id,
      );
      for (const card of cards) {
        const r = card.getBoundingClientRect();
        if (clientY < r.top + r.height / 2) return { col, id: card.getAttribute("data-module") as ModuleId };
      }
      return { col, id: null };
    };

    const onMove = (ev: PointerEvent) => {
      if (!moved && Math.hypot(ev.clientX - startX, ev.clientY - startY) < 5) return;
      moved = true;
      setDragModule((prev) => (prev === id ? prev : id));
      const t = computeDrop(ev.clientX, ev.clientY);
      if (
        (t === null) !== (lastDrop === null) ||
        (t && lastDrop && (t.col !== lastDrop.col || t.id !== lastDrop.id))
      ) {
        lastDrop = t;
        setDropTarget(t);
      }
    };
    const cleanup = () => {
      document.body.style.userSelect = prevUserSelect;
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      setDragModule(null);
      setDropTarget(null);
    };
    const onUp = () => {
      const target = lastDrop;
      const wasMoved = moved;
      cleanup();
      if (wasMoved && target) moveModule(id, sourceCol, target.col, target.id);
    };
    const onCancel = () => cleanup();
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
  };

  /** 自定义窗口模式下拖动文字模块到画布：按落点左右位置归入左/右栏并在落点处摆放。 */
  const addModuleAtPoint = (id: ModuleId, col: PanelColumn, x: number, y: number) => {
    if (layoutRef.current.left.includes(id) || layoutRef.current.right.includes(id)) return;
    const cur = layoutRef.current;
    updateLayout({ ...cur, [col]: [...cur[col], id] });
    const w = Math.max(170, Math.round(panelW) - 22);
    const nextFree = { ...freeLayoutRef.current, [id]: { x: Math.round(Math.max(0, x)), y: Math.round(Math.max(0, y)), w } };
    freeLayoutRef.current = nextFree;
    setFreeLayout(nextFree);
    try {
      localStorage.setItem(STORAGE_FREE_LAYOUT, JSON.stringify(nextFree));
    } catch {
      /* ignore */
    }
    setStatus(`已添加「${MODULE_MAP.get(id)?.title ?? id}」模块`);
  };

  const handleDrop = (raw: string, targetCol: PanelColumn, targetId: ModuleId | null) => {
    const [kind, a, b] = raw.split(":");
    if (kind === "lib" && a) {
      const id = a as ModuleId;
      if (!MODULE_MAP.has(id)) return;
      setDropTarget(null);
      addModuleTo(id, targetCol);
      return;
    }
    if (kind === "mod" && (a === "left" || a === "right") && b) {
      const id = b as ModuleId;
      if (!MODULE_MAP.has(id)) return;
      moveModule(id, a, targetCol, targetId);
    }
  };
  const handleDropRef = useRef(handleDrop);
  handleDropRef.current = handleDrop;

  // 跨窗口拖拽（「添加模块」独立窗口 → 调色面板）：WebView2 的 HTML5 DnD 不能可靠跨窗口，
  // 改由模块窗口在指针捕获期间广播屏幕坐标，面板负责高亮「可添加」并在松开时添加。
  useEffect(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    const colForScreenPoint = (screenX: number, screenY: number): PanelColumn => {
      const rect = rootRef.current?.getBoundingClientRect();
      if (!rect) return "left";
      const localX = screenX - window.screenX;
      const localY = screenY - window.screenY;
      for (const bar of Array.from(document.querySelectorAll<HTMLElement>("[data-drop-col]"))) {
        const r = bar.getBoundingClientRect();
        if (localX >= r.left && localX <= r.right && localY >= r.top - 4 && localY <= r.bottom + 4) {
          return bar.getAttribute("data-drop-col") as PanelColumn;
        }
      }
      const cur = layoutRef.current;
      if (cur.left.length > 0 && cur.right.length > 0) return localX - rect.left < rect.width / 2 ? "left" : "right";
      if (cur.left.length > 0) return "left";
      if (cur.right.length > 0) return "right";
      return localX - rect.left < rect.width / 2 ? "left" : "right";
    };
    void listen<{ phase?: string; id?: string; screenX?: number; screenY?: number }>(EV_PALETTE_LIBRARY_DRAG, (e) => {
      const p = e.payload;
      if (!p || !p.id || !MODULE_MAP.has(p.id as ModuleId)) return;
      const sx = Number(p.screenX ?? 0);
      const sy = Number(p.screenY ?? 0);
      const localX = sx - window.screenX;
      const localY = sy - window.screenY;
      const inside = localX >= 0 && localX <= window.innerWidth && localY >= 0 && localY <= window.innerHeight;
      if (p.phase === "move" || p.phase === "start") {
        setLibDragCol(inside ? colForScreenPoint(sx, sy) : null);
        return;
      }
      setLibDragCol(null);
      if (p.phase === "drop" && inside) {
        handleDropRef.current(`lib:${p.id}`, colForScreenPoint(sx, sy), null);
      }
    }).then((f) => {
      if (disposed) f();
      else off = f;
    });
    return () => {
      disposed = true;
      off?.();
    };
  }, []);

  /* ------------------------------ 设置项操作 ------------------------------ */

  const saveShortcut = async (value: string) => {
    if (shortcutSaving) return;
    setShortcutSaving(true);
    setShortcutMsg(null);
    try {
      if (value.trim() !== "") {
        const v = await api.validateShortcut(value.trim());
        if (!v.ok) {
          setShortcutMsg({ tone: "err", text: v.message || "快捷键无效" });
          return;
        }
        await api.setPluginShortcut(PICKER_ID, PALETTE_ACTION, v.normalized);
        setShortcutDraft(v.normalized);
      } else {
        await api.setPluginShortcut(PICKER_ID, PALETTE_ACTION, "");
        setShortcutDraft("");
      }
      await loadShortcut();
      await refreshState();
      setShortcutMsg({ tone: "ok", text: "快捷键已保存" });
      setStatus("调色面板快捷键已更新");
    } catch (e) {
      setShortcutMsg({ tone: "err", text: errText(e) });
    } finally {
      setShortcutSaving(false);
    }
  };

  const toggleDrawingOnly = async (enabled: boolean) => {
    try {
      const st = await api.paletteSetDrawingOnly(enabled);
      setPaletteState(st);
      setStatus(enabled ? "已开启：仅绘画软件运行时快捷键可用" : "已关闭：快捷键始终可用");
    } catch (e) {
      setStatus(`设置失败：${errText(e)}`);
    }
  };

  const toggleAutoShowOnDrawing = async (enabled: boolean) => {
    try {
      const st = await api.paletteSetAutoShowOnDrawing(enabled);
      setPaletteState(st);
      setStatus(enabled ? "已开启：打开绘画软件时自动弹出调色面板" : "已关闭：调色面板不再随绘画软件自动弹出");
    } catch (e) {
      setStatus(`设置失败：${errText(e)}`);
    }
  };

  const updateAppearance = async (opts: { theme?: "system" | "dark" | "light"; customLayout?: boolean; background?: "solid" | "blur" | "glass" | "transparent" }) => {
    try {
      const st = await api.paletteSetAppearance(opts);
      setPaletteState(st);
      if (opts.theme) setStatus(`已切换主题：${opts.theme === "system" ? "跟随系统" : opts.theme === "dark" ? "深色" : "浅色"}`);
      if (opts.customLayout !== undefined) {
        setStatus(opts.customLayout ? "已开启自定义窗口：可拖动卡片自由摆放" : "已关闭自定义窗口：模块按左右两栏排列");
      }
      if (opts.background) {
        setStatus(`已切换背景效果：${opts.background === "solid" ? "纯色" : opts.background === "blur" ? "高斯模糊" : opts.background === "transparent" ? "纯透明" : "玻璃质感"}`);
      }
    } catch (e) {
      setStatus(`设置失败：${errText(e)}`);
    }
  };

  const setPin = async (target: "long" | "hold") => {
    try {
      const st = await api.paletteSetPin(target);
      setPaletteState(st);
    } catch (e) {
      setStatus(`切换固定模式失败：${errText(e)}`);
    }
  };

  const applyScale = useCallback((nextScale: number) => {
    const s = Math.round(clamp(nextScale, PANEL_SCALE_MIN, PANEL_SCALE_MAX) * 100) / 100;
    panelScaleRef.current = s;
    setPanelScale(s);
    try {
      localStorage.setItem(STORAGE_PANEL_SCALE, String(s));
    } catch {
      /* ignore */
    }
    if (sizeTimerRef.current) {
      window.clearTimeout(sizeTimerRef.current);
      sizeTimerRef.current = null;
    }
    // 拖动期间只做 GPU transform，不调整窗口尺寸；窗口已预先放大到可容纳最大比例，避免内容被裁切造成抽搐。
    if (scaleDragRef.current) return;
    sizeTimerRef.current = window.setTimeout(() => {
      sizeTimerRef.current = null;
      fitHeightToContent(s);
    }, 140);
  }, [fitHeightToContent]);

  const beginScaleDrag = useCallback(() => {
    const box = scaleWrapRef.current;
    if (!box) return;
    scaleDragRef.current = true;
    if (sizeTimerRef.current) {
      window.clearTimeout(sizeTimerRef.current);
      sizeTimerRef.current = null;
    }
    const minH = paletteState?.minHeight ?? 200;
    const maxH = paletteState?.maxHeight ?? 4000;
    const reserveW = Math.round(clamp(baseW * PANEL_SCALE_MAX, 240, 560));
    const reserveH = Math.round(clamp(Math.ceil(box.offsetHeight) * PANEL_SCALE_MAX, minH, maxH));
    // 预留完整拖拽空间：放大/缩小过程中不会裁切，也不会反复触发原生窗口 resize。
    if (window.innerWidth < reserveW || window.innerHeight < reserveH) {
      void api.paletteSetSize(reserveW, reserveH).catch(() => undefined);
    }
  }, [baseW, paletteState?.minHeight, paletteState?.maxHeight]);

  const endScaleDrag = useCallback(() => {
    if (!scaleDragRef.current) return;
    scaleDragRef.current = false;
    fitHeightToContent(panelScaleRef.current);
  }, [fitHeightToContent]);

  const openModuleLibrary = async (dockLeftFirst = false) => {
    try {
      const win = getCurrentWindow();
      const [pos, size, scale] = await Promise.all([
        win.outerPosition().catch(() => null),
        win.innerSize().catch(() => null),
        win.scaleFactor().catch(() => window.devicePixelRatio || 1),
      ]);
      const dpr = window.devicePixelRatio || scale || 1;
      const layoutW = 250;
      const layoutH = 560;
      const libW = Math.round(layoutW * scale);
      const libH = Math.round(layoutH * scale);
      const scr = window.screen as Screen & { availLeft?: number; availTop?: number };
      const areaLeft = Math.round((scr.availLeft ?? 0) * dpr);
      const areaTop = Math.round((scr.availTop ?? 0) * dpr);
      const areaW = Math.round((scr.availWidth || 1920) * dpr);
      const areaH = Math.round((scr.availHeight || 1080) * dpr);
      let px = areaLeft + 12;
      let py = areaTop + 12;
      if (pos && size) {
        const gap = Math.round(10 * dpr);
        let x = pos.x + size.width + gap;
        if (dockLeftFirst) {
          // 进入编辑模式：优先放在调色面板左边；左边会被屏幕边缘挡住时改放右边。
          const leftX = pos.x - libW - gap;
          if (leftX >= areaLeft + 4) {
            x = leftX;
          } else {
            const rightX = pos.x + size.width + gap;
            x = rightX + libW <= areaLeft + areaW - 4
              ? rightX
              : Math.max(areaLeft + 4, Math.min(leftX, areaLeft + areaW - libW - 4));
          }
        } else {
          // 手动打开：优先放在调色面板右侧，放不下就放到左侧；使用物理像素定位。
          if (x + libW > areaLeft + areaW - 8) x = pos.x - libW - gap;
          if (x < areaLeft + 8) x = Math.max(areaLeft + 8, areaLeft + areaW - libW - 8);
        }
        const y = Math.max(areaTop + 8, Math.min(pos.y, areaTop + areaH - libH - 8));
        px = Math.round(x);
        py = Math.round(y);
      }
      const res = await api.pluginWindowOpen(PICKER_ID, "module-library", {}, {
        key: "main",
        width: layoutW,
        height: layoutH,
        minWidth: 230,
        minHeight: 360,
        x: Math.round(px / scale),
        y: Math.round(py / scale),
        transparent: true,
        decorations: false,
        alwaysOnTop: true,
        skipTaskbar: false,
        resizable: true,
        focused: !dockLeftFirst,
      });
      if (res.label) {
        const bounds = { x: px, y: py, width: libW, height: libH };
        await api
          .pluginWindowCmd(res.label, "setPhysicalBounds", bounds)
          .catch(() => undefined);
        // 新窗口在 on_page_load Started/Finished 时会再执行一次 show，可能覆盖首次定位；
        // 补两次延时定位确保窗口最终精确停在调色面板左侧（或右侧兜底）。
        for (const delay of [180, 700]) {
          window.setTimeout(() => {
            void api.pluginWindowCmd(res.label, "setPhysicalBounds", bounds).catch(() => undefined);
          }, delay);
        }
      }
      setStatus(res.reused ? "已切换到添加模块窗口" : "已打开添加模块窗口");
    } catch (e) {
      setStatus(`打开添加模块窗口失败：${errText(e)}`);
    }
  };

  const hidePalette = async () => {
    try {
      // 后端统一走 85ms 快速淡出后再隐藏 Win32 窗口。
      await api.paletteHide();
      return;
    } catch {
      /* 后端调用失败时直接用窗口 API 兜底 */
    }
    try {
      await getCurrentWindow().hide();
    } catch {
      /* ignore */
    }
  };

  const copyHex = useCallback(async () => {
    const value = hexRef.current.toUpperCase();
    try {
      await api.copyText(value);
      setStatus(`已复制 ${value}`);
      setCopiedHex(true);
      if (copiedTimerRef.current) window.clearTimeout(copiedTimerRef.current);
      copiedTimerRef.current = window.setTimeout(() => setCopiedHex(false), 1200);
    } catch (e) {
      setStatus(`复制失败：${errText(e)}`);
    }
  }, []);

  const startDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("button, input, [data-no-drag]")) return;
    e.preventDefault();
    const win = getCurrentWindow();
    let pointerDown = true;
    let lastScreen = { x: e.screenX, y: e.screenY };
    let fallback = false;
    let originPos: { x: number; y: number } | null = null;
    let anchor = lastScreen;
    let scale = window.devicePixelRatio || 1;
    let raf = 0;
    let timer = 0;
    let pending: { x: number; y: number } | null = null;
    const startPosPromise = win.outerPosition().catch(() => null);

    const stop = () => {
      pointerDown = false;
      window.clearTimeout(timer);
      window.cancelAnimationFrame(raf);
      raf = 0;
      window.removeEventListener("pointermove", track);
      window.removeEventListener("pointerup", release);
      window.removeEventListener("pointercancel", release);
      window.removeEventListener("pointermove", onMove);
    };
    const track = (ev: PointerEvent) => {
      lastScreen = { x: ev.screenX, y: ev.screenY };
      if (ev.buttons === 0) stop();
    };
    const release = () => stop();
    const onMove = (ev: PointerEvent) => {
      if (ev.buttons === 0) {
        stop();
        return;
      }
      if (!originPos) return;
      pending = {
        x: originPos.x + Math.round((ev.screenX - anchor.x) * scale),
        y: originPos.y + Math.round((ev.screenY - anchor.y) * scale),
      };
      if (!raf) {
        raf = window.requestAnimationFrame(() => {
          raf = 0;
          if (pending) {
            const next = pending;
            pending = null;
            void win.setPosition(new PhysicalPosition(next.x, next.y)).catch(() => undefined);
          }
        });
      }
    };
    const beginFallback = async () => {
      if (fallback || !pointerDown) return;
      fallback = true;
      window.removeEventListener("pointermove", track);
      window.removeEventListener("pointerup", release);
      window.removeEventListener("pointercancel", release);
      const p = await win.outerPosition().catch(() => null);
      const s = await win.scaleFactor().catch(() => scale);
      if (!p || !pointerDown) {
        stop();
        return;
      }
      originPos = { x: p.x, y: p.y };
      anchor = lastScreen;
      scale = s || scale;
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", release);
      window.addEventListener("pointercancel", release);
    };
    window.addEventListener("pointermove", track, { passive: true });
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", release);
    // 原生 startDragging 成功时由系统接管鼠标（拖完窗口位置会变）；
    // 若 90ms 后窗口还停在原地（WebView2 指针时序竞争导致静默无效）或调用失败，
    // 立即切换为指针手动移动窗口兜底，避免出现「有概率拖动不了」。
    timer = window.setTimeout(async () => {
      if (!pointerDown || fallback) return;
      const start = await startPosPromise;
      const cur = await win.outerPosition().catch(() => null);
      if (pointerDown && !fallback && start && cur && start.x === cur.x && start.y === cur.y) {
        void beginFallback();
      }
    }, 90);
    void win.startDragging().catch(() => {
      void beginFallback();
    });
  };

  // 点击设置 / 尺寸弹窗以外的区域或按 Esc 关闭弹窗。
  useEffect(() => {
    if (!showSettings && !showSize) return;
    const onDown = (e: PointerEvent) => {
      const t = e.target as HTMLElement | null;
      if (t?.closest("[data-popover], [data-popover-trigger]")) return;
      setShowSettings(false);
      setShowSize(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setShowSettings(false);
        setShowSize(false);
      }
    };
    window.addEventListener("pointerdown", onDown, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("keydown", onKey);
    };
  }, [showSettings, showSize]);

  const libDragColumnAt = (clientX: number): PanelColumn => {
    const rect = rootRef.current?.getBoundingClientRect();
    if (!rect) return "left";
    const x = clientX - rect.left;
    const cur = layoutRef.current;
    if (cur.left.length > 0 && cur.right.length > 0) return x < rect.width / 2 ? "left" : "right";
    return x > rect.width * 0.62 ? "right" : "left";
  };

  const onRootDragEnter = (e: ReactDragEvent<HTMLDivElement>) => {
    if (dragModule || !e.dataTransfer.types.includes("text/plain")) return;
    e.preventDefault();
    libDragDepthRef.current += 1;
    setLibDragCol(libDragColumnAt(e.clientX));
  };

  const onRootDragOver = (e: ReactDragEvent<HTMLDivElement>) => {
    if (dragModule || !e.dataTransfer.types.includes("text/plain")) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    const col = libDragColumnAt(e.clientX);
    setLibDragCol((prev) => (prev === col ? prev : col));
  };

  const onRootDragLeave = (e: ReactDragEvent<HTMLDivElement>) => {
    if (dragModule || !e.dataTransfer.types.includes("text/plain")) return;
    libDragDepthRef.current = Math.max(0, libDragDepthRef.current - 1);
    if (libDragDepthRef.current === 0) setLibDragCol(null);
  };

  const onRootDrop = (e: ReactDragEvent<HTMLDivElement>) => {
    if (dragModule) return;
    const raw = e.dataTransfer.getData("text/plain");
    if (!raw) return;
    e.preventDefault();
    libDragDepthRef.current = 0;
    const col = libDragColumnAt(e.clientX);
    setLibDragCol(null);
    handleDrop(raw, col, null);
  };

const mode = paletteState?.mode ?? "hold";
  const shortcut = paletteState?.shortcut || "";
  const drawingOnly = paletteState?.drawingOnly ?? false;
  const autoShowOnDrawing = paletteState?.autoShowOnDrawing ?? true;
  const drawingRunning = paletteState?.drawingRunning ?? false;
  const renderModuleBody = (def: ModuleDef) => (
    <PaletteModuleBody
      def={def}
      wheelShape={wheelShape}
      rgb={rgb}
      fgRgb={fgRgb}
      bgRgb={bgRgb}
      activeSlot={activeSlot}
      history={history}
      swatches={swatches}
      hex={hex}
      onSelectSlot={selectSlot}
      onRgbChange={setRgb}
      onToggleWheelShape={toggleWheelShape}
      onRemoveSwatch={removeSwatch}
      onSetChannel={setChannelFor}
      preservedHue={preservedHue}
      onPreservedHueChange={rememberHue}
    />
  );

  const renderModuleCard = (id: ModuleId, col: PanelColumn, pos: FreeCardPos | null, index: number) => {
    const def = MODULE_MAP.get(id);
    if (!def) return null;
    const title = def.kind === "wheel" ? (wheelShape === "triangle" ? "HSL" : "HSV") : def.kind === "cangse" ? uiT("palette.cangse") : def.kind === "swatches" ? uiT("palette.swatches") : def.kind === "history" ? uiT("palette.history") : def.kind === "tones" ? uiT("palette.tones") : def.kind === "gradient" ? uiT("palette.gradient") : def.title;
    const dragging = dragModule === id;
    const over = dropTarget?.col === col && dropTarget.id === id && dragModule !== id;
    return (
      <PaletteModuleCard
        key={id}
        id={id}
        col={col}
        pos={pos}
        title={title}
        dragging={dragging}
        over={over}
        moving={movingCard === id}
        editMode={editMode}
        frosted={frosted}
        hex={hex}
        onCardRef={(mid, el) => { cardRefs.current[mid] = el; }}
        onDragOver={(e, mid, c) => {
          if (!editMode || !dragModule) return;
          if (!e.dataTransfer.types.includes("text/plain")) return;
          e.preventDefault();
          e.stopPropagation();
          e.dataTransfer.dropEffect = "move";
          if (dropTarget?.col !== c || dropTarget.id !== mid) setDropTarget({ col: c, id: mid });
        }}
        onDragLeave={(e, mid, c) => {
          if (!editMode || !dragModule) return;
          if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
          setDropTarget((t) => (t && t.col === c && t.id === mid ? null : t));
        }}
        onDrop={(e, mid, c) => {
          if (!editMode || !dragModule) return;
          e.preventDefault();
          e.stopPropagation();
          handleDrop(e.dataTransfer.getData("text/plain"), c, mid);
        }}
        onStartPointerDrag={(e, mid, c) => startCardPointerDrag(e, mid, c)}
        onStartResize={(e, mid) => startCardResize(e, mid)}
        onAddSwatch={addSwatch}
        onRemoveModule={removeModule}
      >
        {renderModuleBody(def)}
      </PaletteModuleCard>
    );
  };

  return (
    <div className="relative h-screen w-screen overflow-hidden" style={{ background: "transparent" }}>
    <div
      ref={scaleWrapRef}
      className="absolute left-0 top-0"
      style={{ width: baseW, transform: `scale(${panelScale})`, transformOrigin: "0 0", willChange: "transform" }}
    >
    <div
      ref={rootRef}
      data-theme={effectiveTheme}
      data-bg={bgMode}
      className={
        "relative flex w-full flex-col overflow-hidden rounded-[14px] text-foreground " +
        (solidBg || frosted ? "border shadow-[0_1px_3px_rgba(0,0,0,0.10)]" : "")
      }
      onDragEnter={onRootDragEnter}
      onDragOver={onRootDragOver}
      onDragLeave={onRootDragLeave}
      onDrop={onRootDrop}
      style={{
        width: baseW,
        // 默认即可见：窗口本身以隐藏状态创建；即使首次「淡入」事件早于前端监听注册，
        // 面板也不会因为一直停在 opacity:0 而整窗透明看不见。
        opacity: 1,
        background: "var(--pal-panel-bg)",
        borderColor: frosted ? "var(--pal-panel-border)" : solidBg ? "var(--pal-panel-border)" : undefined,
        backdropFilter: frosted ? "var(--pal-panel-blur)" : undefined,
        WebkitBackdropFilter: frosted ? "var(--pal-panel-blur)" : undefined,
      }}
    >
      <div ref={contentRef} className="relative z-10 flex w-full flex-col">
      {/* 标题栏（可拖动窗口）：左上角显示当前颜色编号，点击可复制 */}
      <PaletteTitleBar
        solidBg={solidBg}
        shortcut={shortcut}
        onStartDrag={startDrag}
        hex={hex}
        status={status}
        copiedHex={copiedHex}
        onCopyHex={copyHex}
        editMode={editMode}
        onToggleEdit={() => {
          const next = !editMode;
          setEditMode(next);
          if (next) {
            setShowSettings(false);
            setShowSize(false);
            void openModuleLibrary(true);
          } else {
            void emit(EV_PALETTE_LIBRARY_CLOSE, {});
          }
        }}
        showSettings={showSettings}
        onToggleSettings={() => {
          setShowSize(false);
          setShowSettings((v) => !v);
        }}
        mode={mode}
        onTogglePin={() => void setPin(mode === "long" ? "hold" : "long")}
        showSize={showSize}
        onToggleSize={() => {
          setShowSettings(false);
          setShowSize((v) => !v);
        }}
        onHide={hidePalette}
      />

      {libDragCol && !dragModule && (
        <div className="pointer-events-none absolute left-1/2 top-[45px] z-40 flex -translate-x-1/2 items-center gap-1 whitespace-nowrap rounded-full border border-accent/60 bg-[var(--pal-pop-bg)] px-2.5 py-1 text-[11px] font-semibold text-accent shadow-lg">
          <Plus className="h-3 w-3" /> 松开添加到{libDragCol === "left" ? "左" : "右"}面板
        </div>
      )}

      {/* 设置悬浮窗：快捷键 + 仅绘画软件运行时呼出 */}
      {showSettings && (
        <PaletteSettingsPopover
          shortcut={shortcut}
          shortcutDraft={shortcutDraft}
          onShortcutDraftChange={setShortcutDraft}
          shortcutBinding={shortcutBinding}
          shortcutSaving={shortcutSaving}
          shortcutMsg={shortcutMsg}
          onSaveShortcut={saveShortcut}
          drawingOnly={drawingOnly}
          onToggleDrawingOnly={toggleDrawingOnly}
          autoShowOnDrawing={autoShowOnDrawing}
          onToggleAutoShowOnDrawing={toggleAutoShowOnDrawing}
          paletteThemePref={paletteThemePref}
          bgMode={bgMode}
          onUpdateAppearance={updateAppearance}
        />
      )}

{/* 主体：只显示模块；颜色信息、预设和底部操作已移到宿主「设置 → 取色器」 */}
      <div className="px-3 py-2.5">
        {customLayout ? (
          <div
            ref={canvasRef}
            className="relative"
            style={{ height: canvasHeight }}
            data-layout-mode="free"
            onDragOver={(e) => {
              if (!editMode) return;
              if (!e.dataTransfer.types.includes("text/plain")) return;
              e.preventDefault();
              e.dataTransfer.dropEffect = "move";
            }}
            onDrop={(e) => {
              if (!editMode) return;
              e.preventDefault();
              const raw = e.dataTransfer.getData("text/plain");
              const rect = e.currentTarget.getBoundingClientRect();
              const x = e.clientX - rect.left;
              const y = e.clientY - rect.top;
              const col: PanelColumn = x < rect.width / 2 ? "left" : "right";
              const [kind, a, b] = raw.split(":");
              if (kind === "lib" && a) {
                const id = a as ModuleId;
                if (MODULE_MAP.has(id)) addModuleAtPoint(id, col, Math.max(0, x - 20), Math.max(0, y - 10));
              } else if (kind === "mod" && (a === "left" || a === "right") && b) {
                const id = b as ModuleId;
                if (MODULE_MAP.has(id)) {
                  moveModule(id, a, col, null);
                  updateCardPos(id, { x: Math.round(Math.max(0, x - 20)), y: Math.round(Math.max(0, y - 10)) });
                  persistFreeLayout();
                }
              }
            }}
          >
            {modules.length === 0 && (
              <div className="px-2 py-6 text-center text-[11.5px] leading-5 text-muted">
                点击编辑添加模块
              </div>
            )}
            {modules.map((id, index) => {
              const col: PanelColumn = layout.left.includes(id) ? "left" : "right";
              const pos = freeLayout[id] ?? { x: 8, y: index * 120, w: Math.max(170, Math.round(panelW) - 22) };
              return renderModuleCard(id, col, pos, index);
            })}
          </div>
        ) : (
          <div data-layout-mode="columns" data-column-count={layout.left.length > 0 && layout.right.length > 0 ? 2 : 1}>
            <div className="flex items-start gap-2">
              {(["left", "right"] as const).map((col) => {
                const list = layout[col];
                // 只有真正放了模块的栏才占据列宽；单列时该栏占满整行，不再强行分成两列。
                if (list.length === 0) return null;
                const libActive = libDragCol === col && !dragModule;
                const activeDrop = editMode && !!dragModule && dropTarget?.col === col && dropTarget.id === null;
                return (
                  <div
                    key={col}
                    data-panel={col}
                    onDragOver={(e) => {
                      if (!editMode || !dragModule) return;
                      if (!e.dataTransfer.types.includes("text/plain")) return;
                      e.preventDefault();
                      e.dataTransfer.dropEffect = "move";
                      if (dropTarget?.col !== col || dropTarget.id !== null) setDropTarget({ col, id: null });
                    }}
                    onDragLeave={(e) => {
                      if (!editMode || !dragModule) return;
                      if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
                      setDropTarget((t) => (t && t.col === col && t.id === null ? null : t));
                    }}
                    onDrop={(e) => {
                      if (!editMode || !dragModule) return;
                      e.preventDefault();
                      handleDrop(e.dataTransfer.getData("text/plain"), col, null);
                    }}
                    className={
                      "flex min-w-0 flex-1 flex-col gap-2.5 rounded-xl transition-all " +
                      (editMode
                        ? "border border-dashed p-1 " +
                          (activeDrop ? "border-accent/70 bg-accent-soft/20" : "border-border/70 bg-surface-secondary/20")
                        : "") +
                      (libActive ? " p-1 ring-2 ring-accent/70 bg-accent-soft/25" : "")
                    }
                  >
                    {editMode && (
                      <div className="px-0.5 pt-0.5 text-[10px] font-semibold text-muted">
                        {col === "left" ? "左栏" : "右栏"}
                      </div>
                    )}
                    {list.map((id) => renderModuleCard(id, col, null, 0))}
                  </div>
                );
              })}
            </div>
            {/* 空栏不抢占一半宽度，改为下方整条窄放置区（编辑模式或拖入模块时显示，也可接收拖到另一栏）。 */}
            {(["left", "right"] as const).map((col) => {
              if (layout[col].length > 0) return null;
              const showBar = editMode || libDragCol === col;
              if (!showBar) return null;
              const libActive = libDragCol === col && !dragModule;
              const activeDrop = editMode && !!dragModule && dropTarget?.col === col && dropTarget.id === null;
              return (
                <div
                  key={`drop-${col}`}
                  data-drop-col={col}
                  className={
                    "mt-2 flex h-9 items-center justify-center rounded-xl border border-dashed px-2 text-[11px] transition-all " +
                    (activeDrop || libActive
                      ? "border-accent bg-accent-soft/25 text-accent ring-1 ring-accent/50"
                      : "border-border/80 bg-surface-secondary/30 text-muted")
                  }
                >
                  {libActive ? `松开添加到${col === "left" ? "左" : "右"}栏` : activeDrop ? "松开放到这一栏" : `移到${col === "left" ? "左栏" : "右栏"}`}
                </div>
              );
            })}
          </div>
        )}

        {!customLayout && modules.length === 0 && !editMode && (
          <div className="px-2 py-6 text-center text-[11.5px] leading-5 text-muted">
            开启编辑模式添加模块
          </div>
        )}

        {/* 面板尺寸悬浮窗：整体等比缩放（宽度与高度按同一比例同步缩放） */}
        {showSize && (
          <div
            className="absolute z-50 w-[200px] rounded-xl border border-border bg-[var(--pal-pop-bg)] p-2.5 shadow-2xl"
            data-popover="size"
            data-no-drag
            style={{ right: 12 / panelScale, top: 42 / panelScale, transform: `scale(${1 / panelScale})`, transformOrigin: "top right" }}
            onPointerDown={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between text-[11px]">
              <span className="font-medium">比例</span>
              <span className="font-mono text-muted" data-panel-scale-value>{Math.round(panelScale * 100)}%</span>
            </div>
            <input
              type="range"
              aria-label="面板整体缩放比例"
              data-panel-scale-slider
              min={Math.round(PANEL_SCALE_MIN * 100)}
              max={Math.round(PANEL_SCALE_MAX * 100)}
              step={5}
              value={Math.round(panelScale * 100)}
              onChange={(e) => applyScale(Number(e.target.value) / 100)}
              onPointerDown={beginScaleDrag}
              onPointerUp={endScaleDrag}
              onPointerCancel={endScaleDrag}
              onLostPointerCapture={endScaleDrag}
              onBlur={endScaleDrag}
              onKeyUp={endScaleDrag}
              className="mt-1 h-5 w-full cursor-pointer accent-[var(--accent)]"
            />
            <div className="mt-0.5 text-[10px] text-muted">整体等比缩放</div>
          </div>
        )}

      </div>
      </div>
    </div>
    </div>
    </div>
  );
}




