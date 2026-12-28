// 调色面板视觉组件的共享基础类型与样式常量。

export interface RGB {
  r: number;
  g: number;
  b: number;
}

export type ColorSlot = "fg" | "bg";
export type WheelShape = "square" | "triangle";

// 滑块统一使用「空心圆环」手柄：圆心压在颜色条上，手柄中间透明可以看到颜色条。
// 轨道高 20px、手柄 14px，显式 mt-[3px] 让圆心正好落在滑条垂直中线上。
export const SLIDER_THUMB_CLASS =
  "absolute inset-0 h-full w-full cursor-pointer appearance-none bg-transparent outline-none " +
  "[&::-webkit-slider-runnable-track]:h-[14px] [&::-webkit-slider-runnable-track]:bg-transparent " +
  "[&::-webkit-slider-thumb]:mt-[1px] [&::-webkit-slider-thumb]:h-[12px] [&::-webkit-slider-thumb]:w-[12px] [&::-webkit-slider-thumb]:appearance-none " +
  "[&::-webkit-slider-thumb]:rounded-full [&::-webkit-slider-thumb]:border-2 [&::-webkit-slider-thumb]:border-white " +
  "[&::-webkit-slider-thumb]:bg-transparent [&::-webkit-slider-thumb]:shadow-[0_0_0_1px_rgba(0,0,0,0.6)]";