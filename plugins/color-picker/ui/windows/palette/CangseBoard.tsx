// 调色面板藏色盘模块：固定 CIELAB L* 明度的 a*/b* 色域切片与明度滑块。

import { useEffect, useMemo, useRef } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import {
  clamp,
  clamp255,
  labToRgbGamut,
  nearestInGamutLab,
  rgbToHex,
  rgbToLab,
} from "../../colorMath";
import { SLIDER_THUMB_CLASS, type RGB } from "./paletteTypes";

const CANG_W = 228;
const CANG_H = 228;
const CANG_RANGE = 100;

export function CangseBoard({ rgb, onChange }: { rgb: RGB; onChange: (c: RGB) => void }) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const dragRef = useRef(false);
  const lab = useMemo(() => rgbToLab(rgb.r, rgb.g, rgb.b), [rgb]);
  const fixedL = Math.round(clamp(lab.l, 0, 100));
  const lGradient = useMemo(() => {
    return [0, 25, 50, 75, 100]
      .map((l) => {
        const c = labToRgbGamut(l, 0, 0);
        return `${rgbToHex(c.r, c.g, c.b)} ${l}%`;
      })
      .join(", ");
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    canvas.width = CANG_W * dpr;
    canvas.height = CANG_H * dpr;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, CANG_W, CANG_H);
    const off = document.createElement("canvas");
    off.width = CANG_W;
    off.height = CANG_H;
    const octx = off.getContext("2d");
    if (!octx) return;
    const img = octx.createImageData(CANG_W, CANG_H);
    for (let y = 0; y < CANG_H; y++) {
      const bLab = CANG_RANGE - ((y + 0.5) / CANG_H) * CANG_RANGE * 2;
      for (let x = 0; x < CANG_W; x++) {
        const aLab = ((x + 0.5) / CANG_W) * CANG_RANGE * 2 - CANG_RANGE;
        const c = labToRgbGamut(fixedL, aLab, bLab);
        const i = (y * CANG_W + x) * 4;
        if (c.inGamut) {
          img.data[i] = clamp255(c.r);
          img.data[i + 1] = clamp255(c.g);
          img.data[i + 2] = clamp255(c.b);
          img.data[i + 3] = 255;
        } else {
          img.data[i + 3] = 0;
        }
      }
    }
    octx.putImageData(img, 0, 0);
    ctx.drawImage(off, 0, 0);
  }, [fixedL]);

  const applyFromPoint = (clientX: number, clientY: number) => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const u = clamp((clientX - rect.left) / Math.max(1, rect.width), 0, 1);
    const v = clamp((clientY - rect.top) / Math.max(1, rect.height), 0, 1);
    const aLab = u * CANG_RANGE * 2 - CANG_RANGE;
    const bLab = (1 - v) * CANG_RANGE * 2 - CANG_RANGE;
    const near = nearestInGamutLab(fixedL, aLab, bLab);
    onChange({ r: clamp255(near.r), g: clamp255(near.g), b: clamp255(near.blue) });
  };

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    dragRef.current = true;
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    applyFromPoint(e.clientX, e.clientY);
  };
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragRef.current) return;
    e.preventDefault();
    applyFromPoint(e.clientX, e.clientY);
  };
  const endDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragRef.current) return;
    dragRef.current = false;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
  };

  const setLightness = (nextL: number) => {
    const near = nearestInGamutLab(clamp(nextL, 0, 100), lab.a, lab.b);
    onChange({ r: clamp255(near.r), g: clamp255(near.g), b: clamp255(near.blue) });
  };

  const left = clamp(((lab.a + CANG_RANGE) / (CANG_RANGE * 2)) * 100, 0, 100);
  const top = clamp((1 - (lab.b + CANG_RANGE) / (CANG_RANGE * 2)) * 100, 0, 100);

  return (
    <div className="mx-auto flex w-full flex-col items-center justify-center gap-1.5" data-cangse-module>
      <div
        className="relative aspect-square w-full max-w-[196px] shrink-0 cursor-crosshair touch-none select-none overflow-hidden rounded-xl border border-border bg-surface-secondary"
        data-cangse-board
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        title={`藏色盘 · L* ${fixedL}`}
      >
        <canvas ref={canvasRef} className="h-full w-full" />
        <span
          className="pointer-events-none absolute h-[14px] w-[14px] -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,0.55)]"
          style={{ left: `${left}%`, top: `${top}%`, backgroundColor: rgbToHex(rgb.r, rgb.g, rgb.b) }}
        />
      </div>
      <div className="flex h-[18px] w-full max-w-[196px] shrink-0 items-center gap-1.5">
        <span className="w-3.5 shrink-0 text-right font-mono text-[10.5px] font-semibold text-muted">L*</span>
        <div className="relative h-[16px] min-w-0 flex-1">
          <div
            className="pointer-events-none absolute inset-x-[6px] top-1/2 h-[6px] -translate-y-1/2 rounded-full border border-[var(--pal-track-border)]"
            style={{ background: `linear-gradient(90deg, ${lGradient})` }}
          />
          <input
            type="range"
            data-cangse-lightness
            aria-label="藏色盘明度"
            min={0}
            max={100}
            step={1}
            value={fixedL}
            onChange={(e) => setLightness(Number(e.target.value))}
            className={SLIDER_THUMB_CLASS}
          />
        </div>
        <span className="w-7 shrink-0 text-right font-mono text-[10.5px] text-muted">{fixedL}</span>
      </div>
    </div>
  );
}