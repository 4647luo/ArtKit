// 调色面板各模块的内容渲染：色轮、藏色盘、历史颜色、色板、明度、渐变与各色彩空间滑块。

import {
  CHANNELS,
  channelGradientFromValues,
  clamp,
  hexToRgb,
  rgbToHex,
  rgbToModel,
  type ColorModel,
  type ColorWheelMode,
} from "../../colorMath";
import { CangseBoard } from "./CangseBoard";
import { GradientSliders } from "./GradientSliders";
import { SaiValuePicker } from "./SaiValuePicker";
import { ColorWheel, FgBgSwatches, SquareShapeIcon, TriangleShapeIcon } from "./PaletteColorWheel";
import { roundRgb, type ModuleDef } from "./paletteStorage";
import { SLIDER_THUMB_CLASS, type ColorSlot, type RGB, type WheelShape } from "./paletteTypes";

export interface PaletteModuleBodyProps {
  def: ModuleDef;
  wheelShape: WheelShape;
  rgb: RGB;
  fgRgb: RGB;
  bgRgb: RGB;
  activeSlot: ColorSlot;
  history: string[];
  swatches: string[];
  hex: string;
  onSelectSlot: (slot: ColorSlot) => void;
  onRgbChange: (c: RGB) => void;
  onToggleWheelShape: () => void;
  onRemoveSwatch: (value: string) => void;
  onSetChannel: (targetModel: ColorModel, index: number, value: number) => void;
  /** 最近一次有效色相（无彩色时由调色面板保留）；用于滑块数值与渐变轨道。 */
  preservedHue?: number;
  onPreservedHueChange?: (hue: number) => void;
}

export function PaletteModuleBody({
  def,
  wheelShape,
  rgb,
  fgRgb,
  bgRgb,
  activeSlot,
  history,
  swatches,
  hex,
  onSelectSlot,
  onRgbChange,
  onToggleWheelShape,
  onRemoveSwatch,
  onSetChannel,
  preservedHue,
  onPreservedHueChange,
}: PaletteModuleBodyProps) {
  if (def.kind === "wheel") {
    // 合并后的唯一色轮模块：triangle = HSL 三角，square = HSV 方形。
    const mode: ColorWheelMode = wheelShape === "triangle" ? "hsl" : "hsv";
    return (
      <div
        className="mx-auto flex w-full flex-col items-center justify-center"
        data-wheel-module="hsl-hsv"
        data-wheel-mode={mode}
        data-wheel-shape={wheelShape}
      >
        <div className="relative mx-auto aspect-square w-full max-w-[196px] shrink-0">
          <ColorWheel
            rgb={rgb}
            mode={mode}
            shape={wheelShape}
            hue={preservedHue}
            onHueChange={onPreservedHueChange}
            onChange={onRgbChange}
          />
        </div>
        {/* 前景/背景色块与形态切换放到色轮下方，避免压住色环；整卡高度与藏色盘对齐 */}
        <div
          className="mt-1 flex h-5 w-full max-w-[196px] items-center justify-between px-0.5"
          data-wheel-controls
        >
          <div className="-my-1 flex h-5 items-center" data-no-drag>
            <FgBgSwatches fg={fgRgb} bg={bgRgb} activeSlot={activeSlot} onSelect={onSelectSlot} />
          </div>
          <button
            type="button"
            data-wheel-shape-toggle
            aria-label={`切换色域模式，当前${wheelShape === "triangle" ? "HSL 三角形" : "HSV 正方形"}`}
            title={wheelShape === "triangle" ? "HSL · 点击切换 HSV" : "HSV · 点击切换 HSL"}
            onPointerDown={(e) => e.stopPropagation()}
            onClick={() => onToggleWheelShape()}
            className="flex h-6 w-6 items-center justify-center rounded-md border border-border bg-[var(--pal-pop-bg)] text-muted shadow-sm transition-all hover:border-accent/60 hover:text-accent active:scale-95"
          >
            {wheelShape === "triangle" ? <TriangleShapeIcon /> : <SquareShapeIcon />}
          </button>
        </div>
      </div>
    );
  }
  if (def.kind === "cangse") {
    return <CangseBoard rgb={rgb} onChange={onRgbChange} />;
  }
  if (def.kind === "history") {
    const slots = Array.from({ length: 30 }, (_, i) => history[i] ?? null);
    return (
      <div className="grid gap-[4px]" style={{ gridTemplateColumns: "repeat(10, minmax(0, 1fr))" }} data-history-grid>
        {slots.map((value, i) =>
          value ? (
            <button
              key={`${value}-${i}`}
              type="button"
              title={value}
              aria-label={`应用历史颜色 ${value}`}
              onClick={() => {
                const parsed = hexToRgb(value);
                if (parsed) onRgbChange(parsed);
              }}
              className={
                "aspect-square w-full rounded-[4px] border transition-transform hover:scale-105 " +
                (value === hex.toUpperCase() ? "border-[var(--pal-swatch-ring)] ring-2 ring-accent/70" : "border-black/10")
              }
              style={{ backgroundColor: value }}
            />
          ) : (
            <div
              key={`empty-h-${i}`}
              className="aspect-square w-full rounded-[4px] border border-border/60 bg-surface-secondary/70"
            />
          ),
        )}
      </div>
    );
  }
  if (def.kind === "swatches") {
    const slots = Array.from({ length: 30 }, (_, i) => swatches[i] ?? null);
    return (
      <div className="grid gap-[4px]" style={{ gridTemplateColumns: "repeat(10, minmax(0, 1fr))" }} data-swatch-grid>
        {slots.map((value, i) =>
          value ? (
            <button
              key={`${value}-${i}`}
              type="button"
              title={`${value} · 点击应用 / 右键移除`}
              aria-label={`应用颜色 ${value}`}
              onClick={() => {
                const parsed = hexToRgb(value);
                if (parsed) onRgbChange(parsed);
              }}
              onContextMenu={(e) => {
                e.preventDefault();
                onRemoveSwatch(value);
              }}
              className={
                "aspect-square w-full rounded-[4px] border shadow-inner transition-transform hover:scale-105 " +
                (value === hex ? "border-[var(--pal-swatch-ring)] ring-2 ring-accent/70" : "border-black/10")
              }
              style={{ backgroundColor: value }}
            />
          ) : (
            <div
              key={`empty-s-${i}`}
              className="aspect-square w-full rounded-[4px] border border-border/60 bg-surface-secondary/70"
            />
          ),
        )}
      </div>
    );
  }
  if (def.kind === "tones") {
    return <SaiValuePicker rgb={rgb} onChange={onRgbChange} />;
  }
  if (def.kind === "gradient") {
    return <GradientSliders rgb={rgb} onChange={onRgbChange} />;
  }
  if (def.kind === "sliders" && def.model) {
    const targetModel = def.model;
    const channels = CHANNELS[targetModel];
    const values = rgbToModel(rgb, targetModel).slice();
    // 灰/白/黑从 RGB 反推 H 会得到 0；滑块统一显示并使用保留色相，
    // 这样在灰阶上增加饱和度会回到上次选的色相，而不是红色。
    if ((targetModel === "hsl" || targetModel === "hsv" || targetModel === "vhsv") && typeof preservedHue === "number") {
      values[0] = clamp(preservedHue, 0, 360);
    }
    return (
      <div className="flex flex-col justify-center gap-1" data-slider-model={targetModel}>
        {channels.map((spec, idx) => (
          <div key={`${targetModel}-${spec.key}`} className="flex h-[15px] items-center gap-1.5">
            <span className="w-[14px] shrink-0 text-right font-mono text-[10.5px] font-semibold text-muted">{spec.label}</span>
            <div className="relative h-[14px] min-w-0 flex-1">
              <div
                className="pointer-events-none absolute inset-x-[6px] top-1/2 h-[6px] -translate-y-1/2 rounded-full border border-[var(--pal-track-border)]"
                style={{ background: channelGradientFromValues(values, targetModel, idx) }}
              />
              <input
                type="range"
                aria-label={`${targetModel.toUpperCase()} ${spec.label}`}
                min={spec.min}
                max={spec.max}
                step={spec.step}
                value={clamp(values[idx], spec.min, spec.max)}
                onChange={(e) => onSetChannel(targetModel, idx, Number(e.target.value))}
                className={SLIDER_THUMB_CLASS}
              />
            </div>
            <input
              type="number"
              aria-label={`${targetModel.toUpperCase()} ${spec.label} 数值`}
              min={spec.min}
              max={spec.max}
              step={spec.step}
              value={Math.round(clamp(values[idx], spec.min, spec.max))}
              onChange={(e) => {
                const n = Number(e.target.value);
                if (Number.isFinite(n)) onSetChannel(targetModel, idx, clamp(n, spec.min, spec.max));
              }}
              style={{ textAlign: "center" }}
              className="h-[18px] w-[56px] min-w-[56px] shrink-0 rounded-md border border-border bg-field !px-0 text-center font-mono text-[10.5px] leading-[18px] text-foreground tabular-nums outline-none focus:border-accent [appearance:textfield] [&::-webkit-inner-spin-button]:m-0 [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:m-0 [&::-webkit-outer-spin-button]:appearance-none"
            />
          </div>
        ))}
      </div>
    );
  }
  return null;
}