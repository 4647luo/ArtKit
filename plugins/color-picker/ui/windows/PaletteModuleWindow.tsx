// 调色模块独立弹窗窗口（宿主 palette-module 窗口）：
// 点击调色面板里的模块后，由宿主把这个窗口贴到调色面板的左侧或右侧显示；
// 与主调色面板共享当前颜色、色板和主题，改色事件回传给主面板，由它写入已连接的绘画软件。

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { GripVertical, X } from "lucide-react";
import { api } from "@/plugin-sdk";
import { applyTheme } from "@/plugin-sdk";
import type { PaletteState } from "@/plugin-sdk";
import { hexToRgb, rgbToHex } from "../colorMath";
import { MODULE_MAP, type ModuleId, type RGB } from "../paletteModel";
import { PaletteModuleBody } from "../paletteWidgets";
import {
  EV_PALETTE_COLOR,
  EV_PALETTE_MODULE,
  EV_PALETTE_MODULE_READY,
  EV_PALETTE_STATE,
  EV_PALETTE_SWATCHES,
  PALETTE_THEME_VARS,
  STORAGE_CURRENT_RGB,
  STORAGE_SWATCHES,
  loadSwatches,
  paletteSurfaceVars,
} from "./PaletteWindow";

function readInitialRgb(): RGB {
  try {
    const raw = localStorage.getItem(STORAGE_CURRENT_RGB);
    if (raw) {
      const v = JSON.parse(raw) as Partial<RGB>;
      if (typeof v.r === "number" && typeof v.g === "number" && typeof v.b === "number") {
        return { r: Math.round(v.r), g: Math.round(v.g), b: Math.round(v.b) };
      }
    }
  } catch {
    /* ignore */
  }
  return { r: 70, g: 110, b: 210 };
}

function validModuleId(value: string | null | undefined): ModuleId | null {
  return value && MODULE_MAP.has(value as ModuleId) ? (value as ModuleId) : null;
}

export function PaletteModuleWindow() {
  const initialModule = useMemo<ModuleId>(() => {
    const q = new URLSearchParams(window.location.search).get("module");
    return validModuleId(q) ?? "sliders-rgb";
  }, []);
  const [moduleId, setModuleId] = useState<ModuleId>(initialModule);
  const [rgb, setRgb] = useState<RGB>(readInitialRgb);
  const [swatches, setSwatches] = useState<string[]>(loadSwatches);
  const [paletteState, setPaletteState] = useState<PaletteState | null>(null);
  const [systemDark, setSystemDark] = useState<boolean>(() => {
    try {
      return window.matchMedia("(prefers-color-scheme: dark)").matches;
    } catch {
      return false;
    }
  });

  const contentRef = useRef<HTMLDivElement | null>(null);
  const rgbRef = useRef(rgb);
  rgbRef.current = rgb;
  const lastEmittedRef = useRef<string>(`${rgb.r},${rgb.g},${rgb.b}`);
  const lastSizeRef = useRef<string>("");
  const resizeTimerRef = useRef<number | null>(null);
  const pendingColorRef = useRef<RGB | null>(null);

  const def = MODULE_MAP.get(moduleId) ?? MODULE_MAP.get("sliders-rgb");
  const hex = rgbToHex(rgb.r, rgb.g, rgb.b);
  const themeChoice = paletteState?.theme ?? "system";
  const effectiveTheme: "dark" | "light" = themeChoice === "system" ? (systemDark ? "dark" : "light") : themeChoice === "light" ? "light" : "dark";
  const bgMode = paletteState?.background ?? "solid";
  const transparent = bgMode !== "solid";

  useEffect(() => {
    try {
      const mq = window.matchMedia("(prefers-color-scheme: dark)");
      const onChange = () => setSystemDark(!!mq.matches);
      onChange();
      mq.addEventListener("change", onChange);
      return () => mq.removeEventListener("change", onChange);
    } catch {
      return;
    }
  }, []);

  // 主动向主面板索取当前颜色（打开模块 / 窗口重新可见时调用，主面板会无条件补发一次当前色）。
  const requestCurrentColor = useCallback(() => {
    void emit(EV_PALETTE_MODULE_READY, {}).catch(() => undefined);
  }, []);

  // 读取宿主状态：主题、背景模式，以及当前已打开的模块 id（首次显示时事件可能早于挂载）。
  useEffect(() => {
    let disposed = false;
    const offs: Array<() => void> = [];
    const adoptModuleId = (value: string | null | undefined) => {
      const mid = validModuleId(value);
      if (!mid) return;
      setModuleId((prev) => {
        if (prev === mid) return prev;
        lastSizeRef.current = "";
        return mid;
      });
    };
    void api
      .paletteGetState()
      .then((st) => {
        if (disposed) return;
        setPaletteState(st);
        adoptModuleId(st.moduleId);
      })
      .catch((e) => console.warn("palette-module: 读取宿主状态失败", e));
    void listen<PaletteState>(EV_PALETTE_STATE, (e) => {
      if (!e.payload) return;
      setPaletteState(e.payload);
      // 兜底：即使 artkit://palette-module 事件早于窗口挂载或丢失，也能从完整状态里切到正确模块。
      adoptModuleId(e.payload.moduleId);
    })
      .then((f) => (disposed ? f() : offs.push(f)))
      .catch((e) => console.warn("palette-module: 监听状态事件失败", e));
    void listen<{ moduleId?: string }>(EV_PALETTE_MODULE, (e) => {
      adoptModuleId(e.payload?.moduleId);
      // 每次重新打开模块时主动索取当前色，避免关闭期间主面板改过色但去重逻辑没有重发。
      requestCurrentColor();
    })
      .then((f) => (disposed ? f() : offs.push(f)))
      .catch((e) => console.warn("palette-module: 监听模块切换失败", e));
    return () => {
      disposed = true;
      offs.forEach((f) => f());
    };
  }, [requestCurrentColor]);

  // 与调色面板同步颜色：本窗口改色 → 广播；主面板改色 → 接收。
  // 当前色只由主调色面板持久化，模块窗口不再重复写入 localStorage。
  useEffect(() => {
    const key = `${rgb.r},${rgb.g},${rgb.b}`;
    if (lastEmittedRef.current === key) return;
    lastEmittedRef.current = key;
    void emit(EV_PALETTE_COLOR, { source: "module", r: rgb.r, g: rgb.g, b: rgb.b }).catch((e) =>
      console.warn("palette-module: 广播颜色失败", e),
    );
  }, [rgb]);

  useEffect(() => {
    let disposed = false;
    const offs: Array<() => void> = [];
    const applyIncomingColor = (incoming: RGB) => {
      const cur = rgbRef.current;
      if (rgbToHex(incoming.r, incoming.g, incoming.b) === rgbToHex(cur.r, cur.g, cur.b)) return;
      lastEmittedRef.current = `${incoming.r},${incoming.g},${incoming.b}`;
      setRgb(incoming);
    };
    const handlePaletteColor = (p: { source?: string; r?: number; g?: number; b?: number } | null | undefined) => {
      if (!p || p.source !== "palette") return;
      if (typeof p.r !== "number" || typeof p.g !== "number" || typeof p.b !== "number") return;
      const incoming = {
        r: Math.max(0, Math.min(255, Math.round(p.r))),
        g: Math.max(0, Math.min(255, Math.round(p.g))),
        b: Math.max(0, Math.min(255, Math.round(p.b))),
      };
      // 隐藏时只记下最新颜色，等窗口重新可见再应用，避免后台无意义的 React 重渲染。
      if (document.visibilityState === "hidden") {
        pendingColorRef.current = incoming;
        return;
      }
      pendingColorRef.current = null;
      applyIncomingColor(incoming);
    };
    void listen<{ source?: string; r?: number; g?: number; b?: number }>(EV_PALETTE_COLOR, (e) => {
      handlePaletteColor(e.payload);
    })
      .then((f) => (disposed ? f() : offs.push(f)))
      .catch((e) => console.warn("palette-module: 监听颜色事件失败", e));
    void listen<string[]>(EV_PALETTE_SWATCHES, (e) => {
      if (Array.isArray(e.payload)) setSwatches(e.payload);
    })
      .then((f) => (disposed ? f() : offs.push(f)))
      .catch((e) => console.warn("palette-module: 监听色板事件失败", e));
    const onVisibility = () => {
      if (document.visibilityState !== "visible") return;
      const pending = pendingColorRef.current;
      if (pending) {
        pendingColorRef.current = null;
        applyIncomingColor(pending);
      }
      requestCurrentColor();
    };
    document.addEventListener("visibilitychange", onVisibility);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void closeModule();
    };
    window.addEventListener("keydown", onKey);
    // 通知主面板补发一次当前颜色（避免弹窗首次创建时颜色还是默认值）。
    requestCurrentColor();
    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("keydown", onKey);
      offs.forEach((f) => f());
    };
  }, [requestCurrentColor]);

  // 主题变量写入根节点；窗口透明底。
  useEffect(() => {
    const root = document.documentElement;
    const body = document.body;
    const prevRootBg = root.style.background;
    const prevBodyBg = body.style.background;
    const prevVars = new Map<string, string>();
    const surface = paletteSurfaceVars(effectiveTheme, bgMode);
    const themeVars = { ...PALETTE_THEME_VARS[effectiveTheme], ...surface };
    // 弹窗悬浮在参考图/画布上方，透明模式下比主面板稍实一点保证滑块可读。
    themeVars["--pal-panel-bg"] =
      effectiveTheme === "dark"
        ? transparent
          ? "rgba(18, 20, 28, 0.78)"
          : "#111319"
        : transparent
          ? "rgba(255, 255, 255, 0.76)"
          : "#ffffff";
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
  }, [effectiveTheme, bgMode, transparent]);

  // 内容高度变化时让宿主把弹窗收紧 / 拉高并重新贴到调色面板左右。
  useEffect(() => {
    const el = contentRef.current;
    if (!el) return;
    const report = () => {
      if (resizeTimerRef.current) window.clearTimeout(resizeTimerRef.current);
      resizeTimerRef.current = window.setTimeout(() => {
        const rect = el.getBoundingClientRect();
        const width = Math.max(280, Math.round(window.innerWidth || 420));
        const height = Math.max(120, Math.ceil(rect.height + 1));
        const key = `${width}x${height}`;
        if (key === lastSizeRef.current) return;
        lastSizeRef.current = key;
        void api.paletteResizeModule(width, height).catch(() => undefined);
      }, 80);
    };
    const ro = new ResizeObserver(report);
    ro.observe(el);
    report();
    return () => {
      ro.disconnect();
      if (resizeTimerRef.current) window.clearTimeout(resizeTimerRef.current);
    };
  }, [moduleId]);

  const closeModule = useCallback(async () => {
    try {
      await api.paletteCloseModule();
    } catch {
      try {
        await getCurrentWindow().hide();
      } catch {
        /* ignore */
      }
    }
  }, []);

  const startDrag = async (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("[data-no-drag]")) return;
    try {
      await getCurrentWindow().startDragging();
    } catch {
      /* ignore */
    }
  };

  const addSwatch = () => {
    const next = [hex, ...swatches.filter((v) => v.toLowerCase() !== hex.toLowerCase())].slice(0, 32);
    try {
      localStorage.setItem(STORAGE_SWATCHES, JSON.stringify(next));
    } catch {
      /* ignore */
    }
    setSwatches(next);
    void emit(EV_PALETTE_SWATCHES, next).catch(() => undefined);
  };

  const removeSwatch = (value: string) => {
    const next = swatches.filter((v) => v !== value);
    try {
      localStorage.setItem(STORAGE_SWATCHES, JSON.stringify(next));
    } catch {
      /* ignore */
    }
    setSwatches(next);
    void emit(EV_PALETTE_SWATCHES, next).catch(() => undefined);
  };

  const onColorChange = (next: RGB) => {
    const rounded = { r: Math.max(0, Math.min(255, Math.round(next.r))), g: Math.max(0, Math.min(255, Math.round(next.g))), b: Math.max(0, Math.min(255, Math.round(next.b))) };
    setRgb(rounded);
  };

  return (
    <div className="min-h-screen w-full bg-transparent p-0 text-foreground" data-theme={effectiveTheme} data-bg={bgMode}>
      <div
        ref={contentRef}
        className="flex w-full flex-col overflow-hidden rounded-[5px] border shadow-[0_6px_20px_rgba(0,0,0,0.22)]"
        style={{
          background: "var(--pal-panel-bg)",
          borderColor: "var(--pal-panel-border)",
          backdropFilter: transparent ? "blur(18px)" : undefined,
          WebkitBackdropFilter: transparent ? "blur(18px)" : undefined,
        }}
      >
        <div
          className="flex h-[32px] shrink-0 cursor-grab items-center gap-1.5 border-b border-border px-1.5 active:cursor-grabbing"
          style={{ background: "var(--pal-header-bg)" }}
          onPointerDown={(e) => void startDrag(e)}
          title="拖动标题栏移动模块弹窗"
        >
          <GripVertical className="h-3.5 w-3.5 shrink-0 text-muted" />
          <span className="h-3.5 w-3.5 shrink-0 rounded-full border border-white/30 shadow-inner" style={{ backgroundColor: hex }} />
          <span className="min-w-0 flex-1 truncate select-none text-[12px] font-semibold">{def?.title ?? "调色模块"}</span>
          <button
            type="button"
            data-no-drag
            aria-label="关闭模块弹窗"
            title="关闭（Esc）"
            onPointerDown={(e) => e.stopPropagation()}
            onClick={() => void closeModule()}
            className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-muted transition-colors hover:bg-danger-soft hover:text-danger"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
        <div className="p-2.5">
          {def && (
            <PaletteModuleBody
              def={def}
              rgb={rgb}
              onChange={onColorChange}
              hex={hex}
              swatches={swatches}
              onAddSwatch={addSwatch}
              onRemoveSwatch={removeSwatch}
            />
          )}
        </div>
      </div>
    </div>
  );
}