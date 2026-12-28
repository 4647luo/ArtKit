// 调色面板色轮模块：色相环 + 方形/三角形色域、前景/背景色色块与形状图标。

import { useEffect, useMemo, useRef } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import {
  clamp,
  clamp255,
  hslToRgb,
  hsvToRgb,
  normHue,
  rgbToHex,
  rgbToVhsv,
  vhsvToRgb,
  COLOR_WHEEL_MODES,
  type ColorWheelMode,
} from "../../colorMath";
import { useHueMemory } from "../../hueMemory";
import type { ColorSlot, RGB, WheelShape } from "./paletteTypes";

export function TriangleShapeIcon() {
  return (
    <svg viewBox="0 0 16 16" className="h-3.5 w-3.5" aria-hidden>
      <path d="M8 2.4 14 13H2Z" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" />
    </svg>
  );
}

export function SquareShapeIcon() {
  return (
    <svg viewBox="0 0 16 16" className="h-3.5 w-3.5" aria-hidden>
      <rect x="2.6" y="2.6" width="10.8" height="10.8" rx="1.2" fill="none" stroke="currentColor" strokeWidth="1.5" />
    </svg>
  );
}

/** 前景色 / 背景色圆形色块：点击色块选中要编辑并同步到绘画软件的槽位。 */
export function FgBgSwatches({
  fg,
  bg,
  activeSlot,
  onSelect,
}: {
  fg: RGB;
  bg: RGB;
  activeSlot: ColorSlot;
  onSelect: (slot: ColorSlot) => void;
}) {
  const fgHex = rgbToHex(fg.r, fg.g, fg.b);
  const bgHex = rgbToHex(bg.r, bg.g, bg.b);
  const base =
    "absolute h-5 w-5 shrink-0 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,0.35),0_1px_3px_rgba(0,0,0,0.35)] transition-transform hover:scale-105";
  // 32×32 容器内两个 20px 圆的圆心相距约 11.3px，前景圆覆盖背景圆约 1/3 面积。
  return (
    <div className="relative h-[32px] w-[32px] shrink-0" data-fg-bg="1" data-active-slot={activeSlot}>
      <button
        type="button"
        data-fg-color
        data-slot="fg"
        aria-pressed={activeSlot === "fg"}
        aria-label={`前景色 ${fgHex}`}
        title={`前景 ${fgHex}`}
        onClick={() => onSelect("fg")}
        className={`${base} left-[2px] top-[2px] z-20 ${activeSlot === "fg" ? "ring-2 ring-accent" : ""}`}
        style={{ backgroundColor: fgHex }}
      />
      <button
        type="button"
        data-bg-color
        data-slot="bg"
        aria-pressed={activeSlot === "bg"}
        aria-label={`背景色 ${bgHex}`}
        title={`背景 ${bgHex}`}
        onClick={() => onSelect("bg")}
        className={`${base} bottom-[2px] right-[2px] z-10 ${activeSlot === "bg" ? "ring-2 ring-accent" : ""}`}
        style={{ backgroundColor: bgHex }}
      />
    </div>
  );
}

const WHEEL_SIZE = 240;
const CX = WHEEL_SIZE / 2;
const R_OUT = 114;
const R_IN = 94;
const SQ_HALF = 64;
const TRI_R = 93;
// 三角形色域（与参考图一致）：左上白、左下黑、右侧纯色相。
const TRI_HUE = { x: CX + TRI_R, y: CX };
const TRI_WHITE = { x: CX - TRI_R * 0.5, y: CX - (TRI_R * Math.sqrt(3)) / 2 };
const TRI_BLACK = { x: CX - TRI_R * 0.5, y: CX + (TRI_R * Math.sqrt(3)) / 2 };

interface TriWeights {
  /** 纯色相顶点权重 */
  p: number;
  /** 白色顶点权重 */
  w: number;
  /** 黑色顶点权重 */
  k: number;
}

/** 计算画布坐标 (px, py) 在三角形内对应的重心权重；落在三角形外返回 null。 */
function triangleWeightsAt(px: number, py: number): TriWeights | null {
  const x0 = TRI_HUE.x;
  const y0 = TRI_HUE.y;
  const x1 = TRI_WHITE.x;
  const y1 = TRI_WHITE.y;
  const x2 = TRI_BLACK.x;
  const y2 = TRI_BLACK.y;
  const denom = (y1 - y2) * (x0 - x2) + (x2 - x1) * (y0 - y2);
  if (Math.abs(denom) < 1e-9) return null;
  const p = ((y1 - y2) * (px - x2) + (x2 - x1) * (py - y2)) / denom;
  const w = ((y2 - y0) * (px - x2) + (x0 - x2) * (py - y2)) / denom;
  const k = 1 - p - w;
  if (p < -0.004 || w < -0.004 || k < -0.004) return null;
  return { p: clamp(p, 0, 1), w: clamp(w, 0, 1), k: clamp(k, 0, 1) };
}

export function ColorWheel({
  rgb,
  mode,
  shape,
  onChange,
  hue: controlledHue,
  onHueChange,
}: {
  rgb: RGB;
  mode: ColorWheelMode;
  shape: WheelShape;
  onChange: (c: RGB) => void;
  /** 可选：由父组件统一保存色相，让同一面板里的色轮与滑块共享灰阶期间的色相。 */
  hue?: number;
  onHueChange?: (hue: number) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const dragRef = useRef<"ring" | "square" | "triangle" | null>(null);
  // 拖动期间固定起始色相与当前模式的饱和度/明度，避免 RGB 量化或拖到灰阶边缘时反推色相跳回 0°。
  const dragBaseRef = useRef<{
    hue: number;
    hsl: { s: number; l: number };
    hsv: { s: number; v: number };
    vhsv: { s: number; v: number };
  } | null>(null);
  const hueMemory = useHueMemory(rgb);
  const hue = controlledHue ?? hueMemory.hue;
  const rememberHue = onHueChange ?? hueMemory.rememberHue;

  const hsl = useMemo(() => {
    const max = Math.max(rgb.r, rgb.g, rgb.b) / 255;
    const min = Math.min(rgb.r, rgb.g, rgb.b) / 255;
    const l = (max + min) / 2;
    const d = max - min;
    let h = 0;
    let s = 0;
    if (d > 1e-9) {
      s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
      const rn = rgb.r / 255;
      const gn = rgb.g / 255;
      const bn = rgb.b / 255;
      if (max === rn) h = ((gn - bn) / d + (gn < bn ? 6 : 0)) * 60;
      else if (max === gn) h = ((bn - rn) / d + 2) * 60;
      else h = ((rn - gn) / d + 4) * 60;
    }
    return { h: normHue(h), s: s * 100, l: l * 100 };
  }, [rgb]);

  const hsv = useMemo(() => {
    const max = Math.max(rgb.r, rgb.g, rgb.b) / 255;
    const min = Math.min(rgb.r, rgb.g, rgb.b) / 255;
    const d = max - min;
    let h = 0;
    if (d > 1e-9) {
      const rn = rgb.r / 255;
      const gn = rgb.g / 255;
      const bn = rgb.b / 255;
      if (max === rn) h = ((gn - bn) / d + (gn < bn ? 6 : 0)) * 60;
      else if (max === gn) h = ((bn - rn) / d + 2) * 60;
      else h = ((rn - gn) / d + 4) * 60;
    }
    const s = max <= 1e-9 ? 0 : d / max;
    return { h: normHue(h), s: s * 100, v: max * 100 };
  }, [rgb]);

  const vhsv = useMemo(() => rgbToVhsv(rgb.r, rgb.g, rgb.b), [rgb]);

  const sat = mode === "hsl" ? hsl.s : mode === "hsv" ? hsv.s : vhsv.s;
  const axis = mode === "hsl" ? hsl.l : mode === "hsv" ? hsv.v : vhsv.v;
  const hueKey = Math.round(hue * 2) / 2;

  // 色相环 + 内部色域（方形 / 三角形，只依赖模式、色相与形状，拖动 S / V 时不重绘）。
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    canvas.width = WHEEL_SIZE * dpr;
    canvas.height = WHEEL_SIZE * dpr;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, WHEEL_SIZE, WHEEL_SIZE);

    // 色相环：0° 在正上方，顺时针递增
    const ringW = R_OUT - R_IN;
    const rMid = (R_OUT + R_IN) / 2;
    for (let deg = 0; deg < 360; deg += 0.5) {
      const a0 = ((deg - 90.5) * Math.PI) / 180;
      const a1 = ((deg - 90 + 0.8) * Math.PI) / 180;
      const c = hsvToRgb(deg, 100, 100);
      ctx.beginPath();
      ctx.strokeStyle = `rgb(${Math.round(c.r)},${Math.round(c.g)},${Math.round(c.b)})`;
      ctx.lineWidth = ringW;
      ctx.arc(CX, CX, rMid, a0, a1);
      ctx.stroke();
    }

    if (shape === "square") {
      // 内部方形：像素级绘制，避免渐变插值产生色偏
      const side = SQ_HALF * 2;
      const off = document.createElement("canvas");
      off.width = side;
      off.height = side;
      const octx = off.getContext("2d");
      if (!octx) return;
      const img = octx.createImageData(side, side);
      for (let y = 0; y < side; y++) {
        for (let x = 0; x < side; x++) {
          const s = (x + 0.5) / side;
          const axisPos = 1 - (y + 0.5) / side;
          let c: { r: number; g: number; b: number };
          if (mode === "hsl") c = hslToRgb(hueKey, s * 100, axisPos * 100);
          else if (mode === "hsv") c = hsvToRgb(hueKey, s * 100, axisPos * 100);
          else c = vhsvToRgb(hueKey, s * 100, axisPos * 100);
          const i = (y * side + x) * 4;
          img.data[i] = clamp255(c.r);
          img.data[i + 1] = clamp255(c.g);
          img.data[i + 2] = clamp255(c.b);
          img.data[i + 3] = 255;
        }
      }
      octx.putImageData(img, 0, 0);
      ctx.drawImage(off, CX - SQ_HALF, CX - SQ_HALF);
      const border = ctx.createLinearGradient(CX - SQ_HALF, CX - SQ_HALF, CX + SQ_HALF, CX + SQ_HALF);
      border.addColorStop(0, "rgba(255,255,255,0.45)");
      border.addColorStop(1, "rgba(0,0,0,0.35)");
      ctx.strokeStyle = border;
      ctx.lineWidth = 1.5;
      ctx.strokeRect(CX - SQ_HALF + 0.75, CX - SQ_HALF + 0.75, SQ_HALF * 2 - 1.5, SQ_HALF * 2 - 1.5);
    } else {
      // 内部三角形：右侧 = 纯色相，左上 = 白，左下 = 黑；像素级按重心权重算色。
      const hueC = hsvToRgb(hueKey, 100, 100);
      const x0 = Math.floor(TRI_WHITE.x);
      const x1 = Math.ceil(TRI_HUE.x);
      const y0 = Math.floor(TRI_WHITE.y);
      const y1 = Math.ceil(TRI_BLACK.y);
      const tw = x1 - x0;
      const th = y1 - y0;
      const off = document.createElement("canvas");
      off.width = tw;
      off.height = th;
      const octx = off.getContext("2d");
      if (!octx) return;
      const img = octx.createImageData(tw, th);
      for (let y = 0; y < th; y++) {
        for (let x = 0; x < tw; x++) {
          const bary = triangleWeightsAt(x0 + x + 0.5, y0 + y + 0.5);
          if (!bary) continue;
          const i = (y * tw + x) * 4;
          img.data[i] = clamp255(bary.p * hueC.r + bary.w * 255);
          img.data[i + 1] = clamp255(bary.p * hueC.g + bary.w * 255);
          img.data[i + 2] = clamp255(bary.p * hueC.b + bary.w * 255);
          img.data[i + 3] = 255;
        }
      }
      octx.putImageData(img, 0, 0);
      ctx.drawImage(off, x0, y0);
      const border = ctx.createLinearGradient(TRI_WHITE.x, TRI_WHITE.y, TRI_HUE.x, TRI_BLACK.y);
      border.addColorStop(0, "rgba(255,255,255,0.5)");
      border.addColorStop(1, "rgba(0,0,0,0.4)");
      ctx.strokeStyle = border;
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.moveTo(TRI_HUE.x, TRI_HUE.y);
      ctx.lineTo(TRI_WHITE.x, TRI_WHITE.y);
      ctx.lineTo(TRI_BLACK.x, TRI_BLACK.y);
      ctx.closePath();
      ctx.stroke();
    }
  }, [mode, hueKey, shape]);

  const applyFromPoint = (clientX: number, clientY: number, drag: "ring" | "square" | "triangle") => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const scale = WHEEL_SIZE / Math.max(1, rect.width);
    const dx = (clientX - rect.left) * scale - CX;
    const dy = (clientY - rect.top) * scale - CX;
    const base = dragBaseRef.current ?? {
      hue,
      hsl: { s: hsl.s, l: hsl.l },
      hsv: { s: hsv.s, v: hsv.v },
      vhsv: { s: vhsv.s, v: vhsv.v },
    };
    const baseHue = base.hue;

    if (drag === "ring") {
      const deg = normHue((Math.atan2(dy, dx) * 180) / Math.PI + 90);
      // 外环只改色相；即使当前颜色是灰/黑，也要记住这次选择的色相，
      // 后续回到方块增加饱和度时应继续用这个色相，而不是跳回红色。
      rememberHue(deg);
      if (mode === "hsl") onChange(roundRgb(hslToRgb(deg, base.hsl.s, base.hsl.l)));
      else if (mode === "hsv") onChange(roundRgb(hsvToRgb(deg, base.hsv.s, base.hsv.v)));
      else onChange(roundRgb(vhsvToRgb(deg, base.vhsv.s, base.vhsv.v)));
      return;
    }
    if (drag === "square") {
      const u = clamp((dx + SQ_HALF) / (SQ_HALF * 2), 0, 1);
      const v = 1 - clamp((dy + SQ_HALF) / (SQ_HALF * 2), 0, 1);
      if (mode === "hsl") onChange(roundRgb(hslToRgb(baseHue, u * 100, v * 100)));
      else if (mode === "hsv") onChange(roundRgb(hsvToRgb(baseHue, u * 100, v * 100)));
      else onChange(roundRgb(vhsvToRgb(baseHue, u * 100, v * 100)));
      return;
    }
    // 三角形色域：按重心权重直接混出颜色（纯色相 / 白 / 黑）。
    const bary = triangleWeightsAt(dx + CX, dy + CX);
    if (!bary) return;
    const pure = hsvToRgb(baseHue, 100, 100);
    onChange(
      roundRgb({
        r: bary.p * pure.r + bary.w * 255,
        g: bary.p * pure.g + bary.w * 255,
        b: bary.p * pure.b + bary.w * 255,
      }),
    );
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
    let drag: "ring" | "square" | "triangle" | null = null;
    if (radius >= R_IN - 2 && radius <= R_OUT + 2) drag = "ring";
    else if (shape === "square") {
      if (Math.abs(dx) <= SQ_HALF && Math.abs(dy) <= SQ_HALF) drag = "square";
    } else if (triangleWeightsAt(dx + CX, dy + CX)) {
      drag = "triangle";
    }
    if (!drag) return;
    e.preventDefault();
    dragRef.current = drag;
    dragBaseRef.current = {
      hue,
      hsl: { s: hsl.s, l: hsl.l },
      hsv: { s: hsv.s, v: hsv.v },
      vhsv: { s: vhsv.s, v: vhsv.v },
    };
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

  // 标记位置（百分比）
  const ringAngle = ((hue - 90) * Math.PI) / 180;
  const ringR = (((R_OUT + R_IN) / 2) / WHEEL_SIZE) * 100;
  const ringLeft = 50 + Math.cos(ringAngle) * ringR;
  const ringTop = 50 + Math.sin(ringAngle) * ringR;
  const sqFrac = (SQ_HALF / WHEEL_SIZE) * 100;
  let fieldLeft = 50 - sqFrac + (sat / 100) * sqFrac * 2;
  let fieldTop = 50 - sqFrac + (1 - axis / 100) * sqFrac * 2;
  if (shape === "triangle") {
    let p = 0;
    let w = 0;
    if (mode === "hsl") {
      const l = hsl.l / 100;
      const s = hsl.s / 100;
      p = 2 * s * Math.min(l, 1 - l);
      w = l - p / 2;
    } else if (mode === "hsv") {
      const v = hsv.v / 100;
      const s = hsv.s / 100;
      p = s * v;
      w = v - p;
    } else {
      const v = vhsv.v / 100;
      const sHsv = vhsv.s <= 0 ? 0 : Math.pow(vhsv.s / 100, (v + 0.5) / 1.5);
      p = sHsv * v;
      w = v - p;
    }
    const k = Math.max(0, 1 - p - w);
    const px = p * TRI_HUE.x + w * TRI_WHITE.x + k * TRI_BLACK.x;
    const py = p * TRI_HUE.y + w * TRI_WHITE.y + k * TRI_BLACK.y;
    fieldLeft = (px / WHEEL_SIZE) * 100;
    fieldTop = (py / WHEEL_SIZE) * 100;
  }

  return (
    <div
      className="relative aspect-square w-full shrink-0 cursor-crosshair touch-none select-none"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      title={COLOR_WHEEL_MODES.find((m) => m.id === mode)?.note}
    >
      <canvas ref={canvasRef} className="h-full w-full" />
      <span
        className="pointer-events-none absolute h-[18px] w-[18px] -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,0.45)]"
        style={{ left: `${ringLeft}%`, top: `${ringTop}%` }}
      />
      <span
        className="pointer-events-none absolute h-[14px] w-[14px] -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,0.55)]"
        style={{ left: `${fieldLeft}%`, top: `${fieldTop}%`, backgroundColor: rgbToHex(rgb.r, rgb.g, rgb.b) }}
      />
    </div>
  );
}

function roundRgb(c: { r: number; g: number; b: number }): RGB {
  return { r: clamp255(c.r), g: clamp255(c.g), b: clamp255(c.b) };
}