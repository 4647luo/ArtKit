/** 找参考功能的前端公共 API：搜索后端 RPC、搜索类型与快捷搜索弹窗。 */

import { api } from "@/plugin-sdk";

/** 找参考功能 ID。 */
export const REFERENCE_ID = "com.artkit.reference-finder";
/** 快捷搜索弹窗视图名（在找参考功能下注册为 `${REFERENCE_ID}:search`）。 */
export const SEARCH_VIEW = "search";
export const SEARCH_KEY = "search";

/** 调用找参考功能后端；在线搜索 / 拉取大图可能超过默认 12 秒，调用方可用 timeoutMs 单独放宽。 */
export async function rb<T = unknown>(method: string, params?: unknown, timeoutMs?: number): Promise<T> {
  return (await api.pluginInvoke<unknown>(REFERENCE_ID, method, params ?? {}, timeoutMs)) as T;
}

/* ------------------------------- 在线搜图类型 ------------------------------- */

export interface SearchItem {
  id: string;
  source: string;
  sourceName: string;
  title: string;
  author: string;
  authorUrl: string;
  pageUrl: string;
  width: number;
  height: number;
  license: string;
  thumbUrl: string;
  thumbDataUrl: string;
  previewUrl: string;
  addUrl: string;
}

export interface SearchError {
  source: string;
  sourceName: string;
  message: string;
  needsProxy?: boolean;
  externalUrl?: string;
}

export interface SearchResponse {
  query: string;
  page: number;
  items: SearchItem[];
  errors: SearchError[];
  hasMore: boolean;
  perSource: number;
  filterAi?: boolean;
  safeMode?: boolean;
  filtered?: { ai?: number };
  externalUrls?: { huaban?: string; pinterest?: string };
}

export interface CustomSource {
  id: string;
  name: string;
  url: string;
  enabled: boolean;
}

export interface SearchSourceEntry {
  id: string;
  slug?: string;
  name: string;
  kind: "builtin" | "custom";
  enabled: boolean;
  needsProxy?: boolean;
  url?: string;
  externalUrl?: string;
}

export interface SearchSettings {
  enabled: { huaban?: boolean; pinterest?: boolean; pixiv?: boolean };
  sources: SearchSourceEntry[];
  custom: CustomSource[];
  externalUrls?: { huaban?: string; pinterest?: string; pixiv?: string };
  pinterestNeedsProxy?: boolean;
  pageSize: number;
  filterAi?: boolean;
  recommend?: boolean;
  safeMode?: boolean;
}

/** 把 `{query}` / `{page}` 模板替换为实际搜索参数（用于外部浏览器打开）。 */
export function fillSearchTemplate(tpl: string, query: string, page = 1): string {
  return (tpl || "")
    .replaceAll("{query}", encodeURIComponent(query.trim()))
    .replaceAll("{page}", String(Math.max(1, page)));
}

/** 打开快捷搜索弹窗（与主窗口的「找参考」使用同一套搜索界面）。 */
export async function openSearchPopup(): Promise<void> {
  await api.pluginWindowOpen(REFERENCE_ID, SEARCH_VIEW, {}, {
    key: SEARCH_KEY,
    width: 660,
    height: 92,
    minWidth: 520,
    minHeight: 86,
    decorations: false,
    transparent: true,
    backdrop: true,
    resizable: false,
    alwaysOnTop: true,
    skipTaskbar: false,
    focused: true,
  });
}