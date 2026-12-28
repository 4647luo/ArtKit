// 素材库 → 取色器 / 查图联动辅助：
// - 从素材原图（dataURL）里用 canvas 采样提取一组主色（纯前端，不增加后端图像依赖）
// - 通过 Host 通信总线 COLOR_PICKED 把颜色发给取色器（会写入最近记录并同步到已连接绘画软件）
// - 通过 ASSET_ADD_TO_REFERENCE_BOARD 把素材发到参考图画布（已有能力封装）

import { api } from "@/plugin-sdk";
import { al, ASSET_ID } from "./al";

export interface RGBColor {
  r: number;
  g: number;
  b: number;
}

export function hexToRgb(hex: string): RGBColor | null {
  const m = /^#?([0-9a-f]{6})$/i.exec((hex || "").trim());
  if (!m) return null;
  const n = parseInt(m[1], 16);
  return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 };
}

export function rgbToHex(r: number, g: number, b: number): string {
  const h = (v: number) => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, "0").toUpperCase();
  return `#${h(r)}${h(g)}${h(b)}`;
}

function colorStats(r: number, g: number, b: number): { sat: number; lum: number } {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const lum = 0.2126 * rn + 0.7152 * gn + 0.0722 * bn;
  const sat = max <= 0 ? 0 : (max - min) / max;
  return { sat, lum };
}

function loadImage(dataUrl: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("图片解码失败"));
    img.src = dataUrl;
  });
}

/**
 * 从图片中提取最多 `max` 个有代表性的颜色（去重、按占比与饱和度排序）。
 * 使用 4bit/通道的粗略分桶统计，忽略透明像素与接近纯黑 / 纯白的背景色。
 */
export async function extractPalette(dataUrl: string, max = 5): Promise<string[]> {
  const img = await loadImage(dataUrl);
  const side = 72;
  const w = img.naturalWidth || img.width;
  const h = img.naturalHeight || img.height;
  if (!w || !h) return [];
  const scale = Math.min(side / w, side / h, 1);
  const cw = Math.max(8, Math.round(w * scale));
  const ch = Math.max(8, Math.round(h * scale));
  const canvas = document.createElement("canvas");
  canvas.width = cw;
  canvas.height = ch;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return [];
  ctx.drawImage(img, 0, 0, cw, ch);
  let data: Uint8ClampedArray;
  try {
    data = ctx.getImageData(0, 0, cw, ch).data;
  } catch {
    return [];
  }

  const buckets = new Map<number, { r: number; g: number; b: number; n: number }>();
  let total = 0;
  for (let i = 0; i < data.length; i += 4) {
    const a = data[i + 3];
    if (a < 160) continue;
    const r = data[i];
    const g = data[i + 1];
    const b = data[i + 2];
    const { sat, lum } = colorStats(r, g, b);
    // 跳过接近纯黑 / 纯白的背景像素
    if (lum < 0.045 || lum > 0.965) continue;
    total++;
    const key = ((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4);
    const cur = buckets.get(key);
    if (cur) {
      cur.r += r;
      cur.g += g;
      cur.b += b;
      cur.n += 1;
    } else {
      buckets.set(key, { r, g, b, n: 1 });
    }
    void sat;
  }

  const list = [...buckets.values()]
    .map((b) => {
      const r = b.r / b.n;
      const g = b.g / b.n;
      const bl = b.b / b.n;
      const st = colorStats(r, g, bl);
      const share = b.n / Math.max(1, total);
      // 评分：出现占比为主，饱和度略加权，避免整张图全是灰调时只取灰色。
      const score = share * (0.72 + st.sat * 0.9);
      return { r, g: b.g / b.n, b: bl, n: b.n, score, sat: st.sat };
    })
    .sort((a, b) => b.score - a.score);

  const picked: string[] = [];
  for (const c of list) {
    if (picked.length >= max) break;
    // 与已选颜色太接近就跳过（RGB 欧氏距离）
    const hex = rgbToHex(c.r, c.g, c.b);
    const rgb = hexToRgb(hex)!;
    const tooClose = picked.some((p) => {
      const q = hexToRgb(p)!;
      const d = Math.hypot(q.r - rgb.r, q.g - rgb.g, q.b - rgb.b);
      return d < 46;
    });
    if (!tooClose) picked.push(hex);
  }
  // 如果过滤后不足 max，再从剩余桶里补齐（允许相近但不同）
  if (picked.length < max) {
    for (const c of list) {
      if (picked.length >= max) break;
      const hex = rgbToHex(c.r, c.g, c.b);
      if (!picked.includes(hex)) picked.push(hex);
    }
  }
  return picked;
}

export interface SendResult {
  ok: boolean;
  message?: string | null;
  delivered?: unknown;
}

/** 把单个颜色发给取色器（COLOR_PICKED）。 */
export async function sendColorToPicker(hex: string, name: string): Promise<SendResult> {
  const rgb = hexToRgb(hex);
  if (!rgb) return { ok: false, message: "颜色格式无效" };
  const normalized = rgbToHex(rgb.r, rgb.g, rgb.b);
  const comm = await api.commSend(ASSET_ID, "COLOR_PICKED", {
    color: {
      hex: normalized,
      r: rgb.r,
      g: rgb.g,
      b: rgb.b,
      a: 255,
      source: "asset-library",
      name,
    },
    source: "asset-library",
    name,
  });
  return {
    ok: !!comm?.ok,
    message: comm?.message,
    delivered: comm?.delivered,
  };
}

/** 把一张素材图片加入参考图画布（ASSET_ADD_TO_REFERENCE_BOARD）。 */
export async function sendAssetToReferenceBoard(asset: {
  id: string;
  name: string;
  source?: string;
  author?: string;
  authorUrl?: string;
  pageUrl?: string;
  license?: string;
}): Promise<SendResult> {
  const orig = await al<{ dataUrl: string }>("asset.original", { id: asset.id }, 30000);
  const comm = await api.commSend(ASSET_ID, "ASSET_ADD_TO_REFERENCE_BOARD", {
    dataUrl: orig.dataUrl,
    name: asset.name,
    source: asset.source,
    author: asset.author,
    authorUrl: asset.authorUrl,
    pageUrl: asset.pageUrl,
    license: asset.license,
  });
  return { ok: !!comm?.ok, message: comm?.message, delivered: comm?.delivered };
}