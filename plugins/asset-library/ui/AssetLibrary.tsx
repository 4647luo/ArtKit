// ArtKit 独立本地素材库：收集 / 分类 / 搜索 / 浏览 / 复用参考素材。
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { listen } from "@tauri-apps/api/event";
import {
  GalleryVerticalEnd,
  ImagePlus,
  LayoutGrid,
  LibraryBig,
  Loader2,
  RefreshCw,
  Search,
  Upload,
  X,
} from "lucide-react";
import { Button, ConfirmDialog, Modal, Select } from "@/plugin-sdk";
import { api } from "@/plugin-sdk";
import type { CommEvent } from "@/plugin-sdk";
import { AssetCard } from "./AssetCard";
import { AssetDetail } from "./AssetDetail";
import { BatchDialog, TextDialog, type BatchDialogKind } from "./LibraryDialogs";
import { LibrarySidebar, type Scope } from "./LibrarySidebar";
import {
  ASSET_ID,
  EMPTY_IMPORT_OPTIONS,
  EMPTY_TAXONOMY,
  IMAGE_EXTENSIONS,
  al,
  errText,
  fileToDataUrl,
  folderPath,
  isImagePath,
  parseTags,
  type AssetMeta,
  type FolderInfo,
  type ImportInput,
  type ImportOptions,
  type ImportPathsResult,
  type ProjectInfo,
  type QueryParams,
  type QueryResult,
  type TagInfo,
  type Taxonomy,
} from "./al";

type ConfirmState = {
  title: string;
  message: React.ReactNode;
  confirmLabel: string;
  danger?: boolean;
  onConfirm: () => Promise<void>;
};

function folderSubtreeIds(folders: FolderInfo[], rootId: number): Set<number> {
  const out = new Set<number>([rootId]);
  let grew = true;
  while (grew) {
    grew = false;
    for (const f of folders) {
      if (f.parentId != null && out.has(f.parentId) && !out.has(f.id)) {
        out.add(f.id);
        grew = true;
      }
    }
  }
  return out;
}

/** 缩略图失败后的重试间隔：避免失败缓存永久拦住重试，同时不自动高频重试。 */
const THUMB_RETRY_MS = 20_000;

export function AssetLibraryView() {
  const [taxonomy, setTaxonomy] = useState<Taxonomy>(EMPTY_TAXONOMY);
  const [scope, setScope] = useState<Scope>({ kind: "all" });
  const [searchInput, setSearchInput] = useState("");
  const [search, setSearch] = useState("");
  const [sort, setSort] = useState("newest");
  const [minRating, setMinRating] = useState(0);
  const [viewMode, setViewMode] = useState<"grid" | "masonry">("grid");
  const [limit, setLimit] = useState(300);

  const [items, setItems] = useState<AssetMeta[]>([]);
  const [total, setTotal] = useState(0);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [thumbs, setThumbs] = useState<Record<string, string>>({});
  const thumbsRef = useRef(thumbs);
  const itemsRef = useRef<AssetMeta[]>([]);
  const inflightRef = useRef<Set<string>>(new Set());
  const failedThumbsRef = useRef<Map<string, number>>(new Map());

  // 同步维护 thumbsRef，避免子卡片 effect 先于父级同步 effect 执行时读到旧缓存而漏掉重试。
  const updateThumbs = useCallback(
    (updater: (prev: Record<string, string>) => Record<string, string>) => {
      setThumbs((prevState) => {
        const next = updater(prevState);
        if (next !== prevState) thumbsRef.current = next;
        return next;
      });
    },
    [],
  );

  const [detailId, setDetailId] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [picking, setPicking] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [storageInfo, setStorageInfo] = useState<{ root: string; configured: boolean } | null>(null);
  const [storageOpen, setStorageOpen] = useState(false);
  const [storageBusy, setStorageBusy] = useState(false);
  const pendingImportRef = useRef<ImportInput[] | null>(null);
  const lastSelectedRef = useRef<string | null>(null);

  const [notice, setNotice] = useState<{ text: string; error?: boolean } | null>(null);
  const noticeTimer = useRef<number | null>(null);

  // 分类 / 标签 / 项目编辑弹窗
  const [folderDlg, setFolderDlg] = useState<{ mode: "create"; parentId: number | null } | { mode: "rename"; id: number } | null>(null);
  const [folderName, setFolderName] = useState("");
  const [tagDlg, setTagDlg] = useState<{ mode: "create" } | { mode: "rename"; id: number } | null>(null);
  const [tagName, setTagName] = useState("");
  const [projectDlg, setProjectDlg] = useState<{ mode: "create" } | { mode: "edit"; id: number } | null>(null);
  const [projectName, setProjectName] = useState("");
  const [projectDesc, setProjectDesc] = useState("");
  const [taxonomyBusy, setTaxonomyBusy] = useState(false);

  const [batchKind, setBatchKind] = useState<BatchDialogKind>(null);
  const [batchBusy, setBatchBusy] = useState(false);
  const [confirm, setConfirm] = useState<ConfirmState | null>(null);
  const [confirmBusy, setConfirmBusy] = useState(false);

  useEffect(() => {
    thumbsRef.current = thumbs;
  }, [thumbs]);

  // 只保留当前列表可见条目的缩略图与失败记录，切换文件夹/搜索/筛选后释放旧的 base64 内存。
  useEffect(() => {
    itemsRef.current = items;
    const ids = new Set(items.map((it) => it.id));
    for (const id of [...failedThumbsRef.current.keys()]) {
      if (!ids.has(id)) failedThumbsRef.current.delete(id);
    }
    updateThumbs((prev) => {
      const keys = Object.keys(prev);
      if (keys.every((k) => ids.has(k))) return prev;
      const next: Record<string, string> = {};
      for (const k of keys) {
        if (ids.has(k)) next[k] = prev[k];
      }
      return next;
    });
  }, [items]);

  const refreshSeqRef = useRef(0);

  const notify = useCallback((text: string, error = false) => {
    setNotice({ text, error });
    if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => setNotice(null), 5000);
  }, []);

  useEffect(() => {
    return () => {
      if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    };
  }, []);

  // 搜索输入防抖
  useEffect(() => {
    const t = window.setTimeout(() => setSearch(searchInput.trim()), 260);
    return () => window.clearTimeout(t);
  }, [searchInput]);

  // 筛选条件变化时回到第一页并清空选择
  useEffect(() => {
    setSelectedIds(new Set());
    setLimit(300);
  }, [scope, search, sort, minRating]);

  const refreshAll = useCallback(async () => {
    const seq = ++refreshSeqRef.current;
    try {
      setLoadError(null);
      const q: QueryParams = { sort, limit };
      if (search) q.search = search;
      if (minRating > 0) q.minRating = minRating;
      if (scope.kind === "folder") q.folderId = scope.id;
      else if (scope.kind === "tag") q.tagId = scope.id;
      else if (scope.kind === "project") q.projectId = scope.id;
      else q.quick = scope.kind;
      const [tax, res] = await Promise.all([
        al<Taxonomy>("library.taxonomy"),
        al<QueryResult>("library.query", q),
      ]);
      if (seq !== refreshSeqRef.current) return;
      setTaxonomy(tax);
      setItems(res.items ?? []);
      setTotal(res.total ?? 0);
      // 刷新/重新查询时清除失败缓存，让可见卡片重新尝试加载缩略图。
      failedThumbsRef.current.clear();
      updateThumbs((prev) => {
        const next: Record<string, string> = {};
        let changed = false;
        for (const [k, v] of Object.entries(prev)) {
          if (v === "") changed = true;
          else next[k] = v;
        }
        return changed ? next : prev;
      });
      setSelectedIds((prev) => {
        if (!prev.size) return prev;
        const valid = new Set((res.items ?? []).map((a: AssetMeta) => a.id));
        const next = new Set<string>();
        prev.forEach((id) => {
          if (valid.has(id)) next.add(id);
        });
        return next;
      });
    } catch (e) {
      if (seq === refreshSeqRef.current) setLoadError(errText(e));
    } finally {
      if (seq === refreshSeqRef.current) setLoading(false);
    }
  }, [scope, search, sort, minRating, limit]);

  useEffect(() => {
    void refreshAll();
  }, [refreshAll]);

  const ensureThumb = useCallback((id: string) => {
    if (thumbsRef.current[id] !== undefined) return;
    if (inflightRef.current.has(id)) return;
    const failedAt = failedThumbsRef.current.get(id);
    if (failedAt && Date.now() - failedAt < THUMB_RETRY_MS) {
      // 冷却期内不重复请求，但要恢复失败占位，避免卡片停在加载中。
      updateThumbs((prev) => (prev[id] === "" ? prev : { ...prev, [id]: "" }));
      return;
    }
    failedThumbsRef.current.delete(id);
    inflightRef.current.add(id);
    void al<{ dataUrl: string }>("asset.thumb", { id }, 30000)
      .then((res) => {
        // 切换文件夹/筛选后不再回填旧条目，避免把已离开列表的图片数据继续留在内存里。
        if (!itemsRef.current.some((it) => it.id === id)) return;
        const dataUrl = res?.dataUrl || "";
        if (dataUrl) failedThumbsRef.current.delete(id);
        else failedThumbsRef.current.set(id, Date.now());
        updateThumbs((prev) => ({ ...prev, [id]: dataUrl }));
      })
      .catch(() => {
        if (!itemsRef.current.some((it) => it.id === id)) return;
        failedThumbsRef.current.set(id, Date.now());
        updateThumbs((prev) => ({ ...prev, [id]: "" }));
      })
      .finally(() => inflightRef.current.delete(id));
  }, []);

  const openDetail = useCallback((id: string) => setDetailId(id), []);

  const toggleSelect = useCallback(
    (id: string, range?: boolean) => {
      setSelectedIds((prev) => {
        const next = new Set(prev);
        if (range && lastSelectedRef.current && lastSelectedRef.current !== id) {
          const ids = items.map((x) => x.id);
          const a = ids.indexOf(lastSelectedRef.current);
          const b = ids.indexOf(id);
          if (a >= 0 && b >= 0) {
            const [lo, hi] = a < b ? [a, b] : [b, a];
            const turnOn = !prev.has(id);
            for (let i = lo; i <= hi; i++) {
              if (turnOn) next.add(ids[i]);
              else next.delete(ids[i]);
            }
            lastSelectedRef.current = id;
            return next;
          }
        }
        if (next.has(id)) next.delete(id);
        else next.add(id);
        lastSelectedRef.current = id;
        return next;
      });
    },
    [items],
  );

  // 首次使用素材库：检查是否已选择保存位置；全新空库必须先选目录。
  useEffect(() => {
    void al<{ root: string; configured: boolean }>("library.storage")
      .then((info) => {
        setStorageInfo(info);
        if (!info.configured) setStorageOpen(true);
      })
      .catch(() => undefined);
  }, []);

  // 直接导入：不弹分类/标签选择框；当前在哪个分类就导入到哪个分类，在标签下就自动打上该标签。
  const runImport = useCallback(
    async (inputs: ImportInput[]) => {
      if (!inputs.length || importing) return;
      setImporting(true);
      try {
        const folderId = scope.kind === "folder" ? scope.id : null;
        const tagName = scope.kind === "tag" ? taxonomy.tags.find((t) => t.id === scope.id)?.name : undefined;
        const options: ImportOptions = {
          ...EMPTY_IMPORT_OPTIONS,
          folderId,
          tags: tagName ? [tagName] : [],
        };
        let imported = 0;
        let duplicates = 0;
        let failed = 0;
        let firstError: string | undefined;
        const pathInputs = inputs.filter((i) => i.kind === "path" && i.path);
        if (pathInputs.length) {
          const res = await al<ImportPathsResult>(
            "asset.importPaths",
            { paths: pathInputs.map((i) => i.path), options },
            120000,
          );
          imported += res.imported ?? 0;
          duplicates += res.duplicates ?? 0;
          for (const e of res.errors ?? []) {
            failed += 1;
            if (!firstError) firstError = `${e.path.split(/[\\/]/).pop() ?? "文件"}：${e.error}`;
          }
        }
        for (const item of inputs.filter((i) => i.kind === "data" && i.dataUrl)) {
          try {
            const res = await al<{ asset: { id: string }; duplicate: boolean }>(
              "asset.importData",
              { dataUrl: item.dataUrl, name: item.name ?? "", options, importedFrom: "local-drop" },
              120000,
            );
            if (res.duplicate) duplicates += 1;
            else imported += 1;
          } catch (e) {
            failed += 1;
            if (!firstError) firstError = `${item.name ?? "拖入的图片"}：${errText(e)}`;
          }
        }
        const parts: string[] = [];
        if (imported) parts.push(`已导入 ${imported} 张${folderId != null || tagName ? `到「${tagName ?? folderNameOf(folderId)}」` : ""}`);
        if (duplicates) parts.push(`${duplicates} 张已存在`);
        if (failed) parts.push(`${failed} 张失败`);
        notify(`导入完成：${parts.join("，") || "没有变化"}${firstError ? `（${firstError}）` : ""}`, failed > 0 && imported === 0);
        await refreshAll();
      } catch (e) {
        notify(`导入失败：${errText(e)}`, true);
      } finally {
        setImporting(false);
      }
    },
    [importing, scope, taxonomy.tags, notify, refreshAll],
  );

  const queueImport = useCallback(
    (inputs: ImportInput[]) => {
      if (!inputs.length) return;
      if (storageInfo && !storageInfo.configured) {
        pendingImportRef.current = inputs;
        setStorageOpen(true);
        return;
      }
      void runImport(inputs);
    },
    [storageInfo, runImport],
  );

  const chooseStorageRoot = async () => {
    if (storageBusy) return;
    setStorageBusy(true);
    try {
      const dir = await api.dialogOpenFolder("选择素材库保存图片的位置");
      if (!dir) return;
      const info = await al<{ root: string; configured: boolean }>("library.setStorageRoot", { root: dir });
      setStorageInfo(info);
      setStorageOpen(false);
      notify(`素材保存位置已设置：${info.root}`);
      const pending = pendingImportRef.current;
      pendingImportRef.current = null;
      if (pending) void runImport(pending);
    } catch (e) {
      notify(`设置保存位置失败：${errText(e)}`, true);
    } finally {
      setStorageBusy(false);
    }
  };

  const pickFiles = async () => {
    if (picking) return;
    setPicking(true);
    try {
      const files = await api.dialogOpenFiles("选择图片导入素材库", IMAGE_EXTENSIONS);
      if (files && files.length) {
        queueImport(files.map((p) => ({ kind: "path" as const, path: p, name: p.split(/[\\/]/).pop() })));
      }
    } catch (e) {
      notify(`选择文件失败：${errText(e)}`, true);
    } finally {
      setPicking(false);
    }
  };

  // 系统级拖拽（Tauri 原生路径）
  useEffect(() => {
    let off: (() => void) | undefined;
    let disposed = false;
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        const p = event.payload;
        if (p.type === "enter" || p.type === "over") {
          setDragOver(true);
        } else if (p.type === "leave") {
          setDragOver(false);
        } else if (p.type === "drop") {
          setDragOver(false);
          const all = p.paths ?? [];
          const paths = all.filter(isImagePath);
          if (paths.length) {
            queueImport(paths.map((path) => ({ kind: "path" as const, path, name: path.split(/[\\/]/).pop() })));
          } else if (all.length) {
            notify("仅支持拖入图片文件（PNG / JPG / WebP / GIF / BMP / SVG）", true);
          }
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else off = fn;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      off?.();
    };
  }, [queueImport, notify]);

  // 来源：参考画布「存入素材库」总线消息到达后自动刷新
  useEffect(() => {
    let off: (() => void) | undefined;
    let disposed = false;
    void listen<CommEvent>("artkit://comm-message", (e) => {
      const p = e.payload;
      if (!p) return;
      if (p.targetPluginId === ASSET_ID && p.action === "ASSET_SAVE_FROM_BOARD") {
        void refreshAll();
        notify("已从参考画布存入素材库");
      }
    })
      .then((fn) => {
        if (disposed) fn();
        else off = fn;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      off?.();
    };
  }, [refreshAll, notify]);

  const addToReferenceBoard = async (asset: AssetMeta) => {
    try {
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
      if (comm?.ok) {
        notify("已加入参考图画布，切换到「参考画布」即可看到");
      } else {
        notify(`加入参考图画布失败：${comm?.message ?? "参考画布未安装或已停用，请在「功能管理」中启用或重新运行 ArtKit 安装程序"}`, true);
      }
    } catch (e) {
      notify(`加入参考图画布失败：${errText(e)}`, true);
    }
  };

  /* ----------------------------- 分类 / 标签 / 项目 ----------------------------- */

  const openNewFolder = (parentId: number | null) => {
    setFolderName("");
    setFolderDlg({ mode: "create", parentId });
  };
  const openRenameFolder = (f: FolderInfo) => {
    setFolderName(f.name);
    setFolderDlg({ mode: "rename", id: f.id });
  };
  const submitFolder = async () => {
    if (!folderDlg || taxonomyBusy) return;
    const name = folderName.trim();
    if (!name) {
      notify("分类名称不能为空", true);
      return;
    }
    setTaxonomyBusy(true);
    try {
      if (folderDlg.mode === "create") {
        await al("folder.create", { name, parentId: folderDlg.parentId });
        notify(`已新建分类「${name}」`);
      } else {
        await al("folder.rename", { id: folderDlg.id, name });
        notify("分类已重命名");
      }
      setFolderDlg(null);
      await refreshAll();
    } catch (e) {
      notify(errText(e), true);
    } finally {
      setTaxonomyBusy(false);
    }
  };
  const askDeleteFolder = (f: FolderInfo) => {
    const subtree = folderSubtreeIds(taxonomy.folders, f.id);
    setConfirm({
      title: "删除分类？",
      message: (
        <>
          将删除分类「<b className="text-foreground">{f.name}</b>」。其子分类和其中的素材会<b className="text-foreground">上移到上一级分类</b>（没有上一级则归为未分类），
          <b className="text-foreground">不会删除任何图片</b>。
        </>
      ),
      confirmLabel: "删除分类",
      onConfirm: async () => {
        await al("folder.delete", { id: f.id });
        if (scope.kind === "folder" && subtree.has(scope.id)) setScope({ kind: "all" });
        await refreshAll();
        notify("分类已删除，素材与子分类已上移");
      },
    });
  };

  const submitTag = async () => {
    if (!tagDlg || taxonomyBusy) return;
    const name = tagName.trim();
    if (!name) {
      notify("标签名称不能为空", true);
      return;
    }
    setTaxonomyBusy(true);
    try {
      if (tagDlg.mode === "create") await al("tag.create", { name });
      else await al("tag.rename", { id: tagDlg.id, name });
      setTagDlg(null);
      await refreshAll();
      notify(tagDlg.mode === "create" ? `已新建标签「${name}」` : "标签已重命名");
    } catch (e) {
      notify(errText(e), true);
    } finally {
      setTaxonomyBusy(false);
    }
  };
  const askDeleteTag = (t: TagInfo) => {
    setConfirm({
      title: "删除标签？",
      message: (
        <>
          将删除标签「<b className="text-foreground">{t.name}</b>」并从所有素材上移除它，<b className="text-foreground">不会删除任何素材</b>。
        </>
      ),
      confirmLabel: "删除标签",
      onConfirm: async () => {
        await al("tag.delete", { id: t.id });
        if (scope.kind === "tag" && scope.id === t.id) setScope({ kind: "all" });
        await refreshAll();
        notify("标签已删除");
      },
    });
  };

  const submitProject = async () => {
    if (!projectDlg || taxonomyBusy) return;
    const name = projectName.trim();
    if (!name) {
      notify("项目名称不能为空", true);
      return;
    }
    setTaxonomyBusy(true);
    try {
      if (projectDlg.mode === "create") await al("project.create", { name, description: projectDesc.trim() });
      else await al("project.update", { id: projectDlg.id, name, description: projectDesc.trim() });
      setProjectDlg(null);
      await refreshAll();
      notify(projectDlg.mode === "create" ? `已创建项目「${name}」` : "项目已更新");
    } catch (e) {
      notify(errText(e), true);
    } finally {
      setTaxonomyBusy(false);
    }
  };
  const askDeleteProject = (p: ProjectInfo) => {
    setConfirm({
      title: "删除设计项目集合？",
      message: (
        <>
          将删除项目「<b className="text-foreground">{p.name}</b>」这个集合。<b className="text-foreground">素材本身不会删除</b>，只是不再属于该项目。
        </>
      ),
      confirmLabel: "删除项目",
      danger: true,
      onConfirm: async () => {
        await al("project.delete", { id: p.id });
        if (scope.kind === "project" && scope.id === p.id) setScope({ kind: "all" });
        await refreshAll();
        notify("项目集合已删除，素材仍保留在素材库");
      },
    });
  };

  /* --------------------------------- 批量操作 --------------------------------- */

  const selectedArray = useMemo(() => Array.from(selectedIds), [selectedIds]);

  const batchFavorite = async (fav: boolean) => {
    if (!selectedArray.length) return;
    try {
      await al("asset.batchUpdate", { ids: selectedArray, patch: { favorite: fav } });
      notify(fav ? `已收藏 ${selectedArray.length} 张素材` : `已取消收藏 ${selectedArray.length} 张素材`);
      await refreshAll();
    } catch (e) {
      notify(errText(e), true);
    }
  };

  const applyBatchDialog = async (kind: Exclude<BatchDialogKind, null>, value: number | string) => {
    if (!selectedArray.length || batchBusy) return;
    setBatchBusy(true);
    try {
      const patch =
        kind === "folder"
          ? { folderId: Number(value) }
          : kind === "tag"
            ? { addTags: parseTags(String(value)) }
            : { projectId: Number(value) };
      const res = await al<{ updated: number }>("asset.batchUpdate", { ids: selectedArray, patch });
      notify(`已更新 ${res.updated ?? selectedArray.length} 张素材`);
      setBatchKind(null);
      setSelectedIds(new Set());
      await refreshAll();
    } catch (e) {
      notify(errText(e), true);
    } finally {
      setBatchBusy(false);
    }
  };

  const askBatchRemove = (mode: "remove" | "purge") => {
    const ids = [...selectedArray];
    if (!ids.length) return;
    setConfirm({
      title: mode === "purge" ? `彻底删除选中的 ${ids.length} 张素材？` : `从素材库移除选中的 ${ids.length} 张素材？`,
      message:
        mode === "purge" ? (
          <>
            将同时删除素材库里的<b className="text-foreground">索引记录、缩略图和托管的原图文件</b>，不可恢复。
            <br />
            不会影响最初导入前的外部源文件，也不会影响参考画布里的副本。
          </>
        ) : (
          <>
            只从素材库的浏览列表里移除，<b className="text-foreground">原图文件仍保留在本地素材库的 originals 目录</b>；之后重新导入同一张图会恢复为同一个素材。
          </>
        ),
      confirmLabel: mode === "purge" ? `彻底删除 ${ids.length} 张` : `移除 ${ids.length} 张`,
      danger: mode === "purge",
      onConfirm: async () => {
        const res = await al<{ removed: number; deletedFiles: number }>("asset.remove", { ids, deleteFiles: mode === "purge" });
        setSelectedIds(new Set());
        updateThumbs((prev) => {
          const next = { ...prev };
          ids.forEach((id) => delete next[id]);
          return next;
        });
        await refreshAll();
        notify(
          mode === "purge"
            ? `已彻底删除 ${res.removed ?? 0} 张素材（含 ${res.deletedFiles ?? 0} 个本地原图文件）`
            : `已从素材库移除 ${res.removed ?? 0} 张素材，原图仍保留在本地`,
        );
      },
    });
  };

  const runConfirm = async () => {
    if (!confirm || confirmBusy) return;
    setConfirmBusy(true);
    try {
      await confirm.onConfirm();
      setConfirm(null);
    } catch (e) {
      notify(errText(e), true);
    } finally {
      setConfirmBusy(false);
    }
  };

  /* ---------------------------------- 辅助显示 ---------------------------------- */

  const folderNameOf = useCallback(
    (id: number | null) => {
      if (id == null) return "未分类";
      return taxonomy.folders.find((f) => f.id === id)?.name ?? "未分类";
    },
    [taxonomy.folders],
  );

  const scopeLabel = useMemo(() => {
    if (scope.kind === "folder") return folderPath(taxonomy.folders, scope.id);
    if (scope.kind === "tag") return `# ${taxonomy.tags.find((t) => t.id === scope.id)?.name ?? "标签"}`;
    if (scope.kind === "project") return `项目：${taxonomy.projects.find((p) => p.id === scope.id)?.name ?? ""}`;
    if (scope.kind === "recent") return "最近添加";
    if (scope.kind === "uncategorized") return "未分类";
    if (scope.kind === "favorites") return "收藏素材";
    return "全部素材";
  }, [scope, taxonomy]);

  const clearFilters = () => {
    setSearchInput("");
    setSearch("");
    setScope({ kind: "all" });
    setMinRating(0);
    setSort("newest");
  };

  const folderDlgParent =
    folderDlg?.mode === "create" && folderDlg.parentId != null
      ? folderPath(taxonomy.folders, folderDlg.parentId)
      : "";

  return (
    <div
      className="relative flex h-full min-h-0 w-full overflow-hidden bg-background text-foreground"
      onDragOver={(e) => {
        if (Array.from(e.dataTransfer.types).includes("Files")) {
          e.preventDefault();
          setDragOver(true);
        }
      }}
      onDragLeave={(e) => {
        if (e.currentTarget === e.target) setDragOver(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDragOver(false);
        const files = Array.from(e.dataTransfer.files ?? []).filter((f) => f.type.startsWith("image/") || isImagePath(f.name));
        if (!files.length) {
          notify("请拖入图片文件（PNG / JPG / WebP / GIF / BMP / SVG）", true);
          return;
        }
        void Promise.all(
          files.map(async (f) => ({ kind: "data" as const, name: f.name, dataUrl: await fileToDataUrl(f) })),
        )
          .then(queueImport)
          .catch((err) => notify(`读取拖入图片失败：${errText(err)}`, true));
      }}
    >
      <LibrarySidebar
        taxonomy={taxonomy}
        scope={scope}
        onScope={setScope}
        onNewFolder={openNewFolder}
        onRenameFolder={openRenameFolder}
        onDeleteFolder={askDeleteFolder}
        onNewTag={() => {
          setTagName("");
          setTagDlg({ mode: "create" });
        }}
        onRenameTag={(t) => {
          setTagName(t.name);
          setTagDlg({ mode: "rename", id: t.id });
        }}
        onDeleteTag={askDeleteTag}
        onNewProject={() => {
          setProjectName("");
          setProjectDesc("");
          setProjectDlg({ mode: "create" });
        }}
        onEditProject={(p) => {
          setProjectName(p.name);
          setProjectDesc(p.description ?? "");
          setProjectDlg({ mode: "edit", id: p.id });
        }}
        onDeleteProject={askDeleteProject}
      />

      <main className="flex min-w-0 flex-1 flex-col">
        {/* 顶部工具栏 */}
        <header className="flex flex-wrap items-center gap-1.5 border-b border-border bg-surface px-3 py-2.5">
          <div className="flex min-w-0 shrink-0 items-center gap-1.5" title={`${scopeLabel} · 共 ${total} 张`}>
            <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-[9px] bg-accent-soft text-accent">
              <LibraryBig className="h-4 w-4" />
            </span>
            <h2 className="text-[14.5px] font-semibold leading-5 tracking-tight">素材库</h2>
            <span className="rounded-full bg-surface-secondary px-1.5 py-0.5 text-[11px] tabular-nums text-muted">{total} 张</span>
          </div>

          <div className="mx-0.5 hidden h-5 w-px bg-border sm:block" />

          <div className="relative min-w-[110px] flex-1">
            <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted" />
            <input
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
              placeholder="搜索名称、分类、标签或备注…"
              className="h-9 w-full rounded-[10px] border border-border bg-field pl-8 pr-7 text-[12.5px] text-foreground outline-none transition-colors placeholder:text-muted focus:border-accent/40 focus:outline-none focus:ring-2 focus:ring-accent/10"
            />
            {searchInput && (
              <button
                type="button"
                aria-label="清空搜索"
                onClick={() => setSearchInput("")}
                className="absolute right-2 top-1/2 -translate-y-1/2 rounded p-0.5 text-muted hover:text-foreground"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            )}
          </div>

          <Select value={sort} onChange={(e) => setSort(e.target.value)} className="w-[112px] text-[12.5px]">
            <option value="newest">最近添加</option>
            <option value="oldest">最早添加</option>
            <option value="name">名称 A-Z</option>
            <option value="rating_desc">评分从高到低</option>
            <option value="rating_asc">评分从低到高</option>
          </Select>

          <Select value={String(minRating)} onChange={(e) => setMinRating(Number(e.target.value))} className="w-[88px] text-[12.5px]">
            <option value="0">全部评分</option>
            <option value="3">3 星及以上</option>
            <option value="4">4 星及以上</option>
            <option value="5">5 星</option>
          </Select>

          <div className="flex h-9 items-center rounded-[10px] border border-border bg-field p-0.5">
            <button
              type="button"
              title="网格视图"
              aria-label="网格视图"
              onClick={() => setViewMode("grid")}
              className={
                "flex h-8 w-8 items-center justify-center rounded-[8px] transition-colors " +
                (viewMode === "grid" ? "bg-accent-soft text-accent" : "text-muted hover:text-foreground")
              }
            >
              <LayoutGrid className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              title="瀑布流视图"
              aria-label="瀑布流视图"
              onClick={() => setViewMode("masonry")}
              className={
                "flex h-8 w-8 items-center justify-center rounded-[8px] transition-colors " +
                (viewMode === "masonry" ? "bg-accent-soft text-accent" : "text-muted hover:text-foreground")
              }
            >
              <GalleryVerticalEnd className="h-3.5 w-3.5" />
            </button>
          </div>

          <Button
            variant="secondary"
            size="sm"
            className="h-9 px-2.5 text-[12px]"
            onClick={() => {
              if (selectedIds.size >= items.length && items.length > 0) setSelectedIds(new Set());
              else setSelectedIds(new Set(items.map((a) => a.id)));
            }}
            title="全选当前列表"
          >
            {selectedIds.size >= items.length && items.length > 0 ? "取消全选" : "全选"}
          </Button>
          <Button variant="ghost" size="sm" className="h-9 w-9 p-0" title="刷新素材库" onClick={() => void refreshAll()}>
            <RefreshCw className="h-3.5 w-3.5" />
          </Button>
          <Button
            variant="primary"
            size="sm"
            className="h-9 gap-1.5"
            loading={importing || picking}
            onClick={() => void pickFiles()}
            icon={<Upload className="h-3.5 w-3.5" />}
          >
            导入图片
          </Button>
        </header>

        {/* 批量操作栏 */}
        {selectedIds.size > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 border-b border-accent/25 bg-accent-soft px-4 py-2 text-[12.5px]">
            <span className="mr-1 font-medium text-accent">已选 {selectedIds.size} 张</span>
            <Button variant="secondary" size="sm" className="h-7 px-2.5 text-[12px]" onClick={() => setBatchKind("folder")}>
              移动到分类
            </Button>
            <Button variant="secondary" size="sm" className="h-7 px-2.5 text-[12px]" onClick={() => setBatchKind("tag")}>
              添加标签
            </Button>
            <Button variant="secondary" size="sm" className="h-7 px-2.5 text-[12px]" onClick={() => setBatchKind("project")}>
              加入项目
            </Button>
            {taxonomy.tags.slice(0, 3).map((t) => (
              <button
                key={t.id}
                type="button"
                onClick={() =>
                  void al("asset.batchUpdate", { ids: selectedArray, patch: { addTags: [t.name] } })
                    .then(() => {
                      notify(`已为 ${selectedArray.length} 张素材加上标签 #${t.name}`);
                      void refreshAll();
                    })
                    .catch((e) => notify(errText(e), true))
                }
                className="rounded-full border border-accent/40 bg-surface/70 px-2 py-0.5 text-[11.5px] text-accent transition-all hover:bg-accent hover:text-white active:scale-95"
                title={`快捷打标签：${t.name}`}
              >
                #{t.name}
              </button>
            ))}
            <Button variant="secondary" size="sm" className="h-7 px-2.5 text-[12px]" onClick={() => void batchFavorite(true)}>
              收藏
            </Button>
            <Button variant="secondary" size="sm" className="h-7 px-2.5 text-[12px]" onClick={() => void batchFavorite(false)}>
              取消收藏
            </Button>
            <Button variant="ghost" size="sm" className="h-7 px-2.5 text-[12px]" onClick={() => askBatchRemove("remove")}>
              从素材库移除
            </Button>
            <Button variant="ghost" size="sm" className="h-7 px-2.5 text-[12px] text-danger hover:bg-danger-soft" onClick={() => askBatchRemove("purge")}>
              彻底删除
            </Button>
            <div className="min-w-0 flex-1" />
            <button
              type="button"
              onClick={() => setSelectedIds(new Set())}
              className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[12px] text-muted hover:text-foreground"
            >
              <X className="h-3.5 w-3.5" /> 取消选择
            </button>
          </div>
        )}

        {/* 内容区 */}
        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-4">
          {loading ? (
            <div className="flex h-full min-h-[240px] items-center justify-center gap-2 text-[13px] text-muted">
              <Loader2 className="h-4 w-4 animate-spin" /> 正在整理素材库…
            </div>
          ) : loadError ? (
            <div className="mx-auto mt-16 max-w-[420px] rounded-[12px] border border-danger/35 bg-danger-soft px-4 py-4 text-center text-[13px] text-danger">
              <div className="mb-3">素材库加载失败：{loadError}</div>
              <Button variant="secondary" size="sm" onClick={() => void refreshAll()}>
                重试
              </Button>
            </div>
          ) : items.length === 0 ? (
            <div className="mx-auto flex max-w-[420px] flex-col items-center gap-3 py-24 text-center">
              <span className="flex h-14 w-14 items-center justify-center rounded-2xl bg-surface-secondary text-muted">
                <ImagePlus className="h-7 w-7" />
              </span>
              {taxonomy.stats.total === 0 ? (
                <>
                  <div className="text-[14px] font-medium text-foreground">素材库还是空的</div>
                  <div className="text-[12.5px] leading-6 text-muted">
                    点击右上角「导入图片」，或把本地图片直接拖进这个窗口。
                    <br />
                    也可以在「参考画布」画布选中图片，点击「存入素材库」一键收藏。
                  </div>
                  <Button variant="primary" size="sm" loading={picking} onClick={() => void pickFiles()} icon={<Upload className="h-3.5 w-3.5" />}>
                    导入第一批图片
                  </Button>
                </>
              ) : (
                <>
                  <div className="text-[14px] font-medium text-foreground">当前条件下没有素材</div>
                  <div className="text-[12.5px] leading-6 text-muted">换一个分类 / 标签 / 项目，或者清空搜索与筛选条件。</div>
                  <Button variant="secondary" size="sm" onClick={clearFilters}>
                    清除筛选条件
                  </Button>
                </>
              )}
            </div>
          ) : (
            <>
              {viewMode === "grid" ? (
                <div className="grid grid-cols-[repeat(auto-fill,minmax(176px,1fr))] gap-3">
                  {items.map((a) => (
                    <AssetCard
                      key={a.id}
                      asset={a}
                      thumb={thumbs[a.id]}
                      selected={selectedIds.has(a.id)}
                      masonry={false}
                      folderLabel={folderNameOf(a.folderId)}
                      onVisible={ensureThumb}
                      onOpen={openDetail}
                      onToggle={toggleSelect}
                    />
                  ))}
                </div>
              ) : (
                <div className="columns-2 gap-3 sm:columns-3 xl:columns-4 2xl:columns-5">
                  {items.map((a) => (
                    <AssetCard
                      key={a.id}
                      asset={a}
                      thumb={thumbs[a.id]}
                      selected={selectedIds.has(a.id)}
                      masonry
                      folderLabel={folderNameOf(a.folderId)}
                      onVisible={ensureThumb}
                      onOpen={openDetail}
                      onToggle={toggleSelect}
                    />
                  ))}
                </div>
              )}
              <div className="flex items-center justify-center gap-3 py-5 text-[12px] text-muted">
                <span>
                  已显示 {items.length} / {total} 张
                </span>
                {items.length < total && (
                  <Button variant="secondary" size="sm" className="h-7 text-[12px]" onClick={() => setLimit((n) => n + 300)}>
                    加载更多
                  </Button>
                )}
              </div>
            </>
          )}
        </div>
      </main>

      {/* 弹窗组 */}
      <Modal
        open={storageOpen}
        title="选择素材库保存位置"
        width={470}
        onClose={() => {
          if (!storageBusy && storageInfo?.configured !== false) setStorageOpen(false);
        }}
        footer={
          <>
            {storageInfo?.configured !== false && (
              <Button variant="ghost" disabled={storageBusy} onClick={() => setStorageOpen(false)}>
                稍后再说
              </Button>
            )}
            <Button variant="primary" loading={storageBusy} onClick={() => void chooseStorageRoot()} icon={<Upload className="h-3.5 w-3.5" />}>
              选择文件夹
            </Button>
          </>
        }
      >
        <div className="space-y-2.5 text-[12.5px] leading-5 text-foreground">
          <p>首次使用素材库，请先选择一个文件夹用来保存导入的原图和缩略图。</p>
          <p className="text-muted">
            素材文件会保存到所选目录下的 <span className="font-mono">originals</span> 与 <span className="font-mono">thumbs</span> 子文件夹；索引数据库仍保存在本机数据目录，不会上传任何内容。
          </p>
          {storageInfo?.root && (
            <div className="break-all rounded-lg border border-border bg-surface-secondary px-2.5 py-2 font-mono text-[11px] text-muted">
              当前：{storageInfo.root}
            </div>
          )}
          {pendingImportRef.current && pendingImportRef.current.length > 0 && (
            <p className="text-accent">已选好 {pendingImportRef.current.length} 张图片，设置保存位置后会自动开始导入。</p>
          )}
        </div>
      </Modal>

      <AssetDetail
        assetId={detailId}
        taxonomy={taxonomy}
        onClose={() => setDetailId(null)}
        onSaved={() => {
          void refreshAll();
        }}
        onDeleted={({ mode, removed, deletedFiles }) => {
          updateThumbs((prev) => {
            const next = { ...prev };
            if (detailId) delete next[detailId];
            return next;
          });
          notify(
            mode === "purge"
              ? `已彻底删除 ${removed} 张素材（含 ${deletedFiles} 个本地原图文件）`
              : `已从素材库移除 ${removed} 张素材，原图仍保留在本地`,
          );
          void refreshAll();
        }}
        onAddToBoard={addToReferenceBoard}
        onNotify={notify}
      />

      <TextDialog
        open={!!folderDlg}
        title={folderDlg?.mode === "rename" ? "重命名分类" : "新建分类"}
        label="分类名称"
        value={folderName}
        onChange={setFolderName}
        placeholder="例如：人物、场景、材质…"
        hint={
          folderDlg?.mode === "create"
            ? folderDlgParent
              ? `将创建在「${folderDlgParent}」下`
              : "将创建为一级分类"
            : undefined
        }
        confirmLabel={folderDlg?.mode === "rename" ? "保存" : "创建"}
        busy={taxonomyBusy}
        onConfirm={() => void submitFolder()}
        onClose={() => setFolderDlg(null)}
      />

      <TextDialog
        open={!!tagDlg}
        title={tagDlg?.mode === "rename" ? "重命名标签" : "新建标签"}
        label="标签名称"
        value={tagName}
        onChange={setTagName}
        placeholder="例如：三分法、暖色、金属材质…"
        confirmLabel={tagDlg?.mode === "rename" ? "保存" : "创建"}
        busy={taxonomyBusy}
        onConfirm={() => void submitTag()}
        onClose={() => setTagDlg(null)}
      />

      <TextDialog
        open={!!projectDlg}
        title={projectDlg?.mode === "edit" ? "编辑设计项目" : "新建设计项目"}
        label="项目名称"
        value={projectName}
        onChange={setProjectName}
        placeholder="例如：指见 · 毕设"
        secondLabel="项目说明（可选）"
        secondValue={projectDesc}
        onSecondChange={setProjectDesc}
        secondPlaceholder="这个项目收集什么方向的参考？"
        secondMultiline
        confirmLabel={projectDlg?.mode === "edit" ? "保存" : "创建"}
        busy={taxonomyBusy}
        onConfirm={() => void submitProject()}
        onClose={() => setProjectDlg(null)}
      />

      <BatchDialog
        kind={batchKind}
        count={selectedArray.length}
        taxonomy={taxonomy}
        busy={batchBusy}
        onApply={(k, v) => void applyBatchDialog(k, v)}
        onClose={() => setBatchKind(null)}
      />

      <ConfirmDialog
        open={!!confirm}
        title={confirm?.title ?? ""}
        message={confirm?.message ?? ""}
        confirmLabel={confirm?.confirmLabel ?? "确定"}
        danger={confirm?.danger}
        loading={confirmBusy}
        onConfirm={() => void runConfirm()}
        onCancel={() => {
          if (!confirmBusy) setConfirm(null);
        }}
      />

      {/* 拖拽提示遮罩 */}
      {dragOver && (
        <div className="pointer-events-none absolute inset-3 z-40 flex items-center justify-center rounded-[16px] border-2 border-dashed border-accent bg-accent-soft/90 backdrop-blur-sm">
          <div className="flex flex-col items-center gap-2 text-accent">
            <Upload className="h-8 w-8" />
            <div className="text-[14px] font-medium">松开即可导入到素材库</div>
            <div className="text-[12px] opacity-80">导入前可选择分类、标签和备注</div>
          </div>
        </div>
      )}

      {/* 轻提示 */}
      {notice && (
        <div
          className={
            "absolute bottom-4 left-1/2 z-50 max-w-[78%] -translate-x-1/2 rounded-[10px] border px-3.5 py-2 text-[12.5px] shadow-lg " +
            (notice.error
              ? "border-danger/40 bg-danger-soft text-danger"
              : "border-border bg-surface text-foreground")
          }
        >
          {notice.text}
        </div>
      )}
    </div>
  );
}