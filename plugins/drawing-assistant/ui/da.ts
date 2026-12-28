// Drawing Assistant plugin → its own backend RPC helpers.
import { api } from "@/plugin-sdk";

export const DA_PLUGIN_ID = "com.artkit.drawing-assistant";

export type GridMode = "none" | "grid" | "thirds" | "center";

export interface Board {
  id: string;
  name: string;
  gridMode: string;
  gridSize: number;
  guides: boolean;
  bgOpacity: number;
  canvasW: number;
  canvasH: number;
  createdAt: number;
  updatedAt: number;
  itemCount: number;
}

export interface BoardItem {
  id: string;
  boardId: string;
  title: string;
  author: string;
  pageUrl: string;
  assetPath: string;
  width: number;
  height: number;
  x: number;
  y: number;
  scale: number;
  rotation: number;
  flipH: boolean;
  flipV: boolean;
  opacity: number;
  z: number;
  createdAt: number;
  dataUrl?: string | null;
}

export interface BoardPatch {
  name?: string;
  gridMode?: GridMode;
  gridSize?: number;
  guides?: boolean;
  bgOpacity?: number;
  canvasW?: number;
  canvasH?: number;
}

export interface ItemPatch {
  x?: number;
  y?: number;
  scale?: number;
  rotation?: number;
  flipH?: boolean;
  flipV?: boolean;
  opacity?: number;
  z?: number;
}

/** 单图悬浮窗口记录（`float` 视图）。 */
export interface FloatItem {
  id: string;
  title: string;
  author: string;
  pageUrl: string;
  assetPath: string;
  width: number;
  height: number;
  opacity: number;
  scale: number;
  rotation: number;
  flipH: boolean;
  flipV: boolean;
  locked: boolean;
  alwaysOnTop: boolean;
  clickThrough: boolean;
  winX: number | null;
  winY: number | null;
  winW: number | null;
  winH: number | null;
  createdAt: number;
  updatedAt: number;
  closedAt: number | null;
  dataUrl?: string | null;
}

export interface FloatPatch {
  title?: string;
  opacity?: number;
  scale?: number;
  rotation?: number;
  flipH?: boolean;
  flipV?: boolean;
  locked?: boolean;
  alwaysOnTop?: boolean;
  clickThrough?: boolean;
  winX?: number;
  winY?: number;
  winW?: number;
  winH?: number;
}

/** 绘画辅助线（独立透明覆盖层）设置。 */
export interface GuidesConfig {
  visible: boolean;
  color: string;
  opacity: number;
  thickness: number;
  locked: boolean;
  /** "all" | "primary" | "m<index>" */
  display: string;
  grid: { enabled: boolean; size: number };
  thirds: { enabled: boolean };
  center: { enabled: boolean };
  diagonal: { enabled: boolean };
  golden: { enabled: boolean };
  horizontal: { enabled: boolean; pos: number };
  vertical: { enabled: boolean; pos: number };
  symmetry: { enabled: boolean; axis: "v" | "h" | "both" };
  parallel: { enabled: boolean; count: number; angle: number; spacing: number; offset: number };
  custom: { enabled: boolean; angle: number; offset: number };
  ruler: { enabled: boolean; edges: "top" | "left" | "both" };
}

export type GuidesPatch = { [K in keyof GuidesConfig]?: GuidesConfig[K] extends object ? Partial<GuidesConfig[K]> : GuidesConfig[K] };

/** 辅助标记颜色：由取色器通过功能总线（COLOR_MARKER_SET / COLOR_INJECTION_COMPLETED）设置。 */
export interface MarkerColor {
  hex: string;
  name?: string;
  source?: string;
  action?: string;
  from?: string;
  at?: number;
}

export interface StatsOverview {
  boards: number;
  items: number;
  floatsActive: number;
  floatsClosed: number;
  lastBoardId: string | null;
  lastComm: { from?: string; boardId?: string; mode?: string; count?: number; at?: number; ids?: string[] } | null;
  markerColor?: MarkerColor | null;
  guidesVisible?: boolean;
}

export const da = {
  invoke: <T = unknown>(method: string, params?: unknown, timeoutMs?: number) =>
    api.pluginInvoke<T>(DA_PLUGIN_ID, method, params, timeoutMs),
  stats: () => da.invoke<StatsOverview>("stats.overview"),
  listBoards: () => da.invoke<{ boards: Board[] }>("board.list"),
  createBoard: (name?: string) => da.invoke<Board>("board.create", name ? { name } : {}),
  getBoard: (id: string) => da.invoke<{ board: Board; items: BoardItem[] }>("board.get", { id }, 60_000),
  updateBoard: (id: string, patch: BoardPatch) => da.invoke<Board>("board.update", { id, patch }),
  deleteBoard: (id: string) => da.invoke("board.delete", { id }),
  updateItem: (boardId: string, itemId: string, patch: ItemPatch) =>
    da.invoke<BoardItem>("board.updateItem", { boardId, itemId, patch }),
  removeItem: (boardId: string, itemId: string) => da.invoke("board.removeItem", { boardId, itemId }),
  saveLayout: (id: string) => da.invoke<{ ok: boolean; savedAt: number }>("board.saveLayout", { id }),
  getMarker: () => da.invoke<{ color: MarkerColor | null }>("marker.get"),
  setMarker: (hex: string) => da.invoke<{ ok: boolean; color: MarkerColor }>("marker.set", { color: { hex } }),
  clearMarker: () => da.invoke<{ ok: boolean }>("marker.clear"),
  // —— 单图悬浮窗口 ——
  floatList: (includeClosed = false, limit = 80) =>
    da.invoke<{ floats: FloatItem[] }>("float.list", { includeClosed, limit }, 30_000),
  floatGet: (id: string) => da.invoke<{ float: FloatItem }>("float.get", { id }, 30_000),
  floatUpdate: (id: string, patch: FloatPatch) => da.invoke<FloatItem>("float.update", { id, patch }),
  floatClose: (id: string) => da.invoke<{ ok: boolean; float: FloatItem | null }>("float.close", { id }),
  floatRestore: (id: string) => da.invoke<FloatItem>("float.restore", { id }),
  floatDelete: (id: string) => da.invoke<{ ok: boolean }>("float.delete", { id }),
  floatTakePending: () => da.invoke<{ ids: string[] }>("float.takePending"),
  // —— 绘画辅助线设置 ——
  guidesGet: () => da.invoke<{ guides: GuidesConfig }>("guides.get"),
  guidesSet: (patch: GuidesPatch) => da.invoke<{ guides: GuidesConfig }>("guides.set", { patch }),
  guidesReset: () => da.invoke<{ guides: GuidesConfig }>("guides.reset"),
};