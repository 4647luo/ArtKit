// 调色面板自定义窗口的自由布局逻辑：卡片定位、尺寸测量、拖动/缩放与本地持久化。

import { useCallback, useEffect } from "react";
import type { Dispatch, PointerEvent as ReactPointerEvent, RefObject, SetStateAction } from "react";
import { CHANNELS, clamp, type ColorModel } from "../../colorMath";
import { MODULE_MAP, STORAGE_FREE_LAYOUT, type FreeCardPos, type ModuleId } from "./paletteStorage";

export interface PaletteFreeLayoutOptions {
  customLayout: boolean;
  modules: ModuleId[];
  freeLayout: Record<string, FreeCardPos>;
  setFreeLayout: Dispatch<SetStateAction<Record<string, FreeCardPos>>>;
  freeLayoutRef: RefObject<Record<string, FreeCardPos>>;
  stackTopsRef: RefObject<Record<string, number>>;
  customLayoutPrevRef: RefObject<boolean>;
  panelW: number;
  swatchesLength: number;
  editMode: boolean;
  setMovingCard: (id: ModuleId | null) => void;
  canvasRef: RefObject<HTMLDivElement | null>;
  cardRefs: RefObject<Record<string, HTMLDivElement | null>>;
  setCanvasHeight: Dispatch<SetStateAction<number>>;
  effectiveTheme: "dark" | "light";
  bgMode: string;
  setStatus: (msg: string) => void;
}

export function usePaletteFreeLayout({
  customLayout,
  modules,
  freeLayout,
  setFreeLayout,
  freeLayoutRef,
  stackTopsRef,
  customLayoutPrevRef,
  panelW,
  swatchesLength,
  editMode,
  setMovingCard,
  canvasRef,
  cardRefs,
  setCanvasHeight,
  effectiveTheme,
  bgMode,
  setStatus,
}: PaletteFreeLayoutOptions) {
  const estimateModuleHeight = useCallback((id: ModuleId): number => {
    const def = MODULE_MAP.get(id);
    if (!def) return 120;
    if (def.kind === "wheel") return 320;
    if (def.kind === "cangse") return 320;
    if (def.kind === "swatches") return swatchesLength ? 150 + Math.ceil(swatchesLength / 6) * 34 : 140;
    if (def.kind === "history") return 120;
    if (def.kind === "tones") return 165;
    if (def.kind === "gradient") return 96;
    if (def.kind === "sliders" && def.model) return 64 + CHANNELS[def.model as ColorModel].length * 31;
    return 140;
  }, [swatchesLength]);

  // 自定义窗口开启时补齐缺失的卡片位置（从普通纵向排列切换时沿用当前视觉位置）；
  // 禁止越界并随面板宽度收缩卡片宽度。
  useEffect(() => {
    if (!customLayout) {
      customLayoutPrevRef.current = false;
      return;
    }
    const maxW = Math.max(170, Math.round(panelW) - 22);
    let next: Record<string, FreeCardPos> | null = null;
    const base: Record<string, FreeCardPos> = {};
    let bottom = 0;
    for (const id of modules) {
      const prev = freeLayout[id];
      if (prev) {
        const w = clamp(Math.round(prev.w || maxW), 170, maxW);
        const x = clamp(Math.round(prev.x), 0, Math.max(0, Math.round(panelW) - 8 - Math.min(w, Math.max(120, Math.round(panelW) - 8))));
        const y = Math.max(0, Math.round(prev.y));
        base[id] = { x, y, w };
        bottom = Math.max(bottom, y + estimateModuleHeight(id));
      }
    }
    for (const id of modules) {
      if (base[id]) continue;
      const stackY = !customLayoutPrevRef.current ? stackTopsRef.current[id] : undefined;
      const y = stackY !== undefined ? stackY : bottom + 8;
      base[id] = { x: 8, y: Math.max(0, Math.round(y)), w: maxW };
      bottom = Math.max(bottom, Math.round(y) + estimateModuleHeight(id));
    }
    const keysNow = Object.keys(freeLayout);
    const keysNext = Object.keys(base);
    const changed =
      keysNow.length !== keysNext.length ||
      keysNext.some((k) => {
        const a = freeLayout[k];
        const b = base[k];
        return !a || a.x !== b.x || a.y !== b.y || a.w !== b.w;
      });
    if (changed) {
      next = base;
      setFreeLayout(base);
      try {
        localStorage.setItem(STORAGE_FREE_LAYOUT, JSON.stringify(base));
      } catch {
        /* ignore */
      }
    }
    customLayoutPrevRef.current = true;
  }, [customLayout, modules, freeLayout, panelW, estimateModuleHeight]);

  // 测量普通模式下的纵向位置（用于切换到自定义窗口时保持当前排列），
  // 并在自定义模式下按卡片实际高度计算画布高度。
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let raf = 0;
    const measure = () => {
      const el = canvasRef.current;
      if (!el) return;
      if (customLayout) {
        let maxBottom = 0;
        for (const id of modules) {
          const card = cardRefs.current[id];
          const pos = freeLayoutRef.current[id];
          if (card && pos) maxBottom = Math.max(maxBottom, pos.y + card.offsetHeight);
        }
        const nextH = Math.max(120, Math.ceil(maxBottom + 6));
        setCanvasHeight((h) => (Math.abs(h - nextH) > 1 ? nextH : h));
      } else {
        const base = el.getBoundingClientRect().top;
        const tops: Record<string, number> = {};
        for (const id of modules) {
          const card = cardRefs.current[id];
          if (card) tops[id] = Math.max(0, Math.round(card.getBoundingClientRect().top - base));
        }
        stackTopsRef.current = tops;
      }
    };
    const schedule = () => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(measure);
    };
    schedule();
    const ro = new ResizeObserver(schedule);
    ro.observe(canvas);
    for (const id of modules) {
      const card = cardRefs.current[id];
      if (card) ro.observe(card);
    }
    return () => {
      cancelAnimationFrame(raf);
      ro.disconnect();
    };
  }, [modules, customLayout, freeLayout, panelW, effectiveTheme, bgMode]);

  const updateCardPos = (id: ModuleId, patch: Partial<FreeCardPos>) => {
    setFreeLayout((prev) => {
      const cur = prev[id] ?? { x: 8, y: 8, w: Math.max(170, Math.round(panelW) - 22) };
      const next = { ...prev, [id]: { ...cur, ...patch } };
      freeLayoutRef.current = next;
      return next;
    });
  };

  const persistFreeLayout = () => {
    try {
      localStorage.setItem(STORAGE_FREE_LAYOUT, JSON.stringify(freeLayoutRef.current));
    } catch {
      /* ignore */
    }
  };

  const startCardMove = (e: ReactPointerEvent<HTMLDivElement>, id: ModuleId) => {
    if (!customLayout || !editMode || e.button !== 0) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("button, input, [data-no-drag]")) return;
    const canvas = canvasRef.current;
    const pos = freeLayoutRef.current[id];
    if (!canvas || !pos) return;
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const startY = e.clientY;
    const origX = pos.x;
    const origY = pos.y;
    const canvasW = canvas.clientWidth || panelW;
    const cardW = Math.min(pos.w, Math.max(120, canvasW - 8));
    const onMove = (ev: PointerEvent) => {
      const nx = clamp(origX + (ev.clientX - startX), 0, Math.max(0, canvasW - Math.min(cardW, canvasW)));
      const ny = Math.max(0, origY + (ev.clientY - startY));
      updateCardPos(id, { x: Math.round(nx), y: Math.round(ny) });
    };
    const finishDrag = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", finishDrag);
      window.removeEventListener("pointercancel", finishDrag);
      window.removeEventListener("blur", finishDrag);
      setMovingCard(null);
      persistFreeLayout();
    };
    setMovingCard(id);
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", finishDrag);
    window.addEventListener("pointercancel", finishDrag);
    window.addEventListener("blur", finishDrag);
  };

  const startCardResize = (e: ReactPointerEvent<HTMLDivElement>, id: ModuleId) => {
    if (!customLayout || !editMode || e.button !== 0) return;
    const canvas = canvasRef.current;
    const pos = freeLayoutRef.current[id];
    if (!canvas || !pos) return;
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const origW = pos.w;
    const origX = pos.x;
    const canvasW = canvas.clientWidth || panelW;
    const onMove = (ev: PointerEvent) => {
      const maxW = Math.max(170, canvasW - origX);
      const nw = clamp(origW + (ev.clientX - startX), 170, maxW);
      updateCardPos(id, { w: Math.round(nw) });
    };
    const finishDrag = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", finishDrag);
      window.removeEventListener("pointercancel", finishDrag);
      window.removeEventListener("blur", finishDrag);
      setMovingCard(null);
      persistFreeLayout();
    };
    setMovingCard(id);
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", finishDrag);
    window.addEventListener("pointercancel", finishDrag);
    window.addEventListener("blur", finishDrag);
  };

  const resetFreeLayout = () => {
    const next: Record<string, FreeCardPos> = {};
    const maxW = Math.max(170, Math.round(panelW) - 22);
    let y = 8;
    for (const id of modules) {
      next[id] = { x: 8, y, w: maxW };
      y += estimateModuleHeight(id) + 8;
    }
    freeLayoutRef.current = next;
    setFreeLayout(next);
    try {
      localStorage.setItem(STORAGE_FREE_LAYOUT, JSON.stringify(next));
    } catch {
      /* ignore */
    }
    setStatus("已重置模块卡片排列");
  };

  return {
    estimateModuleHeight,
    updateCardPos,
    persistFreeLayout,
    startCardMove,
    startCardResize,
    resetFreeLayout,
  };
}