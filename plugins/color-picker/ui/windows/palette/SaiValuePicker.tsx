// SAI 风格明度/饱和度选择器：上方 V 滑块、左侧 S 滑块与带网格的 S×V 方块。
import { useCallback, useEffect, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { hsvToRgb, rgbToHex, rgbToHsv } from "../../colorMath";
import type { RGB } from "./paletteTypes";

interface Props {
  rgb: RGB;
  onChange: (rgb: RGB) => void;
}

function clamp01(n: number): number {
  return Math.min(1, Math.max(0, n));
}

function roundRgb(c: { r: number; g: number; b: number }): RGB {
  return {
    r: Math.round(clamp01(c.r / 255) * 255),
    g: Math.round(clamp01(c.g / 255) * 255),
    b: Math.round(clamp01(c.b / 255) * 255),
  };
}

export function SaiValuePicker({ rgb, onChange }: Props) {
  const hsv = rgbToHsv(rgb.r, rgb.g, rgb.b);
  const lastHueRef = useRef(hsv.h);
  if (hsv.s > 1 && hsv.v > 1) lastHueRef.current = hsv.h;
  const hue = hsv.s > 1 && hsv.v > 1 ? hsv.h : lastHueRef.current;
  const sat = clamp01(hsv.s / 100);
  const val = clamp01(hsv.v / 100);
  const hueRgb = hsvToRgb(hue, 100, 100);
  const hueHex = rgbToHex(hueRgb.r, hueRgb.g, hueRgb.b);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [box, setBox] = useState({ w: 0, h: 0 });
  const dragRef = useRef<"square" | "v" | "s" | null>(null);

  useEffect(() => {
    const el = canvasRef.current;
    if (!el) return;
    const parent = el.parentElement;
    if (!parent) return;
    const measure = () => {
      const r = parent.getBoundingClientRect();
      setBox({ w: Math.max(1, Math.round(r.width)), h: Math.max(1, Math.round(r.height)) });
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(parent);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || box.w < 2 || box.h < 2) return;
    const dpr = window.devicePixelRatio || 1;
    const pw = Math.round(box.w * dpr);
    const ph = Math.round(box.h * dpr);
    if (canvas.width !== pw || canvas.height !== ph) {
      canvas.width = pw;
      canvas.height = ph;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    // X 轴为明度 V（左黑右亮），Y 轴为饱和度 S（上灰下艳），与参考样式一致。
    for (let y = 0; y < ph; y += 1) {
      const s = y / Math.max(1, ph - 1);
      for (let x = 0; x < pw; x += 1) {
        const v = x / Math.max(1, pw - 1);
        const c = hsvToRgb(hue, s * 100, v * 100);
        ctx.fillStyle = `rgb(${Math.round(c.r)},${Math.round(c.g)},${Math.round(c.b)})`;
        ctx.fillRect(x, y, 1, 1);
      }
    }
    // SAI 风格的细网格：淡色分割线形成像素块观感。
    const step = Math.max(8, Math.round(9 * dpr));
    ctx.strokeStyle = "rgba(255,255,255,0.16)";
    ctx.lineWidth = 1;
    for (let x = step; x < pw; x += step) {
      ctx.beginPath();
      ctx.moveTo(x + 0.5, 0);
      ctx.lineTo(x + 0.5, ph);
      ctx.stroke();
    }
    for (let y = step; y < ph; y += step) {
      ctx.beginPath();
      ctx.moveTo(0, y + 0.5);
      ctx.lineTo(pw, y + 0.5);
      ctx.stroke();
    }
    ctx.strokeStyle = "rgba(0,0,0,0.28)";
    ctx.strokeRect(0.5, 0.5, pw - 1, ph - 1);
  }, [hue, box.w, box.h]);

  const emitHsv = useCallback(
    (s: number, v: number) => {
      onChange(roundRgb(hsvToRgb(hue, clamp01(s) * 100, clamp01(v) * 100)));
    },
    [hue, onChange],
  );

  const applyPointer = useCallback(
    (kind: "square" | "v" | "s", e: ReactPointerEvent) => {
      const rect = e.currentTarget.getBoundingClientRect();
      if (kind === "v") {
        const v = clamp01((e.clientX - rect.left) / Math.max(1, rect.width));
        emitHsv(sat, v);
      } else if (kind === "s") {
        const s = clamp01((e.clientY - rect.top) / Math.max(1, rect.height));
        emitHsv(s, val);
      } else {
        const v = clamp01((e.clientX - rect.left) / Math.max(1, rect.width));
        const s = clamp01((e.clientY - rect.top) / Math.max(1, rect.height));
        emitHsv(s, v);
      }
    },
    [emitHsv, sat, val],
  );

  const startDrag = (kind: "square" | "v" | "s") => (e: ReactPointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    dragRef.current = kind;
    e.currentTarget.setPointerCapture(e.pointerId);
    applyPointer(kind, e);
  };
  const moveDrag = (kind: "square" | "v" | "s") => (e: ReactPointerEvent<HTMLDivElement>) => {
    if (dragRef.current !== kind) return;
    applyPointer(kind, e);
  };
  const endDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (dragRef.current) dragRef.current = null;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
  };

  const NONE = "pointer-events-none";
  return (
    <div className="flex w-full flex-col gap-1 select-none" data-sai-value-picker>
      <div className="flex items-center gap-1.5">
        <span className="w-3 shrink-0" />
        <div
          className="relative h-4 min-w-0 flex-1 cursor-pointer touch-none rounded-[2px] border border-[var(--pal-track-border)]"
          style={{ background: `linear-gradient(90deg, #000 0%, ${hueHex} 100%)` }}
          data-sai-v-slider
          onPointerDown={startDrag("v")}
          onPointerMove={moveDrag("v")}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
        >
          <div
            className={`${NONE} absolute top-1/2 h-[15px] w-[8px] -translate-x-1/2 -translate-y-1/2 rounded-[1px] border border-black/70 bg-white shadow-[0_0_0_1px_rgba(255,255,255,0.35)]`}
            style={{ left: `${val * 100}%` }}
          />
        </div>
        <span className="w-8 shrink-0 text-right font-mono text-[9.5px] leading-none text-muted" data-sai-v-label>
          V {Math.round(val * 100)}%
        </span>
      </div>

      <div className="flex min-h-0 items-stretch gap-1.5">
        <div className="flex w-3 shrink-0 flex-col items-center gap-0.5">
          <div
            className="relative w-3 min-h-[80px] flex-1 cursor-pointer touch-none overflow-hidden rounded-[2px] border border-[var(--pal-track-border)]"
            style={{ background: `linear-gradient(180deg, #b0b0b0 0%, ${hueHex} 100%)` }}
            data-sai-s-slider
            onPointerDown={startDrag("s")}
            onPointerMove={moveDrag("s")}
            onPointerUp={endDrag}
            onPointerCancel={endDrag}
          >
            <div
              className={`${NONE} absolute left-1/2 h-[8px] w-[15px] -translate-x-1/2 -translate-y-1/2 rounded-[1px] border border-black/70 bg-white shadow-[0_0_0_1px_rgba(255,255,255,0.35)]`}
              style={{ top: `${sat * 100}%` }}
            />
          </div>
          <span
            className="shrink-0 font-mono text-[9.5px] leading-none text-muted"
            style={{ writingMode: "vertical-rl" }}
            data-sai-s-label
          >
            S {Math.round(sat * 100)}%
          </span>
        </div>

        <div
          className="relative min-h-[118px] min-w-0 flex-1 cursor-crosshair touch-none overflow-hidden rounded-[2px]"
          data-sai-value-square
          onPointerDown={startDrag("square")}
          onPointerMove={moveDrag("square")}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
        >
          <canvas ref={canvasRef} className="block h-full w-full" style={{ width: "100%", height: "100%" }} />
          <div
            className={`${NONE} absolute h-[9px] w-[9px] -translate-x-1/2 -translate-y-1/2 border border-white shadow-[0_0_0_1px_rgba(0,0,0,0.85),inset_0_0_0_1px_rgba(0,0,0,0.55)]`}
            style={{ left: `${val * 100}%`, top: `${sat * 100}%` }}
          >
            <span className="absolute inset-[2px] block bg-white mix-blend-difference" />
          </div>
        </div>
      </div>
    </div>
  );
}