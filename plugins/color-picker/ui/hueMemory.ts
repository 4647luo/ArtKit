// 色相记忆：RGB 在灰/白/黑等无彩色状态下没有可反推的色相（HSV/HSL 的 H 会退化成 0°）。
// 色轮和色相/饱和度滑块共用这份记忆，避免把饱和度拖到 0 后色相跳回红色，
// 也避免在灰阶上拖动饱和度时又生成红色。

import { useCallback, useRef, useState } from "react";
import { normHue, rgbToHsv } from "./colorMath";

export interface HueMemoryState {
  /** 当前应展示/计算使用的色相：彩色时取 RGB 的真实色相，无彩色时沿用上次有效色相。 */
  hue: number;
  /** 当前 RGB 是否足以定义色相（非灰、非黑）。 */
  hueDefined: boolean;
  /** 显式记录用户选择的色相；在无彩色上会触发一次渲染，让色轮标记移动到新色相。 */
  rememberHue: (hue: number) => void;
}

export function useHueMemory(rgb: { r: number; g: number; b: number }): HueMemoryState {
  const hsv = rgbToHsv(rgb.r, rgb.g, rgb.b);
  // 低于约 12% 饱和度时，RGB 8bit 取整会让反推色相漂移好几度（拖到灰阶前甚至能从 45° 漂到 40°）。
  // 把这段低彩度视为“接近无彩色”，沿用上次可靠的色相，避免拖动/滑块读数跳变。
  const hueDefined = hsv.s > 12 && hsv.v > 0.05;
  const lastHueRef = useRef<number>(hueDefined ? hsv.h : 0);
  const [, forceRender] = useState(0);

  // 每次出现可靠彩色都同步更新记忆；这样即使下一次修改直接跳到灰阶，也能拿到最近的有效色相。
  if (hueDefined) lastHueRef.current = hsv.h;

  const hue = hueDefined ? hsv.h : lastHueRef.current;
  const rememberHue = useCallback(
    (next: number) => {
      lastHueRef.current = normHue(next);
      // 无彩色上改色相不会改变 RGB，需要主动重绘色轮标记与滑块。
      if (!hueDefined) forceRender((v) => v + 1);
    },
    [hueDefined],
  );

  return { hue, hueDefined, rememberHue };
}