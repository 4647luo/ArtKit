/** 参考画布功能的前端公共 API：画布后端 RPC、窗口打开、图片读取与类型。 */

import { api } from "@/plugin-sdk";

export const BOARD_ID = "com.artkit.reference-board";
/** 多图参考画布浮窗视图名（在参考画布功能下注册为 `${BOARD_ID}:board`）。 */
export const BOARD_VIEW = "board";
/** 多图参考画布浮窗 key（同一时间只保留一个参考图画布浮窗）。 */
export const BOARD_KEY = "main";
/** 单张图片悬浮窗视图名（在参考画布功能下注册为 `${BOARD_ID}:single`）。 */
export const SINGLE_VIEW = "single";

/** 调用参考画布功能后端。 */
export async function boardRpc<T = unknown>(method: string, params?: unknown, timeoutMs?: number): Promise<T> {
  return (await api.pluginInvoke<unknown>(BOARD_ID, method, params ?? {}, timeoutMs)) as T;
}

export interface BoardItem {
  id: string;
  file: string;
  name: string;
  mime: string;
  width: number;
  height: number;
  x: number;
  y: number;
  scale: number;
  z: number;
  dataUrl: string;
  /** 在线搜图加入画布时附带的来源信息；本地导入 / 粘贴的图片为空字符串或 undefined。 */
  source?: string;
  author?: string;
  authorUrl?: string;
  pageUrl?: string;
  license?: string;
}

/** 找参考结果加入画布所需的最小字段，避免参考画布反向依赖找参考内部类型。 */
export interface RemoteBoardImageInput {
  source: string;
  sourceName: string;
  title: string;
  author: string;
  authorUrl: string;
  pageUrl: string;
  license: string;
  thumbUrl: string;
  previewUrl: string;
  addUrl: string;
}

/** 单图浮窗 key：仅使用宿主允许的字母数字、-、_。 */
export function singleWindowKey(itemId: string): string {
  return "single-" + itemId.replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 80);
}

/** 把一条在线搜索结果下载并加入参考画布（保留作者 / 来源 / 作品页 / 许可）。 */
export async function addSearchItemToBoard(it: RemoteBoardImageInput): Promise<BoardItem> {
  const res = await boardRpc<{ item: BoardItem }>(
    "board.addRemoteImage",
    {
      source: it.source,
      url: it.addUrl || it.previewUrl || it.thumbUrl,
      fallbackUrl: it.thumbUrl || "",
      name: it.title || it.sourceName,
      author: it.author || "",
      authorUrl: it.authorUrl || "",
      pageUrl: it.pageUrl || "",
      license: it.license || "",
    },
    90000,
  );
  return res.item;
}

/** 为画布中已有的一张图片打开单图悬浮窗。 */
export async function openSingleBoardItemWindow(item: BoardItem): Promise<void> {
  await api.pluginWindowOpen(BOARD_ID, SINGLE_VIEW, {}, {
    key: singleWindowKey(item.id),
    width: 420,
    height: 520,
    minWidth: 160,
    minHeight: 160,
    decorations: true,
    transparent: false,
    resizable: true,
    alwaysOnTop: true,
    skipTaskbar: false,
    focused: true,
  });
}

/** 打开单张图片悬浮窗（会先确保图片已在参考画布中，再按图片 id 复用同一窗口）。 */
export async function openSingleImageWindow(item: RemoteBoardImageInput): Promise<void> {
  const boardItem = await addSearchItemToBoard(item);
  await openSingleBoardItemWindow(boardItem);
}

/** 打开多图参考画布浮窗（整块画布显示在独立窗口中）。 */
export async function openBoardWindow(alwaysOnTop = true): Promise<void> {
  await api.pluginWindowOpen(BOARD_ID, BOARD_VIEW, {}, {
    key: BOARD_KEY,
    width: 640,
    height: 460,
    minWidth: 280,
    minHeight: 200,
    decorations: true,
    transparent: false,
    resizable: true,
    alwaysOnTop,
    skipTaskbar: false,
    focused: true,
  });
}

export interface BoardView {
  zoom: number;
  panX: number;
  panY: number;
}

export interface BoardWindowRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface BoardSnapshot {
  items: BoardItem[];
  view: BoardView;
  opacity: number;
  alwaysOnTop: boolean;
  window: BoardWindowRect | null;
  boardId?: string;
  boardName?: string;
  /** 布局修订号：保存布局时带回，用于检测其它窗口的并发修改。 */
  rev?: number;
}

/** 轻量画布快照：不含 dataUrl，用于焦点同步 / 单图窗定位，避免整板原图反复走 IPC。 */
export type BoardMetaItem = Omit<BoardItem, "dataUrl">;
export interface BoardMetaSnapshot {
  items: BoardMetaItem[];
  view: BoardView;
  opacity: number;
  alwaysOnTop: boolean;
  window: BoardWindowRect | null;
  boardId?: string;
  boardName?: string;
  warning?: string | null;
  rev?: number;
}

/** 按图片 id 单独读取一张原图的 data URL。 */
export async function fetchBoardImage(id: string): Promise<string> {
  const res = await boardRpc<{ dataUrl?: string }>("board.getImage", { id }, 15000);
  if (!res?.dataUrl) throw new Error("图片文件不存在");
  return res.dataUrl;
}

export interface BoardMeta {
  id: string;
  name: string;
  itemCount: number;
  createdAt: number;
  updatedAt: number;
  active: boolean;
}

export interface BoardListResult {
  activeId: string;
  boards: BoardMeta[];
}

export const DEFAULT_VIEW: BoardView = { zoom: 1, panX: 0, panY: 0 };
export const IMAGE_EXTENSIONS = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg"];

export function isImagePath(p: string): boolean {
  const clean = p.trim().toLowerCase();
  return IMAGE_EXTENSIONS.some((ext) => clean.endsWith(`.${ext}`));
}

/** 读取剪贴板事件里的图片文件（或本机图片路径）。 */
export function extractClipboardImage(e: ClipboardEvent): { file?: File; path?: string } | null {
  const cd = e.clipboardData;
  if (!cd) return null;
  for (const item of Array.from(cd.items ?? [])) {
    if (item.kind === "file" && item.type.startsWith("image/")) {
      const file = item.getAsFile();
      if (file) return { file };
    }
  }
  const text = cd.getData("text/plain")?.trim() ?? "";
  if (text && text.length < 520 && !text.includes("\n") && isImagePath(text)) {
    return { path: text.replace(/^file:\/\/\//i, "") };
  }
  return null;
}

export function fileToDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const fr = new FileReader();
    fr.onload = () => resolve(String(fr.result ?? ""));
    fr.onerror = () => reject(fr.error ?? new Error("读取图片失败"));
    fr.readAsDataURL(file);
  });
}