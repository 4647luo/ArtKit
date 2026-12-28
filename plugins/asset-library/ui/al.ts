// 素材库功能前端 API / 类型 / 工具函数。
import { api, errText as apiErrText } from "@/plugin-sdk";

export const ASSET_ID = "com.artkit.asset-library";
export const REFERENCE_ID = "com.artkit.reference-finder";
export const IMAGE_EXTENSIONS = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg"];

export async function al<T = unknown>(method: string, params?: unknown, timeoutMs?: number): Promise<T> {
  return (await api.pluginInvoke<unknown>(ASSET_ID, method, params ?? {}, timeoutMs)) as T;
}

export function errText(e: unknown): string {
  return apiErrText(e);
}

export interface AssetMeta {
  id: string;
  name: string;
  note: string;
  mime: string;
  ext: string;
  width: number;
  height: number;
  bytes: number;
  folderId: number | null;
  favorite: boolean;
  rating: number;
  tags: string[];
  projectIds: number[];
  source: string;
  sourceUrl: string;
  author: string;
  authorUrl: string;
  pageUrl: string;
  license: string;
  importedFrom: string;
  createdAt: number;
  updatedAt: number;
  hasThumb: boolean;
}

export interface FolderInfo {
  id: number;
  name: string;
  parentId: number | null;
  count: number;
}

export interface TagInfo {
  id: number;
  name: string;
  count: number;
}

export interface ProjectInfo {
  id: number;
  name: string;
  description: string;
  count: number;
}

export interface Stats {
  total: number;
  uncategorized: number;
  favorites: number;
}

export interface Taxonomy {
  folders: FolderInfo[];
  tags: TagInfo[];
  projects: ProjectInfo[];
  stats: Stats;
}

export interface QueryParams {
  search?: string;
  folderId?: number;
  uncategorized?: boolean;
  favorite?: boolean;
  minRating?: number;
  projectId?: number;
  tagId?: number;
  quick?: "all" | "recent" | "uncategorized" | "favorites";
  sort?: string;
  limit?: number;
  offset?: number;
}

export interface QueryResult {
  items: AssetMeta[];
  total: number;
  offset: number;
  limit: number;
}

export interface ImportOptions {
  folderId: number | null;
  tags: string[];
  note: string;
  source: string;
  sourceUrl: string;
  author: string;
  authorUrl: string;
  pageUrl: string;
  license: string;
}

export interface ImportPathsResult {
  items: AssetMeta[];
  imported: number;
  duplicates: number;
  errors: Array<{ path: string; error: string }>;
}

export interface AssetPatch {
  name?: string;
  note?: string;
  folderId?: number;
  tags?: string[];
  projectIds?: number[];
  favorite?: boolean;
  rating?: number;
  source?: string;
  sourceUrl?: string;
  author?: string;
  authorUrl?: string;
  pageUrl?: string;
  license?: string;
}

export interface BatchPatch {
  folderId?: number;
  addTags?: string[];
  favorite?: boolean;
  rating?: number;
  projectId?: number;
  removeProjectId?: number;
}

/** 导入队列条目：本地路径（文件选择 / 系统拖拽）或 dataURL（HTML5 拖拽兜底）。 */
export interface ImportInput {
  kind: "path" | "data";
  path?: string;
  dataUrl?: string;
  name?: string;
}

export const EMPTY_TAXONOMY: Taxonomy = {
  folders: [],
  tags: [],
  projects: [],
  stats: { total: 0, uncategorized: 0, favorites: 0 },
};

export const EMPTY_IMPORT_OPTIONS: ImportOptions = {
  folderId: null,
  tags: [],
  note: "",
  source: "",
  sourceUrl: "",
  author: "",
  authorUrl: "",
  pageUrl: "",
  license: "",
};

export function parseTags(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of text.split(/[,，、;\n]/)) {
    const t = raw.trim().slice(0, 30);
    if (!t) continue;
    const key = t.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(t);
  }
  return out.slice(0, 24);
}

export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0 B";
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${(n / 1024).toFixed(0)} KB`;
  return `${(n / 1048576).toFixed(2)} MB`;
}

export function formatTime(ms: number): string {
  if (!ms) return "";
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

export function folderPath(folders: FolderInfo[], id: number | null): string {
  if (id == null) return "未分类";
  const byId = new Map(folders.map((f) => [f.id, f]));
  const parts: string[] = [];
  const seen = new Set<number>();
  let cur = byId.get(id);
  while (cur && !seen.has(cur.id)) {
    seen.add(cur.id);
    parts.unshift(cur.name);
    cur = cur.parentId != null ? byId.get(cur.parentId) : undefined;
  }
  return parts.length ? parts.join(" / ") : "未分类";
}

export interface FolderTreeNode extends FolderInfo {
  children: FolderTreeNode[];
  depth: number;
}

/** 把后端返回的扁平分类列表组装成多级树（ORDER BY name 保持每层按名称排序）。 */
export function buildFolderTree(folders: FolderInfo[]): FolderTreeNode[] {
  const map = new Map<number, FolderTreeNode>();
  for (const f of folders) map.set(f.id, { ...f, children: [], depth: 0 });
  const roots: FolderTreeNode[] = [];
  for (const node of map.values()) {
    const parent = node.parentId != null ? map.get(node.parentId) : undefined;
    if (parent) parent.children.push(node);
    else roots.push(node);
  }
  const sortRec = (nodes: FolderTreeNode[], depth: number) => {
    nodes.sort((a, b) => a.name.localeCompare(b.name, "zh-Hans-CN"));
    for (const n of nodes) {
      n.depth = depth;
      sortRec(n.children, depth + 1);
    }
  };
  sortRec(roots, 0);
  return roots;
}

export function flattenFolders(folders: FolderInfo[]): Array<FolderInfo & { depth: number }> {
  const out: Array<FolderInfo & { depth: number }> = [];
  const walk = (nodes: FolderTreeNode[]) => {
    for (const n of nodes) {
      out.push({ id: n.id, name: n.name, parentId: n.parentId, count: n.count, depth: n.depth });
      walk(n.children);
    }
  };
  walk(buildFolderTree(folders));
  return out;
}

export function isImagePath(p: string): boolean {
  const clean = p.trim().toLowerCase();
  return IMAGE_EXTENSIONS.some((ext) => clean.endsWith(`.${ext}`));
}

export function fileToDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const fr = new FileReader();
    fr.onload = () => resolve(String(fr.result ?? ""));
    fr.onerror = () => reject(fr.error ?? new Error("读取图片失败"));
    fr.readAsDataURL(file);
  });
}