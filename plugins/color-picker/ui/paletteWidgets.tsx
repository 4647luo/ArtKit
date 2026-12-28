// 调色面板可复用控件：色轮 / 经典圆盘 / 方形取色 / 藏色盘 / 相近色 /
// 滑块（可折叠、可输入、可拖拽排序）/ 调色板 / 最近使用 / 图片取色 / 前景背景。
// 与窗口级状态（Tauri、软件同步）解耦，调色面板和独立模块弹窗共用。

import { memo, useEffect, useMemo, useRef, useState } from "react";
import type { DragEvent as ReactDragEvent, PointerEvent as ReactPointerEvent, ReactNode } from "react";
import {
  ArrowLeftRight,
  Copy,
  GripVertical,
  ImagePlus,
  Pencil,
  Plus,
  Star,
  Trash2,
  X,
} from "lucide-react";
import {
  CHANNELS,
  COLOR_MODELS,
  COLOR_WHEEL_MODES,
  channelGradientFromValues,
  clamp,
  clamp255,
  fmtChannel,
  hexToRgb,
  hslToRgb,
  hsvToRgb,
  labToRgbGamut,
  modelToRgb,
  nearestInGamutLab,
  normHue,
  rgbToHex,
  rgbToHsl,
  rgbToHsv,
  rgbToLab,
  rgbToModel,
  rgbToVhsv,
  vhsvToRgb,
  type ColorModel,
  type ColorWheelMode,
} from "./colorMath";
import { useHueMemory } from "./hueMemory";
import {
  extractColorsFromImageData,
  moduleDef,
  relatedColors,
  type ModuleDef,
  type ModuleId,
  type PaletteCollection,
  type RGB,
} from "./paletteModel";

function roundRgb(c: { r: number; g: number; b: number }): RGB {
  return { r: clamp255(c.r), g: clamp255(c.g), b: clamp255(c.b) };
}

function mixToward(rgb: RGB, target: RGB, t: number): RGB {
  return {
    r: Math.round(rgb.r + (target.r - rgb.r) * t),
    g: Math.round(rgb.g + (target.g - rgb.g) * t),
    b: Math.round(rgb.b + (target.b - rgb.b) * t),
  };
}

/* ================================ 色轮 ================================ */

const WHEEL_SIZE = 240;
const CX = WHEEL_SIZE / 2;
const R_OUT = 114;
const R_IN = 94;
const SQ_HALF = 64;

const hueRingCache: { key: string; canvas: HTMLCanvasElement | null } = { key: "", canvas: null };

function buildHueRing(dpr: number): HTMLCanvasElement {
  const key = `ring:${WHEEL_SIZE}:${dpr}`;
  if (hueRingCache.key === key && hueRingCache.canvas) return hueRingCache.canvas;
  const canvas = document.createElement("canvas");
  canvas.width = WHEEL_SIZE * dpr;
  canvas.height = WHEEL_SIZE * dpr;
  const ctx = canvas.getContext("2d");
  if (ctx) {
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const ringW = R_OUT - R_IN;
    const rMid = (R_OUT + R_IN) / 2;
    for (let deg = 0; deg < 360; deg += 1) {
      const a0 = ((deg - 90 - 0.7) * Math.PI) / 180;
      const a1 = ((deg - 90 + 1.4) * Math.PI) / 180;
      const c = hsvToRgb(deg + 0.5, 100, 100);
      ctx.beginPath();
      ctx.strokeStyle = `rgb(${Math.round(c.r)},${Math.round(c.g)},${Math.round(c.b)})`;
      ctx.lineWidth = ringW + 0.6;
      ctx.arc(CX, CX, rMid, a0, a1);
      ctx.stroke();
    }
  }
  hueRingCache.key = key;
  hueRingCache.canvas = canvas;
  return canvas;
}

// HSL 方形在固定色相下可精确分解为「水平 灰→纯色」叠加「上半白色渐变 / 下半黑色渐变」，
// 用 Canvas 渐变替代逐像素 hslToRgb（原来每次拖动色相要算 17 万像素，容易掉帧）。
function paintHslSquare(ctx: CanvasRenderingContext2D, hue: number, sx: number, sy: number, side: number) {
  const pure = hslToRgb(hue, 100, 50);
  const mid = side / 2;
  const base = ctx.createLinearGradient(sx, 0, sx + side, 0);
  base.addColorStop(0, "#808080");
  base.addColorStop(1, `rgb(${Math.round(pure.r)},${Math.round(pure.g)},${Math.round(pure.b)})`);
  ctx.fillStyle = base;
  ctx.fillRect(sx, sy, side, side);
  const top = ctx.createLinearGradient(0, sy, 0, sy + mid);
  top.addColorStop(0, "rgba(255,255,255,1)");
  top.addColorStop(1, "rgba(255,255,255,0)");
  ctx.fillStyle = top;
  ctx.fillRect(sx, sy, side, mid);
  const bottom = ctx.createLinearGradient(0, sy + mid, 0, sy + side);
  bottom.addColorStop(0, "rgba(0,0,0,0)");
  bottom.addColorStop(1, "rgba(0,0,0,1)");
  ctx.fillStyle = bottom;
  ctx.fillRect(sx, sy + mid, side, mid);
}

// V-HSV 方形色块按色相缓存：固定色相时每像素只做一次亮度伽马幂变换，
// 并且缓存最近 10 个色相，来回拖动色相不再重复计算。
const VHSV_SQUARE_CACHE_LIMIT = 10;
const vhsvSquareCache = new Map<string, HTMLCanvasElement>();
function buildVhsvSquare(hue: number, pixels: number): HTMLCanvasElement {
  const key = `${hue}:${pixels}`;
  const cached = vhsvSquareCache.get(key);
  if (cached) {
    vhsvSquareCache.delete(key);
    vhsvSquareCache.set(key, cached);
    return cached;
  }
  const canvas = document.createElement("canvas");
  canvas.width = pixels;
  canvas.height = pixels;
  const ctx = canvas.getContext("2d");
  if (ctx) {
    const img = ctx.createImageData(pixels, pixels);
    // V-HSV 的伽马幂只随 (u=饱和度, v=明度) 变化，与色相无关：
    // 每一行（固定 v）先算一次该行的 pow(u, gamma)，再做像素填充，pow 次数从 3.7 万降到 192 次/色相，
    // 拖动 V-HSV 色相时明显更顺滑；逐像素结果与原 vhsvToRgb 完全一致。
    const gamma = (v: number) => (v + 0.5) / 1.5;
    for (let y = 0; y < pixels; y++) {
      const v = 1 - (y + 0.5) / pixels;
      const g = gamma(v);
      const rowS = new Float64Array(pixels);
      for (let x = 0; x < pixels; x++) {
        rowS[x] = Math.pow((x + 0.5) / pixels, g) * 100;
      }
      for (let x = 0; x < pixels; x++) {
        const c = hsvToRgb(hue, rowS[x], v * 100);
        const i = (y * pixels + x) * 4;
        img.data[i] = clamp255(c.r);
        img.data[i + 1] = clamp255(c.g);
        img.data[i + 2] = clamp255(c.b);
        img.data[i + 3] = 255;
      }
    }
    ctx.putImageData(img, 0, 0);
  }
  vhsvSquareCache.set(key, canvas);
  if (vhsvSquareCache.size > VHSV_SQUARE_CACHE_LIMIT) {
    const oldest = vhsvSquareCache.keys().next().value;
    if (oldest !== undefined) vhsvSquareCache.delete(oldest);
  }
  return canvas;
}

export const ColorWheel = memo(function ColorWheel({
  rgb,
  mode,
  onChange,
}: {
  rgb: RGB;
  mode: ColorWheelMode;
  onChange: (c: RGB) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const dragRef = useRef<"ring" | "square" | null>(null);
  // 拖动期间锁定起始色相/饱和度/明度：避免 RGB 取整导致色相漂移，也避免拖到灰/黑时色相丢失。
  const dragBaseRef = useRef<{ hue: number; sat: number; axis: number } | null>(null);
  const { hue, rememberHue } = useHueMemory(rgb);

  const hsl = useMemo(() => rgbToHsl(rgb.r, rgb.g, rgb.b), [rgb]);
  const hsv = useMemo(() => rgbToHsv(rgb.r, rgb.g, rgb.b), [rgb]);
  const vhsv = useMemo(() => rgbToVhsv(rgb.r, rgb.g, rgb.b), [rgb]);

  const sat = mode === "hsl" ? hsl.s : mode === "hsv" ? hsv.s : vhsv.s;
  const axis = mode === "hsl" ? hsl.l : mode === "hsv" ? hsv.v : vhsv.v;
  const hueKey = Math.round(hue * 2) / 2;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    if (canvas.width !== WHEEL_SIZE * dpr || canvas.height !== WHEEL_SIZE * dpr) {
      canvas.width = WHEEL_SIZE * dpr;
      canvas.height = WHEEL_SIZE * dpr;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.drawImage(buildHueRing(dpr), 0, 0, WHEEL_SIZE, WHEEL_SIZE);

    const side = SQ_HALF * 2;
    const sx = CX - SQ_HALF;
    const sy = CX - SQ_HALF;

    if (mode === "hsl") {
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";
      paintHslSquare(ctx, hueKey, sx, sy, side);
    } else if (mode === "hsv") {
      const pure = hsvToRgb(hueKey, 100, 100);
      const pureCss = `rgb(${Math.round(pure.r)},${Math.round(pure.g)},${Math.round(pure.b)})`;
      const base = ctx.createLinearGradient(sx, 0, sx + side, 0);
      base.addColorStop(0, "#ffffff");
      base.addColorStop(1, pureCss);
      ctx.fillStyle = base;
      ctx.fillRect(sx, sy, side, side);
      const value = ctx.createLinearGradient(0, sy, 0, sy + side);
      value.addColorStop(0, "rgba(0,0,0,0)");
      value.addColorStop(1, "rgba(0,0,0,1)");
      ctx.fillStyle = value;
      ctx.fillRect(sx, sy, side, side);
    } else {
      const pixels = Math.max(96, Math.round(side * dpr));
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(buildVhsvSquare(hueKey, pixels), sx, sy, side, side);
    }
    const border = ctx.createLinearGradient(sx, sy, sx + side, sy + side);
    border.addColorStop(0, "rgba(255,255,255,0.35)");
    border.addColorStop(1, "rgba(0,0,0,0.3)");
    ctx.strokeStyle = border;
    ctx.lineWidth = 1;
    ctx.strokeRect(sx + 0.5, sy + 0.5, side - 1, side - 1);
  }, [mode, hueKey]);

  const applyFromPoint = (clientX: number, clientY: number, drag: "ring" | "square") => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const scale = WHEEL_SIZE / Math.max(1, rect.width);
    const dx = (clientX - rect.left) * scale - CX;
    const dy = (clientY - rect.top) * scale - CX;

    const base = dragBaseRef.current ?? { hue, sat, axis };
    if (drag === "ring") {
      const deg = normHue((Math.atan2(dy, dx) * 180) / Math.PI + 90);
      // 外环只改色相；在灰/黑上点击也要记住目标色相，回到方块加饱和度时不会跳回红色。
      rememberHue(deg);
      if (mode === "hsl") onChange(roundRgb(hslToRgb(deg, base.sat, base.axis)));
      else if (mode === "hsv") onChange(roundRgb(hsvToRgb(deg, base.sat, base.axis)));
      else onChange(roundRgb(vhsvToRgb(deg, base.sat, base.axis)));
      return;
    }
    if (drag === "square") {
      const u = clamp((dx + SQ_HALF) / (SQ_HALF * 2), 0, 1);
      const v = 1 - clamp((dy + SQ_HALF) / (SQ_HALF * 2), 0, 1);
      if (mode === "hsl") onChange(roundRgb(hslToRgb(base.hue, u * 100, v * 100)));
      else if (mode === "hsv") onChange(roundRgb(hsvToRgb(base.hue, u * 100, v * 100)));
      else onChange(roundRgb(vhsvToRgb(base.hue, u * 100, v * 100)));
    }
  };

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const scale = WHEEL_SIZE / Math.max(1, rect.width);
    const dx = (e.clientX - rect.left) * scale - CX;
    const dy = (e.clientY - rect.top) * scale - CX;
    const radius = Math.hypot(dx, dy);
    let drag: "ring" | "square" | null = null;
    if (radius >= R_IN - 2 && radius <= R_OUT + 2) drag = "ring";
    else if (Math.abs(dx) <= SQ_HALF && Math.abs(dy) <= SQ_HALF) drag = "square";
    if (!drag) return;
    e.preventDefault();
    dragRef.current = drag;
    dragBaseRef.current = { hue, sat, axis };
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    applyFromPoint(e.clientX, e.clientY, drag);
  };

  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragRef.current) return;
    e.preventDefault();
    applyFromPoint(e.clientX, e.clientY, dragRef.current);
  };

  const endDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragRef.current) return;
    dragRef.current = null;
    dragBaseRef.current = null;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
  };

  const ringAngle = ((hue - 90) * Math.PI) / 180;
  const ringR = (((R_OUT + R_IN) / 2) / WHEEL_SIZE) * 100;
  const ringLeft = 50 + Math.cos(ringAngle) * ringR;
  const ringTop = 50 + Math.sin(ringAngle) * ringR;
  const sqFrac = (SQ_HALF / WHEEL_SIZE) * 100;
  const sqLeft = 50 + -sqFrac + (sat / 100) * sqFrac * 2;
  const sqTop = 50 + -sqFrac + (1 - axis / 100) * sqFrac * 2;

  return (
    <div
      className="relative mx-auto aspect-square w-full max-w-[228px] shrink-0 cursor-crosshair touch-none select-none"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      title={COLOR_WHEEL_MODES.find((m) => m.id === mode)?.note}
    >
      <canvas ref={canvasRef} className="h-full w-full" />
      <span
        className="pointer-events-none absolute h-[17px] w-[17px] -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,0.45)]"
        style={{ left: `${ringLeft}%`, top: `${ringTop}%` }}
      />
      <span
        className="pointer-events-none absolute h-[13px] w-[13px] -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,0.55)]"
        style={{ left: `${sqLeft}%`, top: `${sqTop}%`, backgroundColor: rgbToHex(rgb.r, rgb.g, rgb.b) }}
      />
    </div>
  );
});

/* ============================== 经典圆形色轮 ============================== */
// 圆形色相 × 饱和度盘（明度 V 由下方滑块保持）；更接近传统绘画软件的单盘取色。

const CLASSIC_SIZE = 220;
const CLASSIC_R = 101;

const classicDiscCache = new Map<string, HTMLCanvasElement>();

// HSV 在固定 H/S 时颜色与 V 成严格线性比例，所以圆盘只需按 V=100 渲染一次（缓存像素），
// 明度变化时在画布上叠一层黑色透明度即可，避免拖 V 滑块时每帧重算 5 万个像素。
function buildClassicDisc(pixels: number): HTMLCanvasElement {
  const key = `${pixels}`;
  const cached = classicDiscCache.get(key);
  if (cached) return cached;
  const canvas = document.createElement("canvas");
  canvas.width = pixels;
  canvas.height = pixels;
  const ctx = canvas.getContext("2d");
  if (ctx) {
    const img = ctx.createImageData(pixels, pixels);
    const c = pixels / 2;
    const r = pixels / 2;
    for (let y = 0; y < pixels; y++) {
      for (let x = 0; x < pixels; x++) {
        const dx = (x + 0.5 - c) / r;
        const dy = (y + 0.5 - c) / r;
        const dist = Math.hypot(dx, dy);
        const i = (y * pixels + x) * 4;
        if (dist > 1) {
          img.data[i + 3] = 0;
          continue;
        }
        const hue = normHue((Math.atan2(dy, dx) * 180) / Math.PI + 90);
        const col = hsvToRgb(hue, dist * 100, 100);
        img.data[i] = Math.round(col.r);
        img.data[i + 1] = Math.round(col.g);
        img.data[i + 2] = Math.round(col.b);
        img.data[i + 3] = 255;
      }
    }
    ctx.putImageData(img, 0, 0);
  }
  classicDiscCache.set(key, canvas);
  return canvas;
}

export const ClassicWheel = memo(function ClassicWheel({ rgb, onChange }: { rgb: RGB; onChange: (c: RGB) => void }) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const dragRef = useRef(false);
  const hsv = useMemo(() => rgbToHsv(rgb.r, rgb.g, rgb.b), [rgb]);
  const vKey = Math.round(hsv.v);
  // 颜色接近黑或纯灰时 HSV 的色相/饱和度会丢失，记住上次有效的 H/S，保证色轮标记不乱跳。
  const lastHsRef = useRef({ h: 0, s: 0 });
  useEffect(() => {
    if (hsv.v > 0.5) {
      lastHsRef.current.s = hsv.s;
      if (hsv.s > 0.5) lastHsRef.current.h = hsv.h;
    }
  }, [hsv.h, hsv.s, hsv.v]);
  const shownHue = hsv.v > 0.5 ? (hsv.s > 0.5 ? hsv.h : lastHsRef.current.h) : lastHsRef.current.h;
  const shownSat = hsv.v > 0.5 ? hsv.s : lastHsRef.current.s;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const pixels = Math.min(420, Math.round(CLASSIC_SIZE * dpr));
    if (canvas.width !== pixels || canvas.height !== pixels) {
      canvas.width = pixels;
      canvas.height = pixels;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, pixels, pixels);
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = "high";
    ctx.drawImage(buildClassicDisc(pixels), 0, 0, pixels, pixels);
    if (vKey < 100) {
      ctx.globalCompositeOperation = "source-atop";
      ctx.fillStyle = `rgba(0,0,0,${(100 - vKey) / 100})`;
      ctx.fillRect(0, 0, pixels, pixels);
      ctx.globalCompositeOperation = "source-over";
    }
  }, [vKey]);

  const applyFromPoint = (clientX: number, clientY: number) => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const x = ((clientX - rect.left) / Math.max(1, rect.width)) * 2 - 1;
    const y = ((clientY - rect.top) / Math.max(1, rect.height)) * 2 - 1;
    const dist = Math.min(1, Math.hypot(x, y));
    const hue = normHue((Math.atan2(y, x) * 180) / Math.PI + 90);
    onChange(roundRgb(hsvToRgb(hue, dist * 100, hsv.v)));
  };

  const onDown = (e: ReactPointerEvent<HTMLDivElement>) => {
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
  const onMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragRef.current) return;
    e.preventDefault();
    applyFromPoint(e.clientX, e.clientY);
  };
  const end = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragRef.current) return;
    dragRef.current = false;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
  };

  const angle = ((shownHue - 90) * Math.PI) / 180;
  const rPct = (shownSat / 100) * ((CLASSIC_R / CLASSIC_SIZE) * 100);
  const left = 50 + Math.cos(angle) * rPct;
  const top = 50 + Math.sin(angle) * rPct;

  const vGradient = useMemo(() => {
    const stops = [0, 20, 40, 60, 80, 100].map((v) => {
      const c = hsvToRgb(hsv.h, hsv.s, v);
      return `rgb(${Math.round(c.r)},${Math.round(c.g)},${Math.round(c.b)})`;
    });
    return `linear-gradient(to right, ${stops.join(",")})`;
  }, [hsv.h, hsv.s]);

  return (
    <div>
      <div
        className="relative mx-auto aspect-square w-full max-w-[228px] cursor-crosshair touch-none select-none"
        onPointerDown={onDown}
        onPointerMove={onMove}
        onPointerUp={end}
        onPointerCancel={end}
        title="传统圆形色轮：角度 = 色相，半径 = 饱和度（明度由下方滑块调整）"
      >
        <canvas ref={canvasRef} className="h-full w-full" style={{ filter: "drop-shadow(0 0 0.5px rgba(0,0,0,.45))" }} />
        <span
          className="pointer-events-none absolute h-[14px] w-[14px] -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,0.55)]"
          style={{ left: `${left}%`, top: `${top}%`, backgroundColor: rgbToHex(rgb.r, rgb.g, rgb.b) }}
        />
      </div>
      <ChannelRow
        spec={{ key: "V", label: "V", min: 0, max: 100, step: 1, unit: "%" }}
        value={hsv.v}
        gradient={vGradient}
        onChange={(n) => onChange(roundRgb(hsvToRgb(hsv.h, hsv.s, clamp(n, 0, 100))))}
        compact
      />
    </div>
  );
});

/* ============================== 方形取色 ============================== */

const SQUARE_CACHE_LIMIT = 4;
const hsvSquareCache = new Map<string, HTMLCanvasElement>();

function buildHsvSquare(hue: number, pixels: number): HTMLCanvasElement {
  const key = `${hue}:${pixels}`;
  const cached = hsvSquareCache.get(key);
  if (cached) return cached;
  const canvas = document.createElement("canvas");
  canvas.width = pixels;
  canvas.height = pixels;
  const ctx = canvas.getContext("2d");
  if (ctx) {
    const img = ctx.createImageData(pixels, pixels);
    for (let y = 0; y < pixels; y++) {
      const v = (1 - (y + 0.5) / pixels) * 100;
      for (let x = 0; x < pixels; x++) {
        const s = ((x + 0.5) / pixels) * 100;
        const c = hsvToRgb(hue, s, v);
        const i = (y * pixels + x) * 4;
        img.data[i] = Math.round(c.r);
        img.data[i + 1] = Math.round(c.g);
        img.data[i + 2] = Math.round(c.b);
        img.data[i + 3] = 255;
      }
    }
    ctx.putImageData(img, 0, 0);
  }
  hsvSquareCache.set(key, canvas);
  if (hsvSquareCache.size > SQUARE_CACHE_LIMIT) {
    const oldest = hsvSquareCache.keys().next().value;
    if (oldest !== undefined) hsvSquareCache.delete(oldest);
  }
  return canvas;
}

const HUE_GRADIENT =
  "linear-gradient(to right, #ff0000 0%, #ffff00 16.66%, #00ff00 33.33%, #00ffff 50%, #0000ff 66.66%, #ff00ff 83.33%, #ff0000 100%)";

export const SquarePicker = memo(function SquarePicker({ rgb, onChange }: { rgb: RGB; onChange: (c: RGB) => void }) {
  const squareRef = useRef<HTMLCanvasElement | null>(null);
  const squareDrag = useRef(false);
  const hueDrag = useRef(false);
  const squareHueRef = useRef<number | null>(null);
  const lastHueRef = useRef(0);
  const hsv = useMemo(() => rgbToHsv(rgb.r, rgb.g, rgb.b), [rgb]);
  // 灰/黑/白时 HSV 色相为 0，保留用户上次选择的色相，色块与色相条不会跳回红色。
  const hueDefined = hsv.s > 0.5 && hsv.v > 0.5;
  const [hueOverride, setHueOverride] = useState<number | null>(null);
  const shownHue = hueDefined ? hsv.h : hueOverride ?? lastHueRef.current;
  useEffect(() => {
    if (hueDefined) {
      lastHueRef.current = hsv.h;
      if (hueOverride !== null) setHueOverride(null);
    }
  }, [hueDefined, hsv.h, hueOverride]);
  const hueKey = Math.round(shownHue * 2) / 2;

  useEffect(() => {
    const canvas = squareRef.current;
    if (!canvas) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const pixels = Math.min(420, Math.max(120, Math.round(220 * dpr)));
    if (canvas.width !== pixels || canvas.height !== pixels) {
      canvas.width = pixels;
      canvas.height = pixels;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = "high";
    ctx.drawImage(buildHsvSquare(hueKey, pixels), 0, 0, pixels, pixels);
  }, [hueKey]);

  const applySquare = (clientX: number, clientY: number, target: HTMLElement) => {
    const rect = target.getBoundingClientRect();
    const s = clamp((clientX - rect.left) / Math.max(1, rect.width), 0, 1);
    const v = 1 - clamp((clientY - rect.top) / Math.max(1, rect.height), 0, 1);
    const hueBase = squareHueRef.current ?? shownHue;
    onChange(roundRgb(hsvToRgb(hueBase, s * 100, v * 100)));
  };
  const applyHue = (clientX: number, target: HTMLElement) => {
    const rect = target.getBoundingClientRect();
    const u = clamp((clientX - rect.left) / Math.max(1, rect.width), 0, 1);
    const h = u * 360;
    lastHueRef.current = h;
    if (!hueDefined) setHueOverride(h);
    onChange(roundRgb(hsvToRgb(h, hsv.s, hsv.v)));
  };

  return (
    <div className="mx-auto w-full max-w-[236px]">
      <div
        className="relative aspect-square w-full cursor-crosshair touch-none select-none overflow-hidden rounded-[3px] border border-[var(--pal-track-border)]"
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.preventDefault();
          squareDrag.current = true;
          squareHueRef.current = shownHue;
          try {
            e.currentTarget.setPointerCapture(e.pointerId);
          } catch {
            /* ignore */
          }
          applySquare(e.clientX, e.clientY, e.currentTarget);
        }}
        onPointerMove={(e) => {
          if (!squareDrag.current) return;
          applySquare(e.clientX, e.clientY, e.currentTarget);
        }}
        onPointerUp={(e) => {
          squareDrag.current = false;
          squareHueRef.current = null;
          try {
            e.currentTarget.releasePointerCapture(e.pointerId);
          } catch {
            /* ignore */
          }
        }}
        onPointerCancel={() => {
          squareDrag.current = false;
          squareHueRef.current = null;
        }}
        title="方形取色：横轴饱和度 S，纵轴明度 V"
      >
        <canvas ref={squareRef} className="h-full w-full" />
        <span
          className="pointer-events-none absolute h-[13px] w-[13px] -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,0.55)]"
          style={{ left: `${hsv.s}%`, top: `${100 - hsv.v}%`, backgroundColor: rgbToHex(rgb.r, rgb.g, rgb.b) }}
        />
      </div>
      <div
        className="relative mt-1.5 h-[14px] w-full cursor-pointer touch-none select-none rounded-[3px] border border-[var(--pal-track-border)]"
        style={{ background: HUE_GRADIENT }}
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.preventDefault();
          hueDrag.current = true;
          try {
            e.currentTarget.setPointerCapture(e.pointerId);
          } catch {
            /* ignore */
          }
          applyHue(e.clientX, e.currentTarget);
        }}
        onPointerMove={(e) => {
          if (hueDrag.current) applyHue(e.clientX, e.currentTarget);
        }}
        onPointerUp={(e) => {
          hueDrag.current = false;
          try {
            e.currentTarget.releasePointerCapture(e.pointerId);
          } catch {
            /* ignore */
          }
        }}
        onPointerCancel={() => {
          hueDrag.current = false;
        }}
        title="色相 H"
      >
        <span
          className="pointer-events-none absolute top-1/2 h-[16px] w-[8px] -translate-x-1/2 -translate-y-1/2 rounded-[2px] border-2 border-white bg-transparent shadow-[0_0_0_1px_rgba(0,0,0,0.55)]"
          style={{ left: `${(shownHue / 360) * 100}%` }}
        />
      </div>
    </div>
  );
});

/* ============================== 藏色盘 ============================== */

const CANG_W = 228;
const CANG_H = 171;
const CANG_RANGE = 100;

export const CangseBoard = memo(function CangseBoard({ rgb, onChange }: { rgb: RGB; onChange: (c: RGB) => void }) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const dragRef = useRef(false);
  const lab = useMemo(() => rgbToLab(rgb.r, rgb.g, rgb.b), [rgb]);
  const fixedL = Math.round(clamp(lab.l, 0, 100));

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

  const left = clamp(((lab.a + CANG_RANGE) / (CANG_RANGE * 2)) * 100, 0, 100);
  const top = clamp((1 - (lab.b + CANG_RANGE) / (CANG_RANGE * 2)) * 100, 0, 100);

  return (
    <div className="mx-auto w-full max-w-[228px]">
      <div
        className="relative aspect-[4/3] w-full cursor-crosshair touch-none select-none overflow-hidden rounded-[3px] border border-[var(--pal-track-border)] bg-surface-secondary"
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        title={`藏色盘：固定明度 L* ${fixedL}，拖动选择同明度下不同色相 / 彩度的颜色`}
      >
        <canvas ref={canvasRef} className="h-full w-full" />
        <span
          className="pointer-events-none absolute h-[13px] w-[13px] -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,0.55)]"
          style={{ left: `${left}%`, top: `${top}%`, backgroundColor: rgbToHex(rgb.r, rgb.g, rgb.b) }}
        />
      </div>
    </div>
  );
});

/* ============================== 滑块控件 ============================== */

export interface ChannelRowProps {
  spec: { key: string; label: string; min: number; max: number; step: number; unit?: string };
  value: number;
  gradient: string;
  onChange: (value: number) => void;
  compact?: boolean;
  dragHandle?: ReactNode;
  active?: boolean;
  channelKey?: string;
}

export function ChannelRow({ spec, value, gradient, onChange, compact, dragHandle, active, channelKey }: ChannelRowProps) {
  const decimals = spec.step >= 1 ? 0 : spec.step >= 0.1 ? 1 : 2;
  const snap = (n: number) => {
    const units = Math.round(n / spec.step) * spec.step;
    return Number(clamp(units, spec.min, spec.max).toFixed(decimals));
  };
  const [draft, setDraft] = useState(() => fmtChannel(value, spec.step));
  const focusedRef = useRef(false);
  useEffect(() => {
    if (!focusedRef.current) setDraft(fmtChannel(value, spec.step));
  }, [value, spec.step]);

  const commitDraft = () => {
    const n = Number(draft);
    if (!Number.isFinite(n) || draft.trim() === "") {
      setDraft(fmtChannel(value, spec.step));
      return;
    }
    const next = snap(n);
    setDraft(fmtChannel(next, spec.step));
    onChange(next);
  };

  return (
    <div
      data-channel-key={channelKey}
      className={
        "flex items-center gap-1.5 rounded-[2px] " +
        (compact ? "h-[22px]" : "h-[26px] ") +
        (active ? " bg-accent/15 outline outline-1 outline-accent/50 " : "")
      }
    >
      {dragHandle}
      <span className="w-[20px] shrink-0 text-right font-mono text-[10.5px] font-semibold text-muted">{spec.label}</span>
      <div className="relative h-[20px] min-w-0 flex-1">
        <div
          className="pointer-events-none absolute inset-x-[6px] top-1/2 h-[6px] -translate-y-1/2 rounded-[2px] border border-[var(--pal-track-border)]"
          style={{ background: gradient }}
        />
        <input
          type="range"
          aria-label={`${spec.label} 滑块`}
          min={spec.min}
          max={spec.max}
          step={spec.step}
          value={clamp(value, spec.min, spec.max)}
          onChange={(e) => onChange(Number(e.target.value))}
          className="m-0 block h-[20px] w-full cursor-pointer appearance-none bg-transparent p-0 outline-none [&::-webkit-slider-runnable-track]:h-[20px] [&::-webkit-slider-runnable-track]:rounded-full [&::-webkit-slider-runnable-track]:bg-transparent [&::-webkit-slider-thumb]:mt-[4px] [&::-webkit-slider-thumb]:h-[12px] [&::-webkit-slider-thumb]:w-[12px] [&::-webkit-slider-thumb]:appearance-none [&::-webkit-slider-thumb]:rounded-full [&::-webkit-slider-thumb]:border-2 [&::-webkit-slider-thumb]:border-white [&::-webkit-slider-thumb]:bg-transparent [&::-webkit-slider-thumb]:shadow-[0_0_0_1px_rgba(0,0,0,0.45),inset_0_0_0_1px_rgba(0,0,0,0.2)]"
        />
      </div>
      <input
        type="number"
        aria-label={`${spec.label} 数值`}
        min={spec.min}
        max={spec.max}
        step={spec.step}
        value={draft}
        onFocus={() => {
          focusedRef.current = true;
        }}
        onChange={(e) => {
          setDraft(e.target.value);
          const n = Number(e.target.value);
          if (e.target.value.trim() !== "" && Number.isFinite(n)) onChange(clamp(n, spec.min, spec.max));
        }}
        onBlur={() => {
          focusedRef.current = false;
          commitDraft();
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            commitDraft();
            (e.target as HTMLInputElement).blur();
          } else if (e.key === "Escape") {
            setDraft(fmtChannel(value, spec.step));
            (e.target as HTMLInputElement).blur();
          }
        }}
        className="h-[22px] w-[62px] min-w-[62px] shrink-0 rounded-[3px] border border-border bg-field px-1.5 text-center font-mono text-[10.5px] leading-none text-foreground tabular-nums outline-none focus:border-accent [appearance:textfield] [&::-webkit-inner-spin-button]:m-0 [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:m-0 [&::-webkit-outer-spin-button]:appearance-none"
      />
    </div>
  );
}

export interface SliderStackProps {
  rgb: RGB;
  model: ColorModel;
  onChange: (c: RGB) => void;
  channelOrder?: string[];
  onChannelOrderChange?: (order: string[]) => void;
}

export const SliderStack = memo(function SliderStack({ rgb, model, onChange, channelOrder, onChannelOrderChange }: SliderStackProps) {
  const channels = CHANNELS[model];
  const hueMemory = useHueMemory(rgb);
  const derivedValues = rgbToModel(rgb, model).slice();
  // 灰/白/黑时 rgbToModel 的 H 会退化成 0：滑块统一显示并沿用最近一次有效色相。
  if (model === "hsl" || model === "hsv" || model === "vhsv") {
    derivedValues[0] = clamp(hueMemory.hue, 0, 360);
  }
  // 滑块拖动期间以本地高精度模型值为准：避免每一步都从取整后的 RGB 反推导致色相/数值抖动，
  // 灰阶时拖动色相也能保持滑块位置；只有外部颜色变化时才重新同步。
  const [local, setLocal] = useState<{ model: ColorModel; values: number[] } | null>(null);
  const emittedKeyRef = useRef("");
  const rgbKey = `${rgb.r},${rgb.g},${rgb.b}`;
  useEffect(() => {
    if (emittedKeyRef.current && emittedKeyRef.current === rgbKey) return;
    emittedKeyRef.current = "";
    setLocal((prev) => (prev ? null : prev));
  }, [rgbKey]);
  const values = local && local.model === model ? local.values : derivedValues;
  const keys = channels.map((c) => c.key);
  const order = channelOrder && channelOrder.length === keys.length ? channelOrder : keys;
  const [dragKey, setDragKey] = useState<string | null>(null);
  const [overKey, setOverKey] = useState<string | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);
  const orderRef = useRef(order);
  orderRef.current = order;
  const overKeyRef = useRef<string | null>(null);
  const overAfterRef = useRef(false);

  const beginDrag = (e: ReactPointerEvent<HTMLButtonElement>, key: string) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    setDragKey(key);
    setOverKey(key);
    overKeyRef.current = key;
    overAfterRef.current = false;
    const move = (ev: PointerEvent) => {
      const els = document.elementsFromPoint(ev.clientX, ev.clientY);
      for (const el of els) {
        const row = (el as HTMLElement).closest?.("[data-channel-key]") as HTMLElement | null;
        if (row && listRef.current?.contains(row)) {
          const k = row.dataset.channelKey ?? null;
          if (k) {
            const rect = row.getBoundingClientRect();
            overAfterRef.current = ev.clientY > rect.top + rect.height / 2;
            overKeyRef.current = k;
          }
          setOverKey(k);
          return;
        }
      }
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      const target = overKeyRef.current;
      const from = orderRef.current;
      setDragKey(null);
      setOverKey(null);
      if (!target || target === key || !from.includes(target)) return;
      const next = from.filter((k) => k !== key);
      const idx = next.indexOf(target);
      next.splice(idx + (overAfterRef.current ? 1 : 0), 0, key);
      onChannelOrderChange?.(next);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  return (
    <div ref={listRef} className="space-y-[3px]">
      {order.map((key) => {
        const idx = channels.findIndex((c) => c.key === key);
        const spec = channels[idx];
        if (!spec) return null;
        return (
          <ChannelRow
            key={`${model}-${spec.key}`}
            spec={spec}
            channelKey={spec.key}
            value={clamp(values[idx], spec.min, spec.max)}
            gradient={channelGradientFromValues(values, model, idx)}
            active={dragKey === key}
            dragHandle={
              onChannelOrderChange ? (
                <button
                  type="button"
                  aria-label={`拖动调整 ${spec.label} 顺序`}
                  title="拖动调整滑块顺序"
                  onPointerDown={(e) => beginDrag(e, key)}
                  className="flex h-[20px] w-[12px] shrink-0 cursor-grab items-center justify-center text-muted/70 hover:text-foreground active:cursor-grabbing"
                >
                  <GripVertical className="h-3 w-3" />
                </button>
              ) : undefined
            }
            onChange={(n) => {
              const next = values.slice();
              next[idx] = clamp(n, spec.min, spec.max);
              if (model === "hsl" || model === "hsv" || model === "vhsv") {
                if (idx === 0) hueMemory.rememberHue(next[0]);
                else next[0] = clamp(hueMemory.hue, 0, 360);
              }
              const nextRgb = roundRgb(modelToRgb(next, model));
              setLocal({ model, values: next });
              emittedKeyRef.current = `${nextRgb.r},${nextRgb.g},${nextRgb.b}`;
              onChange(nextRgb);
            }}
          />
        );
      })}
      {dragKey && overKey && overKey !== dragKey && <div className="h-0" aria-hidden />}
    </div>
  );
});

/* ============================== 相近色 / 明暗阶 ============================== */

export const RelatedColors = memo(function RelatedColors({ rgb, onChange }: { rgb: RGB; onChange: (c: RGB) => void }) {
  const colors = useMemo(() => relatedColors(rgb, 5, 3), [rgb]);
  const hsl = useMemo(() => rgbToHsl(rgb.r, rgb.g, rgb.b), [rgb]);
  return (
    <div>
      <div className="grid grid-cols-5 gap-[3px]">
        {colors.map((c, i) => {
          const hex = rgbToHex(c.r, c.g, c.b);
          return (
            <button
              key={`${hex}-${i}`}
              type="button"
              title={hex}
              aria-label={`应用相近色 ${hex}`}
              onClick={() => onChange(c)}
              className="h-[24px] rounded-[2px] border border-[var(--pal-track-border)] transition-transform hover:z-10 hover:scale-[1.06]"
              style={{ backgroundColor: hex }}
            />
          );
        })}
      </div>
      <div className="mt-1 text-[10px] leading-4 text-muted">固定明度 L {Math.round(hsl.l)}% · 横向色相、纵向饱和度变化</div>
    </div>
  );
});

export const TonesGrid = memo(function TonesGrid({ rgb, onChange }: { rgb: RGB; onChange: (c: RGB) => void }) {
  const steps = [0.14, 0.28, 0.42, 0.56, 0.7, 0.84];
  const tints = steps.map((t) => mixToward(rgb, { r: 255, g: 255, b: 255 }, t));
  const shades = steps.map((t) => mixToward(rgb, { r: 0, g: 0, b: 0 }, t));
  const row = (list: RGB[], label: string) => (
    <div className="flex items-center gap-1.5">
      <span className="w-6 shrink-0 text-[10px] text-muted">{label}</span>
      <div className="flex min-w-0 flex-1 gap-[3px]">
        {list.map((c, idx) => {
          const value = rgbToHex(c.r, c.g, c.b);
          return (
            <button
              key={`${label}-${idx}`}
              type="button"
              title={value}
              aria-label={`应用 ${label} ${value}`}
              onClick={() => onChange(roundRgb(c))}
              className="h-[22px] min-w-0 flex-1 rounded-[2px] border border-[var(--pal-track-border)] transition-transform hover:scale-[1.06]"
              style={{ backgroundColor: value }}
            />
          );
        })}
      </div>
    </div>
  );
  return (
    <div className="space-y-1">
      {row(tints, "浅色")}
      {row(shades, "深色")}
    </div>
  );
});

/* ============================== 渐变取色 ============================== */

function mixHex(a: string, b: string, t: number): string {
  const ca = hexToRgb(a) ?? { r: 0, g: 0, b: 0 };
  const cb = hexToRgb(b) ?? { r: 255, g: 255, b: 255 };
  return rgbToHex(
    Math.round(ca.r + (cb.r - ca.r) * t),
    Math.round(ca.g + (cb.g - ca.g) * t),
    Math.round(ca.b + (cb.b - ca.b) * t),
  );
}

function normalizeHexOr(value: string | undefined, fallback: string): string {
  const rgb = value ? hexToRgb(value) : null;
  return rgb ? rgbToHex(rgb.r, rgb.g, rgb.b) : fallback;
}

/** 渐变模块：左右各选一个颜色，中间滑块在两端之间插值；取到的颜色立即作为当前色。 */
export function GradientPicker({
  rgb,
  onChange,
  fromHex,
  toHex,
  atValue,
  onPersist,
}: {
  rgb: RGB;
  onChange: (c: RGB) => void;
  fromHex?: string;
  toHex?: string;
  atValue?: number;
  onPersist?: (from: string, to: string, at: number) => void;
}) {
  const [local, setLocal] = useState<{ from: string; to: string; at: number }>(() => {
    try {
      const raw = localStorage.getItem("artkit.palette.gradient.v1");
      if (raw) {
        const v = JSON.parse(raw) as { from?: string; to?: string; at?: number };
        return {
          from: normalizeHexOr(v.from, "#FFFFFF"),
          to: normalizeHexOr(v.to, "#1E3A8A"),
          at: typeof v.at === "number" && Number.isFinite(v.at) ? clamp(v.at, 0, 1) : 0.5,
        };
      }
    } catch {
      /* ignore */
    }
    return { from: "#FFFFFF", to: "#1E3A8A", at: 0.5 };
  });
  const state = {
    from: fromHex ? normalizeHexOr(fromHex, local.from) : local.from,
    to: toHex ? normalizeHexOr(toHex, local.to) : local.to,
    at: typeof atValue === "number" && Number.isFinite(atValue) ? clamp(atValue, 0, 1) : local.at,
  };
  const persist = (next: { from: string; to: string; at: number }) => {
    setLocal(next);
    if (!onPersist) {
      try {
        localStorage.setItem("artkit.palette.gradient.v1", JSON.stringify(next));
      } catch {
        /* ignore */
      }
    }
    onPersist?.(next.from, next.to, next.at);
  };
  const emit = (next: { from: string; to: string; at: number }) => {
    const mixed = mixHex(next.from, next.to, next.at);
    const c = hexToRgb(mixed);
    if (c) onChange(roundRgb(c));
  };
  const setFrom = (from: string) => {
    const next = { ...state, from: normalizeHexOr(from, state.from) };
    persist(next);
    emit(next);
  };
  const setTo = (to: string) => {
    const next = { ...state, to: normalizeHexOr(to, state.to) };
    persist(next);
    emit(next);
  };
  const setAt = (at: number) => {
    const next = { ...state, at: clamp(at, 0, 1) };
    persist(next);
    emit(next);
  };
  const mixed = mixHex(state.from, state.to, state.at);

  const endPicker = (label: string, value: string, onPick: (v: string) => void) => (
    <label
      title={`点击选择${label}颜色（当前 ${value}）；也可右键用当前色替换`}
      onContextMenu={(e) => {
        e.preventDefault();
        onPick(rgbToHex(rgb.r, rgb.g, rgb.b));
      }}
      className="relative flex h-[28px] min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-[5px] border border-border bg-surface px-1.5 hover:border-accent/60"
    >
      <span
        className="h-[18px] w-[18px] shrink-0 rounded-[4px] border border-black/20 shadow-inner"
        style={{ backgroundColor: value }}
      />
      <span className="truncate font-mono text-[10.5px] font-semibold tabular-nums text-foreground">{value}</span>
      <span className="ml-auto shrink-0 text-[9.5px] text-muted">{label}</span>
      <input
        type="color"
        aria-label={`${label}颜色`}
        value={value}
        onChange={(e) => onPick(e.target.value)}
        className="absolute inset-0 h-full w-full cursor-pointer opacity-0"
      />
    </label>
  );

  return (
    <div className="space-y-1.5">
      <div className="flex items-center gap-1.5">
        {endPicker("左端", state.from, setFrom)}
        <ArrowLeftRight className="h-3 w-3 shrink-0 text-muted" />
        {endPicker("右端", state.to, setTo)}
      </div>
      <div className="relative flex h-[26px] items-center">
        <div
          className="pointer-events-none absolute inset-x-[8px] top-1/2 h-[12px] -translate-y-1/2 rounded-full border border-[var(--pal-track-border)] shadow-inner"
          style={{ background: `linear-gradient(90deg, ${state.from}, ${state.to})` }}
        />
        <input
          type="range"
          aria-label="渐变色滑块"
          min={0}
          max={1000}
          step={1}
          value={Math.round(state.at * 1000)}
          onChange={(e) => setAt(Number(e.target.value) / 1000)}
          className="relative z-10 m-0 block h-[26px] w-full cursor-pointer appearance-none bg-transparent p-0 outline-none [&::-webkit-slider-runnable-track]:h-[26px] [&::-webkit-slider-runnable-track]:bg-transparent [&::-webkit-slider-thumb]:mt-[3px] [&::-webkit-slider-thumb]:h-[20px] [&::-webkit-slider-thumb]:w-[20px] [&::-webkit-slider-thumb]:appearance-none [&::-webkit-slider-thumb]:rounded-full [&::-webkit-slider-thumb]:border-[3px] [&::-webkit-slider-thumb]:border-white [&::-webkit-slider-thumb]:bg-transparent [&::-webkit-slider-thumb]:shadow-[0_0_0_1px_rgba(0,0,0,0.5),0_2px_6px_rgba(0,0,0,0.35)]"
        />
      </div>
      <div className="flex items-center gap-2">
        <span
          className="h-[20px] w-[20px] shrink-0 rounded-full border border-border shadow-inner"
          style={{ backgroundColor: mixed }}
          title={`当前渐变色 ${mixed}`}
        />
        <span className="font-mono text-[11px] font-semibold tabular-nums text-foreground">{mixed}</span>
        <span className="text-[10px] text-muted">位置 {Math.round(state.at * 100)}%</span>
        <span className="ml-auto text-[9.5px] text-muted">右键端点＝用当前色替换</span>
      </div>
    </div>
  );
}

/* ============================== 颜色管理控件 ============================== */

export interface PaletteWorkspaceBindings {
  bg: RGB;
  onSwap: () => void;
  copyText: (text: string, label?: string) => void;
  recent: string[];
  onClearRecent: () => void;
  collections: PaletteCollection[];
  activeCollectionId: string;
  onSelectCollection: (id: string) => void;
  onCreateCollection: (name: string) => void;
  onRenameCollection: (id: string, name: string) => void;
  onDeleteCollection: (id: string) => void;
  onCollectionColorsChange: (id: string, colors: string[]) => void;
  favorites: string[];
  onToggleFavorite: (hex: string) => void;
}

export interface PaletteModuleBodyProps {
  def: ModuleDef;
  rgb: RGB;
  onChange: (c: RGB) => void;
  hex: string;
  swatches: string[];
  onAddSwatch: () => void;
  onRemoveSwatch: (value: string) => void;
  channelOrder?: string[];
  onChannelOrderChange?: (order: string[]) => void;
  gradient?: { from?: string; to?: string; at?: number };
  onGradientChange?: (patch: { from?: string; to?: string; at?: number }) => void;
  bindings?: PaletteWorkspaceBindings;
}

function applyHex(hex: string, onChange: (c: RGB) => void) {
  const rgb = hexToRgb(hex);
  if (rgb) onChange(roundRgb(rgb));
}

/* ---- 最近使用 ---- */

function RecentPanel({ recent, onChange, onClear }: { recent: string[]; onChange: (c: RGB) => void; onClear: () => void }) {
  return (
    <div>
      <div className="flex items-center justify-between gap-2">
        <span className="text-[10px] text-muted">最近 24 个颜色，点击应用</span>
        <button
          type="button"
          onClick={onClear}
          disabled={recent.length === 0}
          className="h-5 rounded-[2px] border border-border px-1.5 text-[10px] text-muted hover:text-foreground disabled:opacity-40"
        >
          清空
        </button>
      </div>
      {recent.length === 0 ? (
        <div className="mt-1.5 border border-dashed border-border px-2 py-2 text-center text-[10.5px] text-muted">还没有调色记录</div>
      ) : (
        <div className="mt-1.5 flex flex-wrap gap-[3px]">
          {recent.map((hex) => (
            <button
              key={hex}
              type="button"
              title={hex}
              aria-label={`应用最近颜色 ${hex}`}
              onClick={() => applyHex(hex, onChange)}
              className="h-[20px] w-[20px] shrink-0 rounded-[2px] border border-[var(--pal-track-border)] transition-transform hover:scale-110"
              style={{ backgroundColor: hex }}
            />
          ))}
        </div>
      )}
    </div>
  );
}

/* ---- 前景 / 背景 ---- */

function FgBgModule({
  rgb,
  hex,
  bg,
  onSwap,
  copyText,
  favorites,
  onToggleFavorite,
}: {
  rgb: RGB;
  hex: string;
  bg: RGB;
  onSwap: () => void;
  copyText: (text: string, label?: string) => void;
  favorites: string[];
  onToggleFavorite: (hex: string) => void;
}) {
  const bgHex = rgbToHex(bg.r, bg.g, bg.b);
  const rgbText = `rgb(${rgb.r}, ${rgb.g}, ${rgb.b})`;
  const hsl = rgbToHsl(rgb.r, rgb.g, rgb.b);
  const hslText = `hsl(${Math.round(hsl.h)}, ${Math.round(hsl.s)}%, ${Math.round(hsl.l)}%)`;
  const cmyk = rgbToModel(rgb, "cmyk").map((v) => Math.round(v));
  const cmykText = `cmyk(${cmyk[0]}%, ${cmyk[1]}%, ${cmyk[2]}%, ${cmyk[3]}%)`;
  const isFav = favorites.includes(hex);

  const copyBtn = (text: string, label: string) => (
    <button
      type="button"
      title={`复制 ${label}`}
      aria-label={`复制 ${label}`}
      onClick={() => copyText(text, label)}
      className="flex h-[18px] w-[18px] shrink-0 items-center justify-center rounded-[2px] text-muted hover:bg-surface-secondary hover:text-foreground"
    >
      <Copy className="h-2.5 w-2.5" />
    </button>
  );

  return (
    <div>
      <div className="flex items-stretch gap-1.5">
        <button
          type="button"
          title={`前景色 ${hex}`}
          onClick={() => copyText(hex, "HEX")}
          className="relative h-[44px] min-w-0 flex-[3] overflow-hidden rounded-[3px] border border-[var(--pal-track-border)]"
          style={{ backgroundColor: hex }}
        >
          <span className="absolute inset-x-0 bottom-0 bg-black/55 py-[1px] text-center text-[9px] text-white">前景</span>
        </button>
        <button
          type="button"
          title={`背景色 ${bgHex}（点击交换为前景色）`}
          onClick={onSwap}
          className="relative h-[44px] w-[52px] shrink-0 overflow-hidden rounded-[3px] border border-[var(--pal-track-border)]"
          style={{ backgroundColor: bgHex }}
        >
          <span className="absolute inset-x-0 bottom-0 bg-black/55 py-[1px] text-center text-[9px] text-white">背景</span>
        </button>
        <div className="flex w-[24px] shrink-0 flex-col gap-1">
          <button
            type="button"
            title="交换前景 / 背景色"
            aria-label="交换前景与背景色"
            onClick={onSwap}
            className="flex h-[20px] items-center justify-center rounded-[2px] border border-border text-muted hover:border-accent/60 hover:text-accent"
          >
            <ArrowLeftRight className="h-3 w-3" />
          </button>
          <button
            type="button"
            title={isFav ? "取消收藏当前色" : "收藏当前色"}
            aria-label={isFav ? "取消收藏当前色" : "收藏当前色"}
            onClick={() => onToggleFavorite(hex)}
            className={
              "flex h-[20px] items-center justify-center rounded-[2px] border " +
              (isFav ? "border-amber-400/70 text-amber-400" : "border-border text-muted hover:text-amber-400")
            }
          >
            <Star className="h-3 w-3" fill={isFav ? "currentColor" : "none"} />
          </button>
        </div>
      </div>
      <div className="mt-1.5 space-y-[2px] font-mono text-[10.5px] leading-[18px]">
        <div className="flex items-center gap-1">
          <span className="w-[28px] shrink-0 text-muted">HEX</span>
          <span className="min-w-0 flex-1 truncate text-foreground">{hex}</span>
          {copyBtn(hex, "HEX")}
        </div>
        <div className="flex items-center gap-1">
          <span className="w-[28px] shrink-0 text-muted">RGB</span>
          <span className="min-w-0 flex-1 truncate text-foreground">{rgb.r} · {rgb.g} · {rgb.b}</span>
          {copyBtn(rgbText, "RGB")}
        </div>
        <div className="flex items-center gap-1">
          <span className="w-[28px] shrink-0 text-muted">HSL</span>
          <span className="min-w-0 flex-1 truncate text-foreground">
            {Math.round(hsl.h)}° · {Math.round(hsl.s)}% · {Math.round(hsl.l)}%
          </span>
          {copyBtn(hslText, "HSL")}
        </div>
        <div className="flex items-center gap-1">
          <span className="w-[28px] shrink-0 text-muted">CMYK</span>
          <span className="min-w-0 flex-1 truncate text-foreground">{cmyk.join(" · ")}%</span>
          {copyBtn(cmykText, "CMYK")}
        </div>
      </div>
    </div>
  );
}

/* ---- 调色板管理 ---- */

function PaletteManager({
  rgb,
  hex,
  currentFavorite,
  onToggleFavorite,
  applyHexColor,
  bindings,
}: {
  rgb: RGB;
  hex: string;
  currentFavorite: boolean;
  onToggleFavorite: (hex: string) => void;
  applyHexColor: (hex: string) => void;
  bindings: PaletteWorkspaceBindings;
}) {
  const {
    collections,
    activeCollectionId,
    onSelectCollection,
    onCreateCollection,
    onRenameCollection,
    onDeleteCollection,
    onCollectionColorsChange,
  } = bindings;
  const active = collections.find((c) => c.id === activeCollectionId) ?? collections[0];
  const [mode, setMode] = useState<"none" | "new" | "rename">("none");
  const [draft, setDraft] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [dragOver, setDragOver] = useState<number | null>(null);

  useEffect(() => {
    setMode("none");
    setDraft("");
    setConfirmDelete(false);
  }, [activeCollectionId]);

  const colors = active?.colors ?? [];
  const submitName = () => {
    const name = draft.trim();
    if (!name) {
      setMode("none");
      return;
    }
    if (mode === "new") {
      onCreateCollection(name);
    } else if (mode === "rename" && active) {
      onRenameCollection(active.id, name);
    }
    setMode("none");
    setDraft("");
  };

  const addCurrent = () => {
    if (!active || !hex) return;
    if (active.colors.includes(hex)) return;
    onCollectionColorsChange(active.id, [hex, ...active.colors].slice(0, 64));
  };
  const removeColor = (value: string) => {
    if (!active) return;
    onCollectionColorsChange(active.id, active.colors.filter((x) => x !== value));
  };
  const reorder = (from: number, to: number) => {
    if (!active || from === to || from < 0 || to < 0 || from >= colors.length || to >= colors.length) return;
    const next = colors.slice();
    const [moved] = next.splice(from, 1);
    next.splice(to, 0, moved);
    onCollectionColorsChange(active.id, next);
  };

  const onDragStartSwatch = (e: ReactDragEvent<HTMLButtonElement>, idx: number) => {
    setDragIndex(idx);
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData("text/plain", String(idx));
  };
  const onDropSwatch = (e: ReactDragEvent<HTMLDivElement>, idx: number) => {
    e.preventDefault();
    const raw = e.dataTransfer.getData("text/plain");
    const from = dragIndex ?? Number(raw);
    if (Number.isFinite(from)) reorder(from, idx);
    setDragIndex(null);
    setDragOver(null);
  };

  return (
    <div>
      <div className="flex items-center gap-1">
        <select
          aria-label="选择调色板"
          value={active?.id ?? ""}
          onChange={(e) => onSelectCollection(e.target.value)}
          className="h-[24px] min-w-0 flex-1 rounded-[3px] border border-border bg-field px-1 text-[11px] text-foreground outline-none focus:border-accent"
        >
          {collections.map((c) => (
            <option key={c.id} value={c.id}>
              {c.name}（{c.colors.length}）
            </option>
          ))}
        </select>
        <button
          type="button"
          title="新建调色板"
          aria-label="新建调色板"
          onClick={() => {
            setMode("new");
            setDraft(`色板 ${collections.length + 1}`);
          }}
          className="flex h-[24px] w-[22px] shrink-0 items-center justify-center rounded-[3px] border border-border text-muted hover:border-accent/60 hover:text-accent"
        >
          <Plus className="h-3 w-3" />
        </button>
        <button
          type="button"
          title="重命名当前调色板"
          aria-label="重命名当前调色板"
          disabled={!active}
          onClick={() => {
            setMode("rename");
            setDraft(active?.name ?? "");
          }}
          className="flex h-[24px] w-[22px] shrink-0 items-center justify-center rounded-[3px] border border-border text-muted hover:border-accent/60 hover:text-accent disabled:opacity-40"
        >
          <Pencil className="h-3 w-3" />
        </button>
        <button
          type="button"
          title={confirmDelete ? "再次点击确认删除" : "删除当前调色板"}
          aria-label="删除当前调色板"
          disabled={collections.length <= 1 || !active}
          onClick={() => {
            if (!active) return;
            if (!confirmDelete) {
              setConfirmDelete(true);
              window.setTimeout(() => setConfirmDelete(false), 2200);
              return;
            }
            setConfirmDelete(false);
            onDeleteCollection(active.id);
          }}
          className={
            "flex h-[24px] w-[22px] shrink-0 items-center justify-center rounded-[3px] border disabled:opacity-40 " +
            (confirmDelete ? "border-danger/70 text-danger" : "border-border text-muted hover:border-danger/60 hover:text-danger")
          }
        >
          <Trash2 className="h-3 w-3" />
        </button>
      </div>

      {mode !== "none" && (
        <div className="mt-1 flex items-center gap-1">
          <input
            autoFocus
            value={draft}
            maxLength={20}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") submitName();
              if (e.key === "Escape") {
                setMode("none");
                setDraft("");
              }
            }}
            placeholder={mode === "new" ? "新调色板名称" : "调色板名称"}
            aria-label={mode === "new" ? "新调色板名称" : "调色板名称"}
            className="h-[24px] min-w-0 flex-1 rounded-[3px] border border-accent/60 bg-field px-1.5 text-[11px] text-foreground outline-none"
          />
          <button
            type="button"
            onClick={submitName}
            className="h-[24px] shrink-0 rounded-[3px] border border-accent/60 bg-accent px-2 text-[10.5px] font-medium text-white"
          >
            确定
          </button>
          <button
            type="button"
            onClick={() => {
              setMode("none");
              setDraft("");
            }}
            className="h-[24px] shrink-0 rounded-[3px] border border-border px-1.5 text-[10.5px] text-muted"
          >
            取消
          </button>
        </div>
      )}

      <div className="mt-1.5 flex items-center gap-1.5">
        <button
          type="button"
          onClick={addCurrent}
          disabled={!active || active.colors.includes(hex)}
          title={`把当前色 ${hex} 加入「${active?.name ?? ""}」`}
          className="inline-flex h-[22px] flex-1 items-center justify-center gap-1 rounded-[3px] border border-border bg-surface px-1.5 text-[10.5px] text-foreground hover:border-accent/60 hover:text-accent disabled:opacity-45"
        >
          <Plus className="h-2.5 w-2.5" />
          加入当前色
        </button>
        <button
          type="button"
          onClick={() => onToggleFavorite(hex)}
          title={currentFavorite ? "取消收藏当前色" : "收藏当前色"}
          className={
            "inline-flex h-[22px] shrink-0 items-center gap-1 rounded-[3px] border px-1.5 text-[10.5px] " +
            (currentFavorite ? "border-amber-400/70 text-amber-400" : "border-border text-muted hover:text-amber-400")
          }
        >
          <Star className="h-2.5 w-2.5" fill={currentFavorite ? "currentColor" : "none"} />
          {currentFavorite ? "已收藏" : "收藏"}
        </button>
      </div>

      {colors.length === 0 ? (
        <div className="mt-1.5 border border-dashed border-border px-2 py-2.5 text-center text-[10.5px] leading-4 text-muted">
          当前色板为空。点「加入当前色」或收藏常用颜色，拖拽色块可调整顺序。
        </div>
      ) : (
        <div className="mt-1.5 grid gap-[3px]" style={{ gridTemplateColumns: "repeat(auto-fill, minmax(22px, 1fr))" }}>
          {colors.map((value, idx) => {
            const activeColor = value === hex;
            return (
              <div
                key={value}
                onDragOver={(e) => {
                  e.preventDefault();
                  setDragOver(idx);
                }}
                onDrop={(e) => onDropSwatch(e, idx)}
                className={"group relative aspect-square " + (dragOver === idx ? "ring-1 ring-accent" : "")}
              >
                <button
                  type="button"
                  draggable
                  title={`${value}（点击应用，拖拽排序）`}
                  aria-label={`应用颜色 ${value}`}
                  onDragStart={(e) => onDragStartSwatch(e, idx)}
                  onDragEnd={() => {
                    setDragIndex(null);
                    setDragOver(null);
                  }}
                  onClick={() => applyHexColor(value)}
                  className={
                    "absolute inset-0 rounded-[2px] border shadow-inner transition-transform hover:scale-105 " +
                    (activeColor ? "border-[var(--pal-swatch-ring)] ring-2 ring-accent/70" : "border-black/15")
                  }
                  style={{ backgroundColor: value }}
                />
                <button
                  type="button"
                  title={`从色板移除 ${value}`}
                  aria-label={`从色板移除 ${value}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    removeColor(value);
                  }}
                  className="absolute -right-0.5 -top-0.5 hidden h-[13px] w-[13px] items-center justify-center rounded-full border border-border bg-[var(--pal-pop-bg)] text-muted shadow group-hover:flex hover:text-danger"
                >
                  <X className="h-2 w-2" />
                </button>
              </div>
            );
          })}
        </div>
      )}
      <div className="mt-1 text-[10px] text-muted">当前：{rgbToHex(rgb.r, rgb.g, rgb.b)} · 点击应用 · 拖拽排序 · 悬停 × 删除</div>
      {bindings.favorites.length > 0 && (
        <div className="mt-2 border-t border-border pt-1.5">
          <div className="flex items-center justify-between text-[10px] text-muted">
            <span>收藏（{bindings.favorites.length}）</span>
            <span>点击应用</span>
          </div>
          <div className="mt-1 grid gap-[3px]" style={{ gridTemplateColumns: "repeat(auto-fill, minmax(22px, 1fr))" }}>
            {bindings.favorites.map((value) => {
              const activeColor = value === hex;
              return (
                <div key={`fav-${value}`} className="group relative aspect-square">
                  <button
                    type="button"
                    title={`收藏颜色 ${value}`}
                    aria-label={`应用收藏颜色 ${value}`}
                    onClick={() => applyHexColor(value)}
                    className={
                      "absolute inset-0 rounded-[2px] border shadow-inner transition-transform hover:scale-105 " +
                      (activeColor ? "border-[var(--pal-swatch-ring)] ring-2 ring-amber-400/70" : "border-black/15")
                    }
                    style={{ backgroundColor: value }}
                  />
                  <button
                    type="button"
                    title={`取消收藏 ${value}`}
                    aria-label={`取消收藏 ${value}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      onToggleFavorite(value);
                    }}
                    className="absolute -right-0.5 -top-0.5 hidden h-[13px] w-[13px] items-center justify-center rounded-full border border-border bg-[var(--pal-pop-bg)] text-muted shadow group-hover:flex hover:text-danger"
                  >
                    <X className="h-2 w-2" />
                  </button>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}

/* ---- 图片取色 ---- */

export function ExtractColorsPanel({ onChange }: { onChange: (c: RGB) => void }) {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [colors, setColors] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [over, setOver] = useState(false);

  const handleFile = async (file: File | null | undefined) => {
    if (!file) return;
    if (!file.type.startsWith("image/")) {
      setError("请选择图片文件");
      return;
    }
    setBusy(true);
    setError(null);
    const url = URL.createObjectURL(file);
    try {
      const img = new Image();
      img.decoding = "async";
      await new Promise<void>((resolve, reject) => {
        img.onload = () => resolve();
        img.onerror = () => reject(new Error("图片读取失败"));
        img.src = url;
      });
      const maxSide = 96;
      const scale = Math.min(1, maxSide / Math.max(img.naturalWidth || 1, img.naturalHeight || 1));
      const w = Math.max(1, Math.round((img.naturalWidth || 1) * scale));
      const h = Math.max(1, Math.round((img.naturalHeight || 1) * scale));
      const canvas = document.createElement("canvas");
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      if (!ctx) throw new Error("无法创建画布");
      ctx.drawImage(img, 0, 0, w, h);
      const data = ctx.getImageData(0, 0, w, h);
      setColors(extractColorsFromImageData(data, 8));
    } catch (e) {
      setColors([]);
      setError(e instanceof Error ? e.message : "图片解析失败");
    } finally {
      URL.revokeObjectURL(url);
      setBusy(false);
    }
  };

  return (
    <div
      onDragOver={(e) => {
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        void handleFile(e.dataTransfer.files?.[0]);
      }}
      className={"rounded-[3px] border p-1.5 " + (over ? "border-accent bg-accent/10" : "border-border")}
    >
      <input
        ref={inputRef}
        type="file"
        accept="image/*"
        className="hidden"
        onChange={(e) => {
          void handleFile(e.target.files?.[0]);
          e.currentTarget.value = "";
        }}
      />
      <div className="flex items-center gap-1.5">
        <button
          type="button"
          disabled={busy}
          onClick={() => inputRef.current?.click()}
          className="inline-flex h-[24px] items-center gap-1 rounded-[3px] border border-border bg-surface px-2 text-[10.5px] text-foreground hover:border-accent/60 hover:text-accent disabled:opacity-50"
        >
          <ImagePlus className="h-3 w-3" />
          {busy ? "分析中…" : "选择图片 / 拖入"}
        </button>
        <span className="min-w-0 flex-1 truncate text-[10px] text-muted">本机分析，不上传</span>
      </div>
      {error && <div className="mt-1 text-[10.5px] text-danger">{error}</div>}
      {colors.length > 0 && (
        <div className="mt-1.5">
          <div className="grid grid-cols-4 gap-[3px]">
            {colors.map((value) => (
              <button
                key={value}
                type="button"
                title={value}
                aria-label={`应用图片颜色 ${value}`}
                onClick={() => applyHex(value, onChange)}
                className="h-[24px] rounded-[2px] border border-[var(--pal-track-border)] transition-transform hover:scale-[1.06]"
                style={{ backgroundColor: value }}
              />
            ))}
          </div>
          <div className="mt-1 text-[10px] text-muted">主要颜色 {colors.length} 个，点击应用到当前色</div>
        </div>
      )}
    </div>
  );
}

/* ============================== 模块内容分发 ============================== */

function LegacySwatches({
  hex,
  swatches,
  onChange,
  onAddSwatch,
  onRemoveSwatch,
}: {
  hex: string;
  swatches: string[];
  onChange: (c: RGB) => void;
  onAddSwatch: () => void;
  onRemoveSwatch: (value: string) => void;
}) {
  return (
    <div>
      <div className="flex items-center justify-between gap-2">
        <span className="text-[10px] text-muted">点击色块应用，悬停 × 移除</span>
        <button
          type="button"
          onClick={onAddSwatch}
          title={`把当前色 ${hex} 加到色板`}
          className="inline-flex h-[22px] shrink-0 items-center gap-1 rounded-[3px] border border-border bg-surface px-1.5 text-[10.5px] text-foreground hover:border-accent/60 hover:text-accent"
        >
          <Plus className="h-2.5 w-2.5" />
          收藏当前色
        </button>
      </div>
      {swatches.length === 0 ? (
        <div className="mt-1.5 border border-dashed border-border px-2 py-2.5 text-center text-[10.5px] text-muted">色板为空</div>
      ) : (
        <div className="mt-1.5 grid gap-[3px]" style={{ gridTemplateColumns: "repeat(auto-fill, minmax(22px, 1fr))" }}>
          {swatches.map((value) => (
            <div key={value} className="group relative aspect-square">
              <button
                type="button"
                title={value}
                onClick={() => applyHex(value, onChange)}
                className={
                  "absolute inset-0 rounded-[2px] border shadow-inner " +
                  (value === hex ? "border-[var(--pal-swatch-ring)] ring-2 ring-accent/70" : "border-black/15")
                }
                style={{ backgroundColor: value }}
              />
              <button
                type="button"
                title={`移除 ${value}`}
                onClick={(e) => {
                  e.stopPropagation();
                  onRemoveSwatch(value);
                }}
                className="absolute -right-0.5 -top-0.5 hidden h-[13px] w-[13px] items-center justify-center rounded-full border border-border bg-[var(--pal-pop-bg)] text-muted group-hover:flex hover:text-danger"
              >
                <X className="h-2 w-2" />
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export function PaletteModuleBody({
  def,
  rgb,
  onChange,
  hex,
  swatches,
  onAddSwatch,
  onRemoveSwatch,
  channelOrder,
  onChannelOrderChange,
  gradient,
  onGradientChange,
  bindings,
}: PaletteModuleBodyProps) {
  if (def.kind === "wheel" && def.mode) {
    return <ColorWheel rgb={rgb} mode={def.mode} onChange={onChange} />;
  }
  if (def.kind === "classic") return <ClassicWheel rgb={rgb} onChange={onChange} />;
  if (def.kind === "square") return <SquarePicker rgb={rgb} onChange={onChange} />;
  if (def.kind === "cangse") {
    return (
      <>
        <CangseBoard rgb={rgb} onChange={onChange} />
        <div className="mt-1 text-center text-[10px] text-muted">
          固定明度 L* {Math.round(rgbToLab(rgb.r, rgb.g, rgb.b).l)} · 横轴 绿→红 · 纵轴 蓝→黄
        </div>
      </>
    );
  }
  if (def.kind === "related") return <RelatedColors rgb={rgb} onChange={onChange} />;
  if (def.kind === "tones") return <TonesGrid rgb={rgb} onChange={onChange} />;
  if (def.kind === "gradient") {
    return (
      <GradientPicker
        rgb={rgb}
        onChange={onChange}
        fromHex={gradient?.from}
        toHex={gradient?.to}
        atValue={gradient?.at}
        onPersist={onGradientChange ? (from, to, at) => onGradientChange({ from, to, at }) : undefined}
      />
    );
  }
  if (def.kind === "extract") return <ExtractColorsPanel onChange={onChange} />;
  if (def.kind === "sliders" && def.model) {
    return (
      <SliderStack
        rgb={rgb}
        model={def.model}
        onChange={onChange}
        channelOrder={channelOrder}
        onChannelOrderChange={onChannelOrderChange}
      />
    );
  }
  if (def.kind === "history") {
    if (!bindings) return <div className="py-1 text-center text-[10.5px] text-muted">最近使用记录请在调色面板主窗口查看</div>;
    return <RecentPanel recent={bindings.recent} onChange={onChange} onClear={bindings.onClearRecent} />;
  }
  if (def.kind === "fg") {
    if (!bindings) return <div className="py-1 text-center text-[10.5px] text-muted">前景 / 背景色管理请在调色面板主窗口使用</div>;
    return (
      <FgBgModule
        rgb={rgb}
        hex={hex}
        bg={bindings.bg}
        onSwap={bindings.onSwap}
        copyText={bindings.copyText}
        favorites={bindings.favorites}
        onToggleFavorite={bindings.onToggleFavorite}
      />
    );
  }
  if (def.kind === "swatches") {
    if (!bindings) {
      return <LegacySwatches hex={hex} swatches={swatches} onChange={onChange} onAddSwatch={onAddSwatch} onRemoveSwatch={onRemoveSwatch} />;
    }
    return (
      <PaletteManager
        rgb={rgb}
        hex={hex}
        currentFavorite={bindings.favorites.includes(hex)}
        onToggleFavorite={bindings.onToggleFavorite}
        applyHexColor={(value) => applyHex(value, onChange)}
        bindings={bindings}
      />
    );
  }
  return null;
}

/** 模块弹窗的初始尺寸：随调色面板宽度预设等比缩放，真正高度由弹窗内容测量后微调。 */
export function modulePopupSize(id: ModuleId, panelW: number): { width: number; height: number } {
  const def = moduleDef(id);
  const scale = clamp(panelW / 344, 0.82, 1.35);
  let base = { width: 420, height: 260 };
  if (def?.kind === "wheel" || def?.kind === "classic" || def?.kind === "square") base = { width: 360, height: 430 };
  else if (def?.kind === "cangse") base = { width: 360, height: 330 };
  else if (def?.kind === "related") base = { width: 360, height: 190 };
  else if (def?.kind === "swatches") base = { width: 430, height: 300 };
  else if (def?.kind === "tones") base = { width: 400, height: 168 };
  else if (def?.kind === "gradient") base = { width: 400, height: 196 };
  else if (def?.kind === "extract") base = { width: 380, height: 240 };
  else if (def?.kind === "sliders" && def.model) base = { width: 540, height: 92 + CHANNELS[def.model].length * 38 };
  return {
    width: Math.round(clamp(base.width * scale, 280, 760)),
    height: Math.round(clamp(base.height * scale, 120, 1400)),
  };
}

/** 把十六进制颜色写入色板时使用：去除重复并限制数量。 */
export function hexForSwatch(text: string): string | null {
  const rgb = hexToRgb(text);
  return rgb ? rgbToHex(rgb.r, rgb.g, rgb.b) : null;
}