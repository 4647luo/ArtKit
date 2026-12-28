// 参考图画布（主窗口内与独立浮窗共用）：
// 在线搜图（Pixiv / ArtStation / Openverse 侧栏，可逐站点开关，搜到的图一键加入画布）/
// 添加本地图片 / 拖拽导入 / Ctrl+V 粘贴 / 拖动摆放 / 滚轮缩放图片 / 删除 /
// 画布缩放平移 / 透明度 / 置顶（浮窗）/ 布局自动保存与恢复。
// 没有滤镜、没有标签、没有复杂分类 —— 只把参考图放进来看。

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent, DragEvent as ReactDragEvent } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { resolveTheme } from "@/plugin-sdk";
import { applyTheme } from "@/plugin-sdk";
import { errText, openExternal, searchSourceMeta } from "@/plugin-sdk";
import { Button, Card, Kbd, Slider, Tooltip } from "@heroui/react";
import type { AppSettings, CommEvent } from "@/plugin-sdk";
import { ExternalLink, FolderOpen, ImagePlus, LibraryBig, Minus, PictureInPicture2, Plus, Pin, PinOff, Save, Trash2, X } from "lucide-react";
import { api } from "@/plugin-sdk";
import { SaveToLibraryDialog } from "./SaveToLibraryDialog";
import { BoardDialog } from "./BoardDialog";
import {
  BOARD_ID,
  BOARD_KEY,
  BOARD_VIEW,
  DEFAULT_VIEW,
  IMAGE_EXTENSIONS,
  boardRpc as rb,
  extractClipboardImage,
  fetchBoardImage,
  fileToDataUrl,
  isImagePath,
  openSingleBoardItemWindow,
  type BoardItem,
  type BoardListResult,
  type BoardMeta,
  type BoardMetaSnapshot,
  type BoardSnapshot,
  type BoardView,
  type BoardWindowRect,
} from "./boardApi";

type Mode = "main" | "float";

const MIN_IMG_SCALE = 0.02;
const MAX_IMG_SCALE = 40;
const MIN_CANVAS_ZOOM = 0.1;
const MAX_CANVAS_ZOOM = 8;

function clamp(v: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(hi, v));
}

/** 新图片的初始缩放：不超过 480×360 显示尺寸，小图保持原大。 */
function fitScale(w: number, h: number): number {
  if (!w || !h) return 1;
  return Math.min(1, 480 / w, 360 / h);
}

export function RefBoard({ mode, embedded = false }: { mode: Mode; embedded?: boolean }) {
  const [items, setItems] = useState<BoardItem[]>([]);
  const [view, setView] = useState<BoardView>(DEFAULT_VIEW);
  const [opacity, setOpacity] = useState(1);
  const [alwaysOnTop, setAlwaysOnTop] = useState(true);
  const [winRect, setWinRect] = useState<BoardWindowRect | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const [busy, setBusy] = useState(false);
  // 选中的图片 → 存入素材库弹窗
  const [saveTarget, setSaveTarget] = useState<BoardItem | null>(null);
  const [singleBusy, setSingleBusy] = useState(false);
  // 多画布：当前画布信息 + 画布列表 + 管理弹窗
  const [boardId, setBoardId] = useState("");
  const [boardName, setBoardName] = useState("默认画布");
  const [boards, setBoards] = useState<BoardMeta[]>([]);
  const [boardDialogOpen, setBoardDialogOpen] = useState(false);
  const [boardBusy, setBoardBusy] = useState(false);

  const canvasRef = useRef<HTMLDivElement | null>(null);
  const itemsRef = useRef<BoardItem[]>([]);
  const viewRef = useRef<BoardView>(DEFAULT_VIEW);
  const opacityRef = useRef(1);
  const alwaysOnTopRef = useRef(true);
  const boardNameRef = useRef("默认画布");
  const boardIdRef = useRef("");
  const readyRef = useRef(false);
  // 从服务端应用快照 / 焦点同步后跳过紧随其后的一次自动保存，避免把刚读到的内容原样写回。
  const skipSaveRef = useRef(false);
  // 当前画布布局修订号（多窗口保存时随请求带回，防止旧窗口覆盖新布局）。
  const revRef = useRef<number | undefined>(undefined);
  // 保存串行化：同一时间只允许一个 saveLayout 在途，期间的新变更合并为下一轮保存。
  const saveInFlightRef = useRef(false);
  const saveQueuedRef = useRef(false);
  const savePromiseRef = useRef<Promise<boolean> | null>(null);
  const noticeTimer = useRef<number | null>(null);
  itemsRef.current = items;
  viewRef.current = view;
  opacityRef.current = opacity;
  alwaysOnTopRef.current = alwaysOnTop;
  boardNameRef.current = boardName;
  boardIdRef.current = boardId;

  const showNotice = useCallback((text: string) => {
    setNotice(text);
    if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => setNotice(null), 4200);
  }, []);

  // 浮窗不经过 AppProvider：自己同步一次主题（浅色 / 深色 / 跟随系统）。
  useEffect(() => {
    if (mode !== "float") return;
    let off: (() => void) | undefined;
    void api
      .bootstrap()
      .then((b) => {
        applyTheme(resolveTheme(b.settings.general.theme));
      })
      .catch(() => undefined);
    void listen<AppSettings>("artkit://settings-changed", (e) => {
      applyTheme(resolveTheme(e.payload.general.theme));
    }).then((f) => (off = f));
    return () => off?.();
  }, [mode]);

  // 素材库 → 查图画布：素材库后端已把图片写入画布，这里收到总线消息后重新拉取快照显示。
  useEffect(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    void listen<CommEvent>("artkit://comm-message", (e) => {
      const p = e.payload;
      if (!p) return;
      if (p.targetPluginId === BOARD_ID && p.action === "ASSET_ADD_TO_REFERENCE_BOARD") {
        void rb<BoardSnapshot>("board.get")
          .then((snap) => {
            if (disposed) return;
            if (typeof snap.rev === "number") revRef.current = snap.rev;
            setItems(snap.items ?? []);
            if (snap.boardId) setBoardId(snap.boardId);
            if (snap.boardName) setBoardName(snap.boardName);
          })
          .catch(() => undefined);
      }
    })
      .then((f) => (disposed ? f() : (off = f)))
      .catch(() => undefined);
    return () => {
      disposed = true;
      off?.();
    };
  }, []);

  /* ------------------------------ load & autosave ------------------------------ */

  const refreshBoards = useCallback(async () => {
    try {
      const res = await rb<BoardListResult>("board.list");
      if (res && Array.isArray(res.boards)) setBoards(res.boards);
    } catch {
      /* 列表读取失败不影响当前画布使用 */
    }
  }, []);

  const applySnapshot = useCallback((snap: BoardSnapshot) => {
    readyRef.current = false;
    skipSaveRef.current = true;
    revRef.current = typeof snap.rev === "number" ? snap.rev : undefined;
    setItems(snap.items ?? []);
    setView({ ...DEFAULT_VIEW, ...(snap.view ?? {}) });
    setOpacity(clamp(snap.opacity ?? 1, 0.2, 1));
    setAlwaysOnTop(snap.alwaysOnTop ?? true);
    setWinRect(snap.window ?? null);
    setBoardId(snap.boardId ?? "");
    setBoardName(snap.boardName ?? "默认画布");
    setSelected(null);
    window.setTimeout(() => {
      readyRef.current = true;
    }, 0);
  }, []);

  // 从服务端同步最新画布：先取不含 base64 的元数据；同一画布内合并布局并只补取本地缺失的新图，
  // 另一个窗口切换了画布时才整板重读。焦点刷新与保存冲突后的回滚都复用这一条路径。
  const syncMetaFromServer = useCallback(async (): Promise<boolean> => {
    try {
      const meta = await rb<BoardMetaSnapshot>("board.getMeta");
      if (meta.boardId && boardIdRef.current && meta.boardId !== boardIdRef.current) {
        const snap = await rb<BoardSnapshot>("board.get");
        applySnapshot(snap);
        return true;
      }
      const localById = new Map(itemsRef.current.map((it) => [it.id, it]));
      const missing = (meta.items ?? []).filter((m) => !localById.get(m.id)?.dataUrl);
      const fetched = new Map<string, string>();
      await Promise.all(
        missing.map(async (m) => {
          try {
            fetched.set(m.id, await fetchBoardImage(m.id));
          } catch {
            /* 图片文件丢失时保持空 dataUrl，不阻塞整个画布刷新 */
          }
        }),
      );
      const merged: BoardItem[] = (meta.items ?? []).map((m) => {
        const local = localById.get(m.id);
        return { ...m, dataUrl: local?.dataUrl || fetched.get(m.id) || "" };
      });
      if (typeof meta.rev === "number") revRef.current = meta.rev;
      readyRef.current = false;
      skipSaveRef.current = true;
      setItems(merged);
      setView({ ...DEFAULT_VIEW, ...(meta.view ?? {}) });
      setOpacity(clamp(meta.opacity ?? 1, 0.2, 1));
      setAlwaysOnTop(meta.alwaysOnTop ?? true);
      setWinRect(meta.window ?? null);
      setBoardId(meta.boardId ?? "");
      setBoardName(meta.boardName ?? "默认画布");
      setSelected((prev) => (prev && merged.some((it) => it.id === prev) ? prev : null));
      window.setTimeout(() => {
        readyRef.current = true;
      }, 0);
      return true;
    } catch {
      return false;
    }
  }, [applySnapshot]);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const snap = await rb<BoardSnapshot>("board.get");
        if (cancelled) return;
        applySnapshot(snap);
        void refreshBoards();
      } catch (e) {
        if (!cancelled) showNotice(`读取参考图布局失败：${errText(e)}`);
      } finally {
        if (!cancelled) {
          // 让状态在下一帧生效后再允许自动保存，避免把刚读到的默认值写回去。
          window.setTimeout(() => {
            readyRef.current = true;
            setLoaded(true);
          }, 0);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [applySnapshot, refreshBoards, showNotice]);

  const saveNow = useCallback(
    async (silent = false): Promise<boolean> => {
      // 已有保存在途：标记需要再存一轮并等待同一个串行队列完成，避免两个窗口/两次请求并发写旧 rev。
      if (saveInFlightRef.current) {
        saveQueuedRef.current = true;
        return await (savePromiseRef.current ?? Promise.resolve(false));
      }
      const run = (async (): Promise<boolean> => {
        let ok = true;
        while (true) {
          saveQueuedRef.current = false;
          try {
            const res = await rb<{ ok?: boolean; conflict?: boolean; rev?: number; saved?: number }>("board.saveLayout", {
              items: itemsRef.current.map((it) => ({ id: it.id, x: it.x, y: it.y, scale: it.scale, z: it.z })),
              view: viewRef.current,
              opacity: opacityRef.current,
              alwaysOnTop: alwaysOnTopRef.current,
              rev: revRef.current,
            });
            if (res?.conflict) {
              // 其他窗口已先保存：放弃本次旧快照，先同步服务端最新布局，绝不覆盖对方。
              if (typeof res.rev === "number") revRef.current = res.rev;
              saveQueuedRef.current = false;
              const synced = await syncMetaFromServer();
              if (!silent) {
                showNotice(synced ? "画布已在其他窗口更新，已同步最新内容" : "保存画布失败：画布已在其他窗口更新");
              }
              ok = false;
              break;
            }
            if (typeof res?.rev === "number") revRef.current = res.rev;
            if (!silent) showNotice(`已保存画布「${boardNameRef.current || "当前画布"}」`);
          } catch (e) {
            if (!silent) showNotice(`保存画布失败：${errText(e)}`);
            ok = false;
            break;
          }
          if (!saveQueuedRef.current) break;
        }
        return ok;
      })();
      savePromiseRef.current = run;
      saveInFlightRef.current = true;
      try {
        return await run;
      } finally {
        saveInFlightRef.current = false;
        savePromiseRef.current = null;
      }
    },
    [showNotice, syncMetaFromServer],
  );

  const createBoard = useCallback(
    async (name: string) => {
      if (boardBusy) return;
      setBoardBusy(true);
      try {
        await saveNow(true);
        const snap = await rb<BoardSnapshot>("board.create", { name }, 15000);
        applySnapshot(snap);
        await refreshBoards();
        setBoardDialogOpen(false);
        showNotice(`已新建并打开画布「${snap.boardName || name}」`);
      } catch (e) {
        showNotice(`新建画布失败：${errText(e)}`);
      } finally {
        setBoardBusy(false);
      }
    },
    [applySnapshot, boardBusy, refreshBoards, saveNow, showNotice],
  );

  const openBoard = useCallback(
    async (id: string) => {
      if (boardBusy || id === boardId) return;
      setBoardBusy(true);
      try {
        await saveNow(true);
        const snap = await rb<BoardSnapshot>("board.open", { id }, 15000);
        applySnapshot(snap);
        await refreshBoards();
        setBoardDialogOpen(false);
        showNotice(`已打开画布「${snap.boardName || "未命名"}」`);
      } catch (e) {
        showNotice(`打开画布失败：${errText(e)}`);
      } finally {
        setBoardBusy(false);
      }
    },
    [applySnapshot, boardBusy, boardId, refreshBoards, saveNow, showNotice],
  );

  const renameBoard = useCallback(
    async (id: string, name: string) => {
      try {
        const snap = await rb<BoardSnapshot>("board.rename", { id, name });
        if (id === boardId) setBoardName(snap.boardName || name);
        await refreshBoards();
        showNotice(`已重命名为「${snap.boardName || name}」`);
      } catch (e) {
        showNotice(`重命名画布失败：${errText(e)}`);
      }
    },
    [boardId, refreshBoards, showNotice],
  );

  const deleteBoard = useCallback(
    async (id: string) => {
      const target = boards.find((b) => b.id === id);
      if (!target || boards.length <= 1) return;
      if (!window.confirm(`确定删除画布「${target.name}」吗？\n画布内的 ${target.itemCount} 张图片副本也会一起删除，且无法恢复。`)) return;
      if (boardBusy) return;
      setBoardBusy(true);
      try {
        const wasActive = id === boardId;
        if (wasActive) await saveNow(true);
        const snap = await rb<BoardSnapshot>("board.delete", { id });
        if (wasActive) applySnapshot(snap);
        await refreshBoards();
        showNotice(`已删除画布「${target.name}」`);
      } catch (e) {
        showNotice(`删除画布失败：${errText(e)}`);
      } finally {
        setBoardBusy(false);
      }
    },
    [applySnapshot, boardBusy, boardId, boards, refreshBoards, saveNow, showNotice],
  );

  const openBoardDialog = useCallback(() => {
    void refreshBoards();
    setBoardDialogOpen(true);
  }, [refreshBoards]);

  // 布局变化后 350ms 自动保存（拖动 / 缩放 / 平移 / 透明度 / 置顶）。
  useEffect(() => {
    if (!loaded || !readyRef.current) return;
    if (skipSaveRef.current) {
      skipSaveRef.current = false;
      return;
    }
    const t = window.setTimeout(() => {
      void saveNow(true);
    }, 350);
    return () => window.clearTimeout(t);
  }, [items, view, opacity, alwaysOnTop, loaded, saveNow]);

  // 浮窗：移动 / 调整大小后保存窗口位置与尺寸（下次打开恢复）。
  useEffect(() => {
    if (mode !== "float") return;
    let timer: number | null = null;
    const schedule = () => {
      if (timer) window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        // 宿主 plugin_windows 使用逻辑像素（LogicalPosition/LogicalSize）；不能乘 devicePixelRatio，
        // 否则 125%/150% 缩放下恢复的窗口会按缩放比放大并偏移。
        const rect: BoardWindowRect = {
          x: Math.round(window.screenX),
          y: Math.round(window.screenY),
          width: Math.round(window.innerWidth),
          height: Math.round(window.innerHeight),
        };
        void rb("board.setWindow", rect).catch(() => undefined);
      }, 450);
    };
    const win = getCurrentWindow();
    let offMoved: (() => void) | undefined;
    let offResized: (() => void) | undefined;
    let disposed = false;
    void win.onMoved(schedule).then((f) => (disposed ? f() : (offMoved = f))).catch(() => undefined);
    void win.onResized(schedule).then((f) => (disposed ? f() : (offResized = f))).catch(() => undefined);
    return () => {
      disposed = true;
      if (timer) window.clearTimeout(timer);
      offMoved?.();
      offResized?.();
    };
  }, [mode]);

  /* -------------------------------- adding images ------------------------------- */

  const placeNewItem = useCallback((raw: BoardItem) => {
    const el = canvasRef.current;
    const W = el?.clientWidth ?? 720;
    const H = el?.clientHeight ?? 520;
    setItems((prev) => {
      const v = viewRef.current;
      const maxZ = prev.reduce((m, it) => Math.max(m, it.z), 0);
      const n = prev.length % 8;
      // 让新图片落在当前可见区域中央附近（世界坐标），多张时依次错开。
      const screenX = W / 2 + n * 26;
      const screenY = H / 2 + n * 26;
      const worldX = (screenX - v.panX) / v.zoom;
      const worldY = (screenY - v.panY) / v.zoom;
      const scale = fitScale(raw.width, raw.height);
      const w = raw.width || 160;
      const h = raw.height || 120;
      const placed: BoardItem = {
        ...raw,
        x: worldX - (w * scale) / 2,
        y: worldY - (h * scale) / 2,
        scale,
        z: maxZ + 1,
      };
      return [...prev, placed];
    });
    setSelected(raw.id);
  }, []);

  const addFromPath = useCallback(
    async (path: string) => {
      try {
        const res = await rb<{ item: BoardItem; rev?: number }>("board.addImage", { path });
        if (typeof res.rev === "number") revRef.current = res.rev;
        placeNewItem(res.item);
      } catch (e) {
        showNotice(`添加图片失败：${errText(e)}`);
      }
    },
    [placeNewItem, showNotice],
  );

  const addFromDataUrl = useCallback(
    async (dataUrl: string, name?: string) => {
      try {
        const res = await rb<{ item: BoardItem; rev?: number }>("board.addImageData", { dataUrl, name: name ?? "" });
        if (typeof res.rev === "number") revRef.current = res.rev;
        placeNewItem(res.item);
      } catch (e) {
        showNotice(`粘贴图片失败：${errText(e)}`);
      }
    },
    [placeNewItem, showNotice],
  );

  const pickImages = useCallback(async () => {
    if (busy) return;
    setBusy(true);
    try {
      const paths = await api.dialogOpenFiles("选择参考图片", IMAGE_EXTENSIONS);
      for (const p of paths ?? []) {
        if (isImagePath(p)) await addFromPath(p);
      }
    } catch (e) {
      showNotice(`打开图片失败：${errText(e)}`);
    } finally {
      setBusy(false);
    }
  }, [addFromPath, busy, showNotice]);

  const pasteFromClipboard = useCallback(async () => {
    try {
      const cb = (navigator as unknown as { clipboard?: { read?: () => Promise<ClipboardItems> } }).clipboard;
      if (cb?.read) {
        const entries = await cb.read();
        for (const entry of entries) {
          const type = entry.types.find((t) => t.startsWith("image/"));
          if (type) {
            const blob = await entry.getType(type);
            const file = new File([blob], "粘贴的图片", { type });
            await addFromDataUrl(await fileToDataUrl(file), "粘贴的图片");
            return;
          }
        }
        showNotice("剪贴板里没有图片（也可以在画布上按 Ctrl+V）");
      } else {
        showNotice("请直接在画布上按 Ctrl+V 粘贴图片");
      }
    } catch {
      showNotice("请直接在画布上按 Ctrl+V 粘贴图片");
    }
  }, [addFromDataUrl, showNotice]);

  /* ------------------------------- paste & drop --------------------------------- */

  useEffect(() => {
    const onPaste = (e: ClipboardEvent) => {
      const hit = extractClipboardImage(e);
      if (!hit) return;
      e.preventDefault();
      if (hit.file) {
        void fileToDataUrl(hit.file).then((dataUrl) => addFromDataUrl(dataUrl, hit.file?.name || "粘贴的图片"));
      } else if (hit.path) {
        void addFromPath(hit.path);
      }
    };
    window.addEventListener("paste", onPaste);
    return () => window.removeEventListener("paste", onPaste);
  }, [addFromDataUrl, addFromPath]);

  // 系统文件拖入（Tauri 原生拖放事件）
  useEffect(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    try {
      void getCurrentWebview()
        .onDragDropEvent((event) => {
          const p = event.payload as { type?: string; paths?: string[] };
          if (p?.type === "drop") {
            setDragOver(false);
            for (const path of p.paths ?? []) {
              if (isImagePath(path)) void addFromPath(path);
            }
          } else if (p?.type === "enter" || p?.type === "over") {
            setDragOver(true);
          } else {
            setDragOver(false);
          }
        })
        .then((f) => (disposed ? f() : (off = f)))
        .catch(() => undefined);
    } catch {
      /* 非 Tauri 环境忽略 */
    }
    return () => {
      disposed = true;
      off?.();
    };
  }, [addFromPath]);

  // HTML5 拖放兜底（若 WebView 把文件作为 DataTransfer 传入）
  const onHtmlDrop = (e: ReactDragEvent<HTMLDivElement>) => {
    const files = Array.from(e.dataTransfer?.files ?? []).filter((f) => f.type.startsWith("image/"));
    if (!files.length) return;
    e.preventDefault();
    setDragOver(false);
    for (const f of files) void fileToDataUrl(f).then((d) => addFromDataUrl(d, f.name));
  };
  const onHtmlDragOver = (e: ReactDragEvent<HTMLDivElement>) => {
    if (Array.from(e.dataTransfer?.types ?? []).includes("Files")) {
      e.preventDefault();
      setDragOver(true);
    }
  };

  /* ---------------------------------- item ops ---------------------------------- */

  const removeItem = useCallback(
    async (id: string) => {
      try {
        const res = await rb<{ rev?: number }>("board.removeImage", { id });
        if (typeof res.rev === "number") revRef.current = res.rev;
        setItems((prev) => prev.filter((p) => p.id !== id));
        setSelected((cur) => (cur === id ? null : cur));
      } catch (e) {
        showNotice(`删除图片失败：${errText(e)}`);
      }
    },
    [showNotice],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable)) return;
      if ((e.key === "Delete" || e.key === "Backspace") && selected) {
        e.preventDefault();
        void removeItem(selected);
      } else if (e.key === "Escape") {
        setSelected(null);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [removeItem, selected]);

  /* ------------------------------- drag & gestures ------------------------------ */

  const dragRef = useRef<{ id: string; startX: number; startY: number; origX: number; origY: number; moved: boolean } | null>(null);
  const panRef = useRef<{ startX: number; startY: number; origPanX: number; origPanY: number } | null>(null);

  const onItemPointerDown = (e: ReactPointerEvent<HTMLDivElement>, it: BoardItem) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    setSelected(it.id);
    setItems((prev) => {
      const maxZ = prev.reduce((m, p) => Math.max(m, p.z), 0);
      return prev.map((p) => (p.id === it.id ? { ...p, z: maxZ + 1 } : p));
    });
    dragRef.current = { id: it.id, startX: e.clientX, startY: e.clientY, origX: it.x, origY: it.y, moved: false };
  };

  const onItemPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    if (!d) return;
    e.stopPropagation();
    const zoom = viewRef.current.zoom;
    const dx = (e.clientX - d.startX) / zoom;
    const dy = (e.clientY - d.startY) / zoom;
    if (Math.abs(dx) + Math.abs(dy) > 0.5) d.moved = true;
    setItems((prev) => prev.map((p) => (p.id === d.id ? { ...p, x: d.origX + dx, y: d.origY + dy } : p)));
  };

  const onItemPointerUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (dragRef.current) dragRef.current = null;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
  };

  const onCanvasPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 && e.button !== 1) return;
    if (e.target !== e.currentTarget) return;
    setSelected(null);
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    panRef.current = { startX: e.clientX, startY: e.clientY, origPanX: viewRef.current.panX, origPanY: viewRef.current.panY };
  };

  const onCanvasPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const p = panRef.current;
    if (!p) return;
    const dx = e.clientX - p.startX;
    const dy = e.clientY - p.startY;
    setView((v) => ({ ...v, panX: p.origPanX + dx, panY: p.origPanY + dy }));
  };

  const onCanvasPointerUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    panRef.current = null;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
  };

  // 滚轮：在图片上 → 以指针为中心缩放该图片；在空白画布上 → 以指针为中心缩放画布。
  useEffect(() => {
    const el = canvasRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      if (e.deltaY === 0) return;
      const rect = el.getBoundingClientRect();
      const sx = e.clientX - rect.left;
      const sy = e.clientY - rect.top;
      const factor = Math.exp(-e.deltaY * 0.0015);
      const targetEl = (e.target as HTMLElement | null)?.closest?.("[data-item-id]") as HTMLElement | null;
      if (targetEl?.dataset.itemId) {
        const id = targetEl.dataset.itemId;
        setItems((prev) => {
          const v = viewRef.current;
          const it = prev.find((p) => p.id === id);
          if (!it) return prev;
          const worldX = (sx - v.panX) / v.zoom;
          const worldY = (sy - v.panY) / v.zoom;
          const nextScale = clamp(it.scale * factor, MIN_IMG_SCALE, MAX_IMG_SCALE);
          const lx = (worldX - it.x) / it.scale;
          const ly = (worldY - it.y) / it.scale;
          return prev.map((p) => (p.id === id ? { ...p, scale: nextScale, x: worldX - lx * nextScale, y: worldY - ly * nextScale } : p));
        });
      } else {
        setView((v) => {
          const worldX = (sx - v.panX) / v.zoom;
          const worldY = (sy - v.panY) / v.zoom;
          const zoom = clamp(v.zoom * factor, MIN_CANVAS_ZOOM, MAX_CANVAS_ZOOM);
          return { zoom, panX: sx - worldX * zoom, panY: sy - worldY * zoom };
        });
      }
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  /* --------------------------------- view helpers -------------------------------- */

  const zoomCanvasBy = useCallback((factor: number) => {
    const el = canvasRef.current;
    const cx = (el?.clientWidth ?? 600) / 2;
    const cy = (el?.clientHeight ?? 400) / 2;
    setView((v) => {
      const zoom = clamp(v.zoom * factor, MIN_CANVAS_ZOOM, MAX_CANVAS_ZOOM);
      const worldX = (cx - v.panX) / v.zoom;
      const worldY = (cy - v.panY) / v.zoom;
      return { zoom, panX: cx - worldX * zoom, panY: cy - worldY * zoom };
    });
  }, []);

  const fitView = useCallback(() => {
    const el = canvasRef.current;
    const W = el?.clientWidth ?? 600;
    const H = el?.clientHeight ?? 400;
    const list = itemsRef.current;
    if (!list.length) {
      setView(DEFAULT_VIEW);
      return;
    }
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const it of list) {
      const w = (it.width || 160) * it.scale;
      const h = (it.height || 120) * it.scale;
      minX = Math.min(minX, it.x);
      minY = Math.min(minY, it.y);
      maxX = Math.max(maxX, it.x + w);
      maxY = Math.max(maxY, it.y + h);
    }
    const pad = 48;
    const zoom = clamp(Math.min((W - pad * 2) / Math.max(1, maxX - minX), (H - pad * 2) / Math.max(1, maxY - minY)), MIN_CANVAS_ZOOM, 4);
    setView({ zoom, panX: W / 2 - ((minX + maxX) / 2) * zoom, panY: H / 2 - ((minY + maxY) / 2) * zoom });
  }, []);

  const togglePin = async () => {
    const next = !alwaysOnTop;
    setAlwaysOnTop(next);
    if (mode === "float") {
      try {
        await api.pluginWindowCmd(getCurrentWindow().label, "setAlwaysOnTop", { enabled: next });
      } catch (e) {
        showNotice(`切换置顶失败：${errText(e)}`);
      }
    }
  };

  // 其它窗口（如搜索弹窗 / 单图浮窗 / 另一个画布窗口）切换画布或加入新图片后，
  // 本窗口重新获得焦点时刷新当前画布内容，保持同步。
  useEffect(() => {
    const onFocus = () => {
      if (!readyRef.current) return;
      void syncMetaFromServer().then((ok) => {
        if (ok) void refreshBoards();
      });
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refreshBoards, syncMetaFromServer]);

  const openSingleWindow = async (it: BoardItem) => {
    if (singleBusy) return;
    setSingleBusy(true);
    try {
      await openSingleBoardItemWindow(it);
    } catch (e) {
      showNotice(`打开单图浮窗失败：${errText(e)}`);
    } finally {
      setSingleBusy(false);
    }
  };

  const openFloatWindow = async () => {
    try {
      await api.pluginWindowOpen(BOARD_ID, BOARD_VIEW, {}, {
        key: BOARD_KEY,
        width: winRect?.width ?? 640,
        height: winRect?.height ?? 460,
        minWidth: 280,
        minHeight: 200,
        ...(winRect ? { x: winRect.x, y: winRect.y } : {}),
        decorations: true,
        transparent: false,
        resizable: true,
        alwaysOnTop,
        skipTaskbar: false,
        focused: true,
      });
    } catch (e) {
      showNotice(`打开参考图浮窗失败：${errText(e)}`);
    }
  };

  const sorted = useMemo(() => [...items].sort((a, b) => a.z - b.z), [items]);
  const selectedItem = useMemo(() => items.find((it) => it.id === selected) ?? null, [items, selected]);
  const zoomPct = Math.round(view.zoom * 100);

  return (
    <div className="flex h-full min-h-0 w-full flex-col bg-background text-foreground" style={{ opacity }}>
      {/* 极简工具栏：HeroUI Button / Tooltip / Slider */}
      <div className="flex h-[46px] shrink-0 items-center gap-2 overflow-x-auto border-b border-border bg-surface px-3">
        {mode === "main" && !embedded && <span className="mr-1 shrink-0 select-none whitespace-nowrap text-[13px] font-semibold">参考画布</span>}
        <Tooltip delay={300}>
          <Button
            size="sm"
            variant="secondary"
            isPending={boardBusy}
            onPress={openBoardDialog}
            className="h-8 max-w-[170px] shrink-0 gap-1.5 px-2.5 text-[12.5px]"
          >
            <FolderOpen className="h-3.5 w-3.5 shrink-0" />
            <span className="truncate">{boardName || "画布"}</span>
          </Button>
          <Tooltip.Content>画布管理：新建、打开、重命名或删除画布</Tooltip.Content>
        </Tooltip>
        <Tooltip delay={300}>
          <Button
            size="sm"
            variant="secondary"
            onPress={() => void saveNow()}
            className="h-8 shrink-0 gap-1.5 px-2.5 text-[12.5px]"
          >
            <Save className="h-3.5 w-3.5" />
            保存
          </Button>
          <Tooltip.Content>立即保存当前画布（布局平时也会自动保存）</Tooltip.Content>
        </Tooltip>
        <Tooltip delay={300}>
          <Button
            size="sm"
            variant="secondary"
            isDisabled={boardBusy}
            onPress={openBoardDialog}
            className="h-8 shrink-0 gap-1.5 px-2.5 text-[12.5px]"
          >
            <Plus className="h-3.5 w-3.5" />
            新建画布
          </Button>
          <Tooltip.Content>弹窗新建、打开或管理画布</Tooltip.Content>
        </Tooltip>
        <span className="mx-0.5 h-4 w-px shrink-0 bg-border" />
        <Button
          size="sm"
          variant="primary"
          isPending={busy}
          onPress={() => void pickImages()}
          className="h-8 shrink-0 gap-1.5 px-2.5 text-[12.5px]"
        >
          {busy ? null : <Plus className="h-3.5 w-3.5" />}
          添加图片
        </Button>
        <Tooltip delay={300}>
          <Button
            size="sm"
            variant="secondary"
            onPress={() => void pasteFromClipboard()}
            className="h-8 shrink-0 gap-1.5 px-2.5 text-[12.5px]"
          >
            <ImagePlus className="h-3.5 w-3.5" />
            粘贴
          </Button>
          <Tooltip.Content>粘贴剪贴板中的图片（也可直接按 Ctrl+V）</Tooltip.Content>
        </Tooltip>
        <Tooltip delay={300}>
          <Button
            size="sm"
            variant="secondary"
            isDisabled={!selectedItem}
            isPending={singleBusy}
            onPress={() => {
              if (selectedItem) void openSingleWindow(selectedItem);
            }}
            className="h-8 shrink-0 gap-1.5 px-2.5 text-[12.5px]"
          >
            {singleBusy ? null : <PictureInPicture2 className="h-3.5 w-3.5" />}
            单图浮窗
          </Button>
          <Tooltip.Content>只把选中的这张图片放到独立浮窗里显示</Tooltip.Content>
        </Tooltip>
        <Tooltip delay={300}>
          <Button
            size="sm"
            variant="secondary"
            isDisabled={!selectedItem}
            onPress={() => {
              if (selectedItem) setSaveTarget(selectedItem);
            }}
            className="h-8 shrink-0 gap-1.5 px-2.5 text-[12.5px]"
          >
            <LibraryBig className="h-3.5 w-3.5" />
            存入素材库
          </Button>
          <Tooltip.Content>把选中的图片存入素材库，可同时选择分类、标签和备注</Tooltip.Content>
        </Tooltip>
        <span className="mx-1 h-4 w-px shrink-0 bg-border" />
        <div className="flex shrink-0 items-center gap-2" title="参考图透明度">
          <span className="whitespace-nowrap text-[12px] text-muted">透明度</span>
          <Slider
            aria-label="参考图透明度"
            className="compact-slider w-[104px] shrink-0"
            value={opacity}
            minValue={0.2}
            maxValue={1}
            step={0.05}
            onChange={(v) => {
              if (typeof v === "number") setOpacity(v);
            }}
          >
            <Slider.Track>
              <Slider.Fill />
              <Slider.Thumb />
            </Slider.Track>
          </Slider>
          <span className="w-[34px] text-right font-mono text-[11.5px] text-foreground">{Math.round(opacity * 100)}%</span>
        </div>
        <div className="min-w-0 flex-1" />
        {mode === "float" ? (
          <Tooltip delay={300}>
            <Button
              size="sm"
              variant="secondary"
              onPress={() => void togglePin()}
              className={
                "h-8 shrink-0 gap-1.5 px-2.5 text-[12.5px] " +
                (alwaysOnTop ? "bg-accent-soft text-accent" : "text-muted")
              }
            >
              {alwaysOnTop ? <Pin className="h-3.5 w-3.5" /> : <PinOff className="h-3.5 w-3.5" />}
              {alwaysOnTop ? "已置顶" : "置顶"}
            </Button>
            <Tooltip.Content>{alwaysOnTop ? "已置顶：点击取消置顶" : "未置顶：点击置顶窗口"}</Tooltip.Content>
          </Tooltip>
        ) : (
          <Tooltip delay={300}>
            <Button
              size="sm"
              variant="secondary"
              onPress={() => void openFloatWindow()}
              className="h-8 shrink-0 gap-1.5 px-2.5 text-[12.5px]"
            >
              <PictureInPicture2 className="h-3.5 w-3.5" />
              浮窗显示
            </Button>
            <Tooltip.Content>在可置顶的独立小窗口中显示整块参考图画布（多图）；只显示一张请用「单图浮窗」</Tooltip.Content>
          </Tooltip>
        )}
      </div>

      {/* 主体：自由的参考图画布（图片本身不用 HeroUI 卡片包裹） */}
      <div className="flex min-h-0 flex-1">

      {/* 画布 */}
      <div
        ref={canvasRef}
        className="relative min-h-0 min-w-0 flex-1 cursor-grab overflow-hidden active:cursor-grabbing"
        style={{
          backgroundColor: "var(--surface-secondary)",
          backgroundImage: "radial-gradient(color-mix(in srgb, var(--muted) 22%, transparent) 1px, transparent 1px)",
          backgroundSize: "18px 18px",
          touchAction: "none",
        }}
        onPointerDown={onCanvasPointerDown}
        onPointerMove={onCanvasPointerMove}
        onPointerUp={onCanvasPointerUp}
        onPointerCancel={onCanvasPointerUp}
        onDragOver={onHtmlDragOver}
        onDragLeave={() => setDragOver(false)}
        onDrop={onHtmlDrop}
        onContextMenu={(e) => e.preventDefault()}
      >
        {sorted.map((it) => {
          const isSel = selected === it.id;
          return (
            <div
              key={it.id}
              data-item-id={it.id}
              className="group absolute left-0 top-0 cursor-move select-none"
              style={{
                transform: `translate(${view.panX + it.x * view.zoom}px, ${view.panY + it.y * view.zoom}px) scale(${it.scale * view.zoom})`,
                transformOrigin: "0 0",
                zIndex: Math.max(1, Math.round(it.z)),
              }}
              onPointerDown={(e) => onItemPointerDown(e, it)}
              onPointerMove={onItemPointerMove}
              onPointerUp={onItemPointerUp}
              onPointerCancel={onItemPointerUp}
              title={
                it.name +
                (it.width && it.height ? ` · ${it.width}×${it.height}` : "") +
                (it.author ? ` · ${it.author}` : "") +
                (it.source ? ` · ${searchSourceMeta(it.source)?.label ?? it.source}` : "")
              }
            >
              <div className={"relative rounded-[2px] " + (isSel ? "outline outline-2 outline-accent outline-offset-2" : "")}>
                <img
                  src={it.dataUrl}
                  alt={it.name}
                  draggable={false}
                  style={{ display: "block", width: it.width || undefined, height: it.height || undefined, maxWidth: "none", maxHeight: "none", imageRendering: "auto" }}
                />
                <button
                  type="button"
                  aria-label="删除图片"
                  title="删除图片（或选中后按 Delete）"
                  onPointerDown={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.stopPropagation();
                    void removeItem(it.id);
                  }}
                  className={
                    "absolute -right-2.5 -top-2.5 flex h-6 w-6 items-center justify-center rounded-full border border-border bg-surface text-muted shadow transition-opacity hover:bg-danger hover:text-danger-foreground " +
                    (isSel ? "opacity-100" : "opacity-0 hover:opacity-100 group-hover:opacity-100")
                  }
                  style={{ transform: `scale(${1 / Math.max(0.2, it.scale * view.zoom)})` }}
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
          );
        })}

        {loaded && items.length === 0 && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-6">
            <Card className="pointer-events-auto max-w-[420px] items-center gap-3 border border-dashed border-border bg-surface/90 px-8 py-7 text-center shadow-none">
              <ImagePlus className="h-9 w-9 text-muted" strokeWidth={1.6} />
              <div className="text-[14px] font-medium">把参考图放到这里</div>
              <div className="text-[12.5px] leading-5 text-muted">
                点击「添加图片」、把图片拖进窗口，或按 <Kbd>Ctrl+V</Kbd> 粘贴；
                在线搜图请打开左侧「找参考」，在搜索结果上点「＋」即可加入画布。
              </div>
              <Button variant="primary" size="sm" onPress={() => void pickImages()} className="mt-1 gap-1.5 px-3.5">
                <Plus className="h-3.5 w-3.5" />
                添加图片
              </Button>
            </Card>
          </div>
        )}

        {dragOver && (
          <div className="pointer-events-none absolute inset-2 flex items-center justify-center rounded-xl border-2 border-dashed border-accent bg-accent-soft text-[14px] font-medium text-accent">
            松开鼠标添加图片
          </div>
        )}
      </div>
      </div>

      {/* 底部状态条：缩放与提示（HeroUI Button） */}
      <div className="flex h-[30px] shrink-0 items-center gap-2 border-t border-border bg-surface px-3 text-[11.5px] text-muted">
        <span className="truncate">
          {notice ? (
            <span className="text-danger">{notice}</span>
          ) : (
            <>拖动图片摆位置 · 滚轮缩放图片（空白处滚轮缩放画布）· 拖空白处平移画布 · Delete 删除选中图片</>
          )}
        </span>
        <div className="flex-1" />
        <span className="tabular-nums">{items.length} 张</span>
        <Button
          isIconOnly
          size="sm"
          variant="ghost"
          aria-label="缩小画布"
          onPress={() => zoomCanvasBy(1 / 1.2)}
          className="h-6 w-6 min-w-6 text-muted"
        >
          <Minus className="h-3 w-3" />
        </Button>
        <Button
          size="sm"
          variant="ghost"
          onPress={fitView}
          className="h-6 min-w-0 px-1.5 font-mono text-[11.5px] tabular-nums text-muted"
        >
          {zoomPct}%
        </Button>
        <Button
          isIconOnly
          size="sm"
          variant="ghost"
          aria-label="放大画布"
          onPress={() => zoomCanvasBy(1.2)}
          className="h-6 w-6 min-w-6 text-muted"
        >
          <Plus className="h-3 w-3" />
        </Button>
        {selectedItem?.pageUrl && (
          <Button
            size="sm"
            variant="ghost"
            onPress={() =>
              void openExternal(selectedItem.pageUrl || "").then((ok) => {
                if (!ok) showNotice("打开作品页面失败");
              })
            }
            className="h-6 max-w-[240px] min-w-0 gap-1 px-1.5 text-[11.5px] text-muted"
          >
            <ExternalLink className="h-3 w-3 shrink-0" />
            <span className="truncate">来源：{selectedItem.author || searchSourceMeta(selectedItem.source || "")?.label || "在线图片"}</span>
          </Button>
        )}
        {selected && (
          <Button
            isIconOnly
            size="sm"
            variant="ghost"
            aria-label="删除选中的图片"
            onPress={() => void removeItem(selected)}
            className="h-6 w-6 min-w-6 text-muted hover:text-danger"
          >
            <Trash2 className="h-3 w-3" />
          </Button>
        )}
      </div>

      {saveTarget && (
        <SaveToLibraryDialog
          item={saveTarget}
          onClose={() => setSaveTarget(null)}
          onSaved={(message) => showNotice(message)}
        />
      )}
      {boardDialogOpen && (
        <BoardDialog
          boards={boards}
          activeId={boardId}
          busy={boardBusy}
          onClose={() => setBoardDialogOpen(false)}
          onOpen={openBoard}
          onCreate={createBoard}
          onRename={renameBoard}
          onDelete={deleteBoard}
        />
      )}
    </div>
  );
}
