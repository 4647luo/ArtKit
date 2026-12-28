// 调色面板工作区：多套自定义面板、模块拖拽排序 / 缩放 / 折叠 / 增删、
// 当前色快捷栏、前景背景、最近使用、多调色板与图片取色。
// 只负责调色面板内部 UI 与本地数据；窗口尺寸、Tauri、绘画软件同步留在 PaletteWindow。

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties, PointerEvent as ReactPointerEvent } from "react";
import {
  Blend,
  ChevronDown,
  ChevronRight,
  Circle,
  Contrast,
  Copy,
  ExternalLink,
  Grid,
  GripVertical,
  History,
  Image,
  Layers,
  Palette,
  Pipette,
  Plus,
  SlidersHorizontal,
  Square,
  Star,
  Sun,
  Trash2,
  X,
} from "lucide-react";
import {
  createDefaultProfiles,
  loadActiveCollectionId,
  loadCollections,
  loadFavorites,
  loadFgBg,
  loadRecent,
  makeCollectionId,
  MAX_PALETTE_COLORS,
  MAX_RECENT,
  MODULE_DEFS,
  moduleDef,
  normalizeHexColor,
  normalizeHexList,
  parseHexInput,
  pushRecentColor,
  saveActiveCollectionId,
  saveCollections,
  saveFavorites,
  saveFgBg,
  saveRecent,
  applyLegacyLayout,
  legacyLayoutOf,
  loadWorkspaceStore,
  saveWorkspaceStore,
  sameRgbColor,
  type ModuleDef,
  type ModuleId,
  type PaletteCollection,
  type PaletteProfile,
  type RGB,
  type WorkspaceModule,
  type WorkspaceStore,
} from "./paletteModel";
import { PaletteModuleBody, type PaletteWorkspaceBindings } from "./paletteWidgets";
import { cp, type HistoryListResult } from "./cp";

/* ============================== 工作区状态 ============================== */

export interface PaletteWorkspaceApi {
  store: WorkspaceStore;
  active: PaletteProfile;
  activeId: string;
  setActiveId: (id: string) => void;
  updateModule: (id: ModuleId, patch: Partial<WorkspaceModule>) => void;
  addModule: (id: ModuleId) => void;
  removeModule: (id: ModuleId) => void;
  moveModule: (dragged: ModuleId, target: ModuleId, after: boolean) => void;
  createProfile: () => void;
  duplicateProfile: () => void;
  renameActive: (name: string) => void;
  deleteActive: () => void;
  resetActive: () => void;
  applyLegacyLayoutIds: (layout: { left?: string[]; right?: string[] } | null | undefined) => void;
  legacyLayout: { left: string[]; right: string[] };
}

function makeProfileId(): string {
  return `custom-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
}

function cloneModules(modules: WorkspaceModule[]): WorkspaceModule[] {
  return modules.map((m) => ({ ...m, channelOrder: m.channelOrder ? [...m.channelOrder] : undefined }));
}

export function usePaletteWorkspaces(): PaletteWorkspaceApi {
  const [store, setStore] = useState<WorkspaceStore>(loadWorkspaceStore);
  useEffect(() => {
    saveWorkspaceStore(store);
  }, [store]);

  const active = useMemo<PaletteProfile>(() => {
    return store.profiles.find((p) => p.id === store.activeId) ?? store.profiles[0] ?? createDefaultProfiles()[0];
  }, [store]);

  const updateActive = useCallback((fn: (profile: PaletteProfile) => PaletteProfile) => {
    setStore((s) => ({
      ...s,
      profiles: s.profiles.map((p) => (p.id === s.activeId ? fn(p) : p)),
    }));
  }, []);

  const setActiveId = useCallback((id: string) => {
    setStore((s) => (s.profiles.some((p) => p.id === id) ? { ...s, activeId: id } : s));
  }, []);

  const updateModule = useCallback(
    (id: ModuleId, patch: Partial<WorkspaceModule>) => {
      updateActive((p) => ({
        ...p,
        modules: p.modules.map((m) => (m.id === id ? { ...m, ...patch } : m)),
      }));
    },
    [updateActive],
  );

  const addModule = useCallback(
    (id: ModuleId) => {
      if (!moduleDef(id)) return;
      updateActive((p) => (p.modules.some((m) => m.id === id) ? p : { ...p, modules: [...p.modules, { id, span: 12 }] }));
    },
    [updateActive],
  );

  const removeModule = useCallback(
    (id: ModuleId) => {
      updateActive((p) => ({ ...p, modules: p.modules.filter((m) => m.id !== id) }));
    },
    [updateActive],
  );

  const moveModule = useCallback(
    (dragged: ModuleId, target: ModuleId, after: boolean) => {
      if (dragged === target) return;
      updateActive((p) => {
        const from = p.modules.find((m) => m.id === dragged);
        if (!from || !p.modules.some((m) => m.id === target)) return p;
        const rest = p.modules.filter((m) => m.id !== dragged);
        const idx = rest.findIndex((m) => m.id === target);
        const next = rest.slice();
        next.splice(idx + (after ? 1 : 0), 0, from);
        return { ...p, modules: next };
      });
    },
    [updateActive],
  );

  const createProfile = useCallback(() => {
    setStore((s) => {
      const cur = s.profiles.find((p) => p.id === s.activeId) ?? s.profiles[0];
      const customCount = s.profiles.filter((p) => !p.builtin).length;
      const profile: PaletteProfile = {
        id: makeProfileId(),
        name: `自定义面板 ${customCount + 1}`.slice(0, 24),
        modules: cloneModules(cur?.modules ?? []),
      };
      return { activeId: profile.id, profiles: [...s.profiles, profile] };
    });
  }, []);

  const duplicateProfile = useCallback(() => {
    setStore((s) => {
      const cur = s.profiles.find((p) => p.id === s.activeId) ?? s.profiles[0];
      if (!cur) return s;
      const profile: PaletteProfile = {
        id: makeProfileId(),
        name: `${cur.name} 副本`.slice(0, 24),
        modules: cloneModules(cur.modules),
      };
      return { activeId: profile.id, profiles: [...s.profiles, profile] };
    });
  }, []);

  const renameActive = useCallback(
    (name: string) => {
      const clean = name.trim().slice(0, 24);
      if (!clean) return;
      updateActive((p) => ({ ...p, name: clean }));
    },
    [updateActive],
  );

  const deleteActive = useCallback(() => {
    setStore((s) => {
      const cur = s.profiles.find((p) => p.id === s.activeId);
      if (!cur || cur.builtin) return s;
      const remaining = s.profiles.filter((p) => p.id !== cur.id);
      if (remaining.length === 0) return s;
      return { activeId: remaining[0].id, profiles: remaining };
    });
  }, []);

  const resetActive = useCallback(() => {
    setStore((s) => {
      const cur = s.profiles.find((p) => p.id === s.activeId);
      if (!cur || !cur.builtin) return s;
      const def = createDefaultProfiles().find((p) => p.id === cur.id);
      if (!def) return s;
      return {
        ...s,
        profiles: s.profiles.map((p) => (p.id === cur.id ? { ...def } : p)),
      };
    });
  }, []);

  const applyLegacyLayoutIds = useCallback(
    (layout: { left?: string[]; right?: string[] } | null | undefined) => {
      const incoming = normalizeHexlessLayout(layout);
      if (!incoming.length) return;
      updateActive((p) => {
        const curIds = p.modules.map((m) => m.id);
        if (curIds.length === incoming.length && curIds.every((id, i) => id === incoming[i])) return p;
        return { ...p, modules: applyLegacyLayout(p, layout) };
      });
    },
    [updateActive],
  );

  const legacyLayout = useMemo(() => legacyLayoutOf(active), [active]);

  return {
    store,
    active,
    activeId: active.id,
    setActiveId,
    updateModule,
    addModule,
    removeModule,
    moveModule,
    createProfile,
    duplicateProfile,
    renameActive,
    deleteActive,
    resetActive,
    applyLegacyLayoutIds,
    legacyLayout,
  };
}

function normalizeHexlessLayout(layout: { left?: string[]; right?: string[] } | null | undefined): ModuleId[] {
  const ids: ModuleId[] = [];
  for (const raw of [...(layout?.left ?? []), ...(layout?.right ?? [])]) {
    if (typeof raw === "string" && moduleDef(raw as ModuleId) && !ids.includes(raw as ModuleId)) ids.push(raw as ModuleId);
  }
  return ids;
}

/* ============================== 小工具 ============================== */

const MODULE_ICONS: Record<ModuleDef["icon"], typeof Palette> = {
  wheel: Palette,
  ring: Circle,
  square: Square,
  sliders: SlidersHorizontal,
  swatches: Grid,
  history: History,
  fg: Pipette,
  extract: Image,
  tones: Sun,
  related: Contrast,
  cangse: Layers,
  gradient: Blend,
};

function ModuleIcon({ def }: { def: ModuleDef }) {
  const Icon = MODULE_ICONS[def.icon] ?? Palette;
  return <Icon className="h-3 w-3 shrink-0 text-muted" />;
}

function arraysEqual(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((v, i) => v === b[i]);
}

/* ============================== 主组件 ============================== */

export interface PaletteWorkspaceProps {
  rgb: RGB;
  hex: string;
  onChange: (rgb: RGB) => void;
  workspace: PaletteWorkspaceApi;
  editMode: boolean;
  panelWidth: number;
  onPopout: (id: ModuleId) => void;
  openModuleId: ModuleId | null;
  onCopyText: (text: string) => Promise<void> | void;
}

export function PaletteWorkspace({
  rgb,
  hex,
  onChange,
  workspace,
  editMode,
  panelWidth,
  onPopout,
  openModuleId,
  onCopyText,
}: PaletteWorkspaceProps) {
  const { active: profile } = workspace;
  const [bg, setBg] = useState<RGB>(() => loadFgBg().bg);
  const [favorites, setFavorites] = useState<string[]>(loadFavorites);
  const favoritesRef = useRef(favorites);
  favoritesRef.current = favorites;
  const [collections, setCollections] = useState<PaletteCollection[]>(loadCollections);
  const [activeCollectionId, setActiveCollectionId] = useState<string>(() => {
    const saved = loadActiveCollectionId();
    const loaded = loadCollections();
    return saved && loaded.some((c) => c.id === saved) ? saved : loaded[0]?.id ?? "default";
  });
  const [recent, setRecent] = useState<string[]>(loadRecent);
  const [notice, setNotice] = useState<string | null>(null);
  const noticeTimer = useRef<number | null>(null);

  const rgbRef = useRef(rgb);
  rgbRef.current = rgb;
  const collectionsRef = useRef(collections);
  collectionsRef.current = collections;

  // 调色板 / 收藏 / 最近使用 / 前景背景持久化
  useEffect(() => saveFavorites(favorites), [favorites]);
  useEffect(() => saveCollections(collections), [collections]);
  useEffect(() => {
    saveActiveCollectionId(activeCollectionId);
  }, [activeCollectionId]);
  useEffect(() => saveRecent(recent), [recent]);
  useEffect(() => {
    const timer = window.setTimeout(() => saveFgBg({ fg: rgb, bg }), 260);
    return () => window.clearTimeout(timer);
  }, [rgb, bg]);

  // 确保当前调色板 id 始终有效
  useEffect(() => {
    if (collections.length > 0 && !collections.some((c) => c.id === activeCollectionId)) {
      setActiveCollectionId(collections[0].id);
    }
  }, [collections, activeCollectionId]);

  // 合并后端取色历史（最近 10 条）
  useEffect(() => {
    let cancelled = false;
    void cp<HistoryListResult>("history.list", { limit: 10 })
      .then((res) => {
        if (cancelled || !res || !Array.isArray(res.entries)) return;
        const backendHexes = normalizeHexList(
          res.entries.map((e) => e.hex),
          MAX_RECENT,
        );
        if (!backendHexes.length) return;
        setRecent((prev) => normalizeHexList([...backendHexes, ...prev], MAX_RECENT));
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  // 当前色稳定 600ms 后记入「最近使用」
  useEffect(() => {
    const timer = window.setTimeout(() => {
      const norm = normalizeHexColor(hex);
      if (!norm) return;
      setRecent((prev) => {
        const next = pushRecentColor(prev, norm);
        return arraysEqual(prev, next) ? prev : next;
      });
    }, 600);
    return () => window.clearTimeout(timer);
  }, [hex]);

  // 复制反馈
  const copyText = useCallback(
    (text: string, label?: string) => {
      void Promise.resolve(onCopyText(text))
        .then(() => {
          setNotice(`已复制 ${label ?? text}`);
          if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
          noticeTimer.current = window.setTimeout(() => setNotice(null), 1400);
        })
        .catch(() => {
          setNotice("复制失败");
          if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
          noticeTimer.current = window.setTimeout(() => setNotice(null), 1400);
        });
    },
    [onCopyText],
  );
  useEffect(
    () => () => {
      if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
    },
    [],
  );

  const swapFgBg = useCallback(() => {
    const current = rgbRef.current;
    const previousBg = bg;
    setBg(current);
    if (!sameRgbColor(current, previousBg)) onChange(previousBg);
  }, [bg, onChange]);

  const toggleFavorite = useCallback(
    (value: string) => {
      const norm = normalizeHexColor(value);
      if (!norm) return;
      const wasFavorite = favoritesRef.current.includes(norm);
      setFavorites((prev) => (prev.includes(norm) ? prev.filter((x) => x !== norm) : normalizeHexList([norm, ...prev], 32)));
      setNotice(wasFavorite ? `已取消收藏 ${norm}` : `已收藏 ${norm}`);
      if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
      noticeTimer.current = window.setTimeout(() => setNotice(null), 1400);
    },
    [],
  );

  const updateCollectionColors = useCallback((id: string, colors: string[]) => {
    setCollections((prev) =>
      prev.map((c) => (c.id === id ? { ...c, colors: normalizeHexList(colors, MAX_PALETTE_COLORS) } : c)),
    );
  }, []);

  const createCollection = useCallback(
    (name: string) => {
      const clean = name.trim().slice(0, 20) || "新色板";
      const id = makeCollectionId();
      setCollections((prev) => [...prev, { id, name: clean, colors: [] }]);
      setActiveCollectionId(id);
    },
    [],
  );

  const renameCollection = useCallback((id: string, name: string) => {
    const clean = name.trim().slice(0, 20);
    if (!clean) return;
    setCollections((prev) => prev.map((c) => (c.id === id ? { ...c, name: clean } : c)));
  }, []);

  const deleteCollection = useCallback((id: string) => {
    const cur = collectionsRef.current;
    if (cur.length <= 1) return;
    const next = cur.filter((c) => c.id !== id);
    if (next.length === cur.length) return;
    setCollections(next);
    setActiveCollectionId((active) => (active === id ? next[0]?.id ?? "default" : active));
  }, []);

  const clearRecent = useCallback(() => {
    setRecent([]);
    // 同时清掉后端取色历史，避免下次打开面板时旧记录又被合并回来。
    void cp("history.clear", {}).catch(() => undefined);
  }, []);

  const bindings = useMemo<PaletteWorkspaceBindings>(
    () => ({
      bg,
      onSwap: swapFgBg,
      copyText,
      recent,
      onClearRecent: clearRecent,
      collections,
      activeCollectionId,
      onSelectCollection: setActiveCollectionId,
      onCreateCollection: createCollection,
      onRenameCollection: renameCollection,
      onDeleteCollection: deleteCollection,
      onCollectionColorsChange: updateCollectionColors,
      favorites,
      onToggleFavorite: toggleFavorite,
    }),
    [
      bg,
      swapFgBg,
      copyText,
      recent,
      clearRecent,
      collections,
      activeCollectionId,
      createCollection,
      renameCollection,
      deleteCollection,
      updateCollectionColors,
      favorites,
      toggleFavorite,
    ],
  );

  /* ---- 当前色输入框 ---- */
  const [hexDraft, setHexDraft] = useState(hex);
  const hexFocusedRef = useRef(false);
  useEffect(() => {
    if (!hexFocusedRef.current) setHexDraft(hex);
  }, [hex]);
  const commitHexDraft = () => {
    const parsed = parseHexInput(hexDraft);
    if (parsed) onChange(parsed);
    else setHexDraft(hex);
  };

  /* ---- 模块拖拽排序 / 缩放 ---- */
  const gridRef = useRef<HTMLDivElement | null>(null);
  const [dragId, setDragId] = useState<ModuleId | null>(null);
  const [dropTarget, setDropTarget] = useState<{ id: ModuleId; after: boolean } | null>(null);
  const dropTargetRef = useRef<{ id: ModuleId; after: boolean } | null>(null);
  dropTargetRef.current = dropTarget;
  const lastPointer = useRef<{ x: number; y: number }>({ x: 0, y: 0 });

  const beginModuleDrag = (e: ReactPointerEvent<HTMLButtonElement>, id: ModuleId) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    setDragId(id);
    setDropTarget(null);
    lastPointer.current = { x: e.clientX, y: e.clientY };
    const move = (ev: PointerEvent) => {
      lastPointer.current = { x: ev.clientX, y: ev.clientY };
      const el = document.elementFromPoint(ev.clientX, ev.clientY)?.closest?.("[data-workspace-module]") as HTMLElement | null;
      const targetId = el?.dataset.workspaceModule as ModuleId | undefined;
      if (!targetId || targetId === id) {
        dropTargetRef.current = null;
        setDropTarget(null);
        return;
      }
      const rect = el!.getBoundingClientRect();
      const next = { id: targetId, after: ev.clientY > rect.top + rect.height / 2 };
      dropTargetRef.current = next;
      setDropTarget(next);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      const target = dropTargetRef.current;
      setDragId(null);
      setDropTarget(null);
      if (target && target.id !== id) workspace.moveModule(id, target.id, target.after);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  const [resizing, setResizing] = useState<{ id: ModuleId; span: number } | null>(null);
  const resizingRef = useRef<{ id: ModuleId; span: number } | null>(null);
  resizingRef.current = resizing;
  const beginResize = (e: ReactPointerEvent<HTMLButtonElement>, mod: WorkspaceModule) => {
    if (e.button !== 0 || editMode === false) return;
    e.preventDefault();
    e.stopPropagation();
    const gridW = gridRef.current?.clientWidth ?? 344;
    const colW = Math.max(1, gridW / 12);
    const startX = e.clientX;
    const startSpan = mod.span ?? 12;
    setResizing({ id: mod.id, span: startSpan });
    resizingRef.current = { id: mod.id, span: startSpan };
    const move = (ev: PointerEvent) => {
      const span = Math.round(Math.max(6, Math.min(12, startSpan + (ev.clientX - startX) / colW)));
      setResizing({ id: mod.id, span });
      resizingRef.current = { id: mod.id, span };
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      const cur = resizingRef.current;
      setResizing(null);
      if (cur && cur.id === mod.id) workspace.updateModule(mod.id, { span: cur.span });
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  const narrow = panelWidth < 420;
  const [renaming, setRenaming] = useState(false);
  const [nameDraft, setNameDraft] = useState(profile.name);
  useEffect(() => {
    setRenaming(false);
    setNameDraft(profile.name);
  }, [profile.id, profile.name]);
  const commitRename = () => {
    if (nameDraft.trim()) workspace.renameActive(nameDraft);
    setRenaming(false);
  };

  const activeColors = collections.find((c) => c.id === activeCollectionId)?.colors ?? [];
  const activeHex = normalizeHexColor(hex) ?? hex;
  const modules = profile.modules;
  const availableModules = MODULE_DEFS.filter((d) => !modules.some((m) => m.id === d.id));

  return (
    <div className="relative min-w-0 text-[var(--foreground)]">
      {/* 当前色快捷栏：前景背景 / HEX 输入 / 复制 / 收藏 */}
      <div className="flex h-[34px] shrink-0 items-center gap-1 border-b border-[var(--separator)] bg-[var(--pal-header-bg)] px-1.5">
        <button
          type="button"
          title={`前景色 ${activeHex}`}
          aria-label="前景色"
          onClick={() => copyText(activeHex, "HEX")}
          className="h-[22px] w-[24px] shrink-0 rounded-[2px] border border-[var(--pal-track-border)]"
          style={{ backgroundColor: activeHex }}
        />
        <button
          type="button"
          title="交换前景 / 背景色"
          aria-label="交换前景背景色"
          onClick={swapFgBg}
          className="flex h-[22px] w-[20px] shrink-0 items-center justify-center rounded-[2px] border border-border text-muted hover:border-accent/60 hover:text-accent"
        >
          <span
            className="block h-[13px] w-[13px] rounded-[1px] border border-[var(--pal-track-border)]"
            style={{ backgroundColor: `rgb(${bg.r}, ${bg.g}, ${bg.b})` }}
          />
        </button>
        <input
          value={hexDraft}
          aria-label="当前颜色 HEX"
          spellCheck={false}
          maxLength={7}
          onFocus={(e) => {
            hexFocusedRef.current = true;
            e.target.select();
          }}
          onChange={(e) => {
            setHexDraft(e.target.value);
            const parsed = parseHexInput(e.target.value);
            if (parsed) onChange(parsed);
          }}
          onBlur={() => {
            hexFocusedRef.current = false;
            commitHexDraft();
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              commitHexDraft();
              (e.target as HTMLInputElement).blur();
            } else if (e.key === "Escape") {
              setHexDraft(hex);
              (e.target as HTMLInputElement).blur();
            }
          }}
          className="h-[22px] min-w-[64px] flex-1 rounded-[2px] border border-border bg-field px-1.5 font-mono text-[11px] font-semibold uppercase text-foreground outline-none focus:border-accent"
        />
        <button
          type="button"
          title="复制 HEX"
          aria-label="复制 HEX"
          onClick={() => copyText(activeHex, "HEX")}
          className="flex h-[22px] w-[24px] shrink-0 items-center justify-center rounded-[2px] border border-border text-muted hover:border-accent/60 hover:text-accent"
        >
          <Copy className="h-3 w-3" />
        </button>
        <button
          type="button"
          title="复制 RGB"
          aria-label="复制 RGB"
          onClick={() => copyText(`rgb(${rgb.r}, ${rgb.g}, ${rgb.b})`, "RGB")}
          className="flex h-[22px] shrink-0 items-center justify-center rounded-[2px] border border-border px-1.5 text-[10px] font-medium text-muted hover:border-accent/60 hover:text-accent"
        >
          RGB
        </button>
        <button
          type="button"
          title={favorites.includes(activeHex) ? "取消收藏当前色" : "收藏当前色"}
          aria-label={favorites.includes(activeHex) ? "取消收藏当前色" : "收藏当前色"}
          onClick={() => toggleFavorite(activeHex)}
          className={
            "flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[2px] border " +
            (favorites.includes(activeHex)
              ? "border-amber-400/70 text-amber-400"
              : "border-border text-muted hover:text-amber-400")
          }
        >
          <Star className="h-3 w-3" fill={favorites.includes(activeHex) ? "currentColor" : "none"} />
        </button>
      </div>

      {/* 编辑模式：工作区管理 */}
      {editMode && (
        <div className="border-b border-[var(--separator)] bg-surface-secondary/60 px-1.5 py-1">
          <div className="flex flex-wrap items-center gap-1">
            <button
              type="button"
              onClick={workspace.createProfile}
              title="基于当前布局新建一个自定义面板"
              className="inline-flex h-[22px] items-center gap-1 rounded-[2px] border border-border bg-surface px-1.5 text-[10px] text-foreground hover:border-accent/60 hover:text-accent"
            >
              <Plus className="h-2.5 w-2.5" />
              新建面板
            </button>
            <button
              type="button"
              onClick={workspace.duplicateProfile}
              title="复制当前布局为新面板"
              className="inline-flex h-[22px] items-center rounded-[2px] border border-border bg-surface px-1.5 text-[10px] text-foreground hover:border-accent/60 hover:text-accent"
            >
              复制
            </button>
            {renaming ? (
              <span className="inline-flex min-w-0 flex-1 items-center gap-1">
                <input
                  autoFocus
                  value={nameDraft}
                  maxLength={24}
                  onChange={(e) => setNameDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") commitRename();
                    if (e.key === "Escape") {
                      setNameDraft(profile.name);
                      setRenaming(false);
                    }
                  }}
                  aria-label="面板名称"
                  className="h-[22px] min-w-0 flex-1 rounded-[2px] border border-accent/60 bg-field px-1 text-[10px] text-foreground outline-none"
                />
                <button
                  type="button"
                  onClick={commitRename}
                  className="h-[22px] rounded-[2px] border border-accent/60 bg-accent px-1.5 text-[10px] text-white"
                >
                  保存
                </button>
              </span>
            ) : (
              <button
                type="button"
                onClick={() => {
                  setNameDraft(profile.name);
                  setRenaming(true);
                }}
                title="重命名当前面板"
                className="inline-flex h-[22px] items-center rounded-[2px] border border-border bg-surface px-1.5 text-[10px] text-foreground hover:border-accent/60 hover:text-accent"
              >
                重命名
              </button>
            )}
            {profile.builtin ? (
              <button
                type="button"
                onClick={workspace.resetActive}
                title="恢复该默认布局的初始模块"
                className="inline-flex h-[22px] items-center rounded-[2px] border border-border bg-surface px-1.5 text-[10px] text-muted hover:text-foreground"
              >
                恢复默认
              </button>
            ) : (
              <button
                type="button"
                onClick={workspace.deleteActive}
                title="删除当前自定义面板（至少保留一个面板）"
                className="inline-flex h-[22px] items-center gap-1 rounded-[2px] border border-border bg-surface px-1.5 text-[10px] text-muted hover:border-danger/60 hover:text-danger"
              >
                <Trash2 className="h-2.5 w-2.5" />
                删除
              </button>
            )}
          </div>
          <div className="mt-0.5 text-[9.5px] leading-4 text-muted">拖拽模块左侧握柄排序；拖模块右下角调宽度；标题栏可折叠任一模块。</div>
        </div>
      )}

      {/* 模块栅格 */}
      <div
        ref={gridRef}
        className="grid min-w-0 items-start"
        style={{ gridTemplateColumns: "repeat(12, minmax(0, 1fr))" }}
      >
        {modules.length === 0 && (
          <div className="col-span-12 px-3 py-6 text-center text-[11px] text-muted">
            当前面板还没有模块。点右上角编辑按钮，从模块库里添加色轮、滑块或颜色管理组件。
          </div>
        )}
        {modules.map((mod) => {
          const def = moduleDef(mod.id);
          if (!def) return null;
          const previewSpan = resizing?.id === mod.id ? resizing.span : mod.span ?? 12;
          const span = narrow ? 12 : Math.max(6, Math.min(12, previewSpan));
          const isDropTarget = dropTarget?.id === mod.id;
          const style: CSSProperties = {
            gridColumn: `span ${span} / span ${span}`,
            borderTop: isDropTarget && !dropTarget?.after ? "2px solid var(--accent)" : undefined,
            borderBottom: isDropTarget && dropTarget?.after ? "2px solid var(--accent)" : undefined,
            opacity: dragId === mod.id ? 0.55 : 1,
          };
          return (
            <section
              key={mod.id}
              data-workspace-module={mod.id}
              style={style}
              className="relative min-w-0 border-b border-[var(--separator)]"
            >
              <header className="flex h-[26px] items-center gap-0.5 pl-1 pr-1">
                {editMode && (
                  <button
                    type="button"
                    title="拖拽调整模块顺序"
                    aria-label={`拖拽 ${def.title}`}
                    onPointerDown={(e) => beginModuleDrag(e, mod.id)}
                    className="flex h-[22px] w-[16px] shrink-0 cursor-grab items-center justify-center rounded-[2px] text-muted hover:bg-surface-secondary hover:text-foreground active:cursor-grabbing"
                  >
                    <GripVertical className="h-3 w-3" />
                  </button>
                )}
                <button
                  type="button"
                  title={mod.collapsed ? `展开 ${def.title}` : `折叠 ${def.title}`}
                  aria-expanded={!mod.collapsed}
                  onClick={() => workspace.updateModule(mod.id, { collapsed: !mod.collapsed })}
                  className="flex h-[22px] min-w-0 flex-1 items-center gap-1 rounded-[2px] px-1 text-left hover:bg-surface-secondary/70"
                >
                  <ModuleIcon def={def} />
                  <span className="truncate text-[11px] font-semibold tracking-tight text-foreground">{def.title}</span>
                  {mod.collapsed && <span className="shrink-0 text-[9px] text-muted">已折叠</span>}
                </button>
                {def.popout && (
                  <button
                    type="button"
                    title={openModuleId === mod.id ? "收起独立弹窗" : `弹出 ${def.title}`}
                    aria-label={openModuleId === mod.id ? "收起独立弹窗" : `弹出 ${def.title}`}
                    onClick={() => onPopout(mod.id)}
                    className={
                      "flex h-[22px] w-[20px] shrink-0 items-center justify-center rounded-[2px] hover:bg-surface-secondary " +
                      (openModuleId === mod.id ? "text-accent" : "text-muted hover:text-foreground")
                    }
                  >
                    <ExternalLink className="h-3 w-3" />
                  </button>
                )}
                <button
                  type="button"
                  title={mod.collapsed ? "展开" : "折叠"}
                  aria-label={mod.collapsed ? `展开 ${def.title}` : `折叠 ${def.title}`}
                  onClick={() => workspace.updateModule(mod.id, { collapsed: !mod.collapsed })}
                  className="flex h-[22px] w-[20px] shrink-0 items-center justify-center rounded-[2px] text-muted hover:bg-surface-secondary hover:text-foreground"
                >
                  {mod.collapsed ? <ChevronRight className="h-3 w-3" /> : <ChevronDown className="h-3 w-3" />}
                </button>
                {editMode && (
                  <button
                    type="button"
                    title={`从当前面板移除 ${def.title}`}
                    aria-label={`移除 ${def.title}`}
                    onClick={() => workspace.removeModule(mod.id)}
                    className="flex h-[22px] w-[18px] shrink-0 items-center justify-center rounded-[2px] text-muted hover:bg-danger/15 hover:text-danger"
                  >
                    <X className="h-3 w-3" />
                  </button>
                )}
              </header>
              {!mod.collapsed && (
                <div className="px-2 pb-2 pt-0.5">
                  <PaletteModuleBody
                    def={def}
                    rgb={rgb}
                    onChange={onChange}
                    hex={activeHex}
                    swatches={activeColors}
                    onAddSwatch={() => {
                      const col = collectionsRef.current.find((c) => c.id === activeCollectionId);
                      if (col && !col.colors.includes(activeHex)) {
                        updateCollectionColors(col.id, [activeHex, ...col.colors].slice(0, MAX_PALETTE_COLORS));
                      }
                    }}
                    onRemoveSwatch={(value) => updateCollectionColors(activeCollectionId, (collectionsRef.current.find((c) => c.id === activeCollectionId)?.colors ?? []).filter((x) => x !== value))}
                    channelOrder={mod.channelOrder}
                    onChannelOrderChange={(order) => workspace.updateModule(mod.id, { channelOrder: order })}
                    gradient={{ from: mod.gradientFrom, to: mod.gradientTo, at: mod.gradientAt }}
                    onGradientChange={(patch) =>
                      workspace.updateModule(mod.id, {
                        gradientFrom: patch.from,
                        gradientTo: patch.to,
                        gradientAt: patch.at,
                      })
                    }
                    bindings={bindings}
                  />
                </div>
              )}
              {editMode && !mod.collapsed && !narrow && (
                <button
                  type="button"
                  title="拖动调整模块宽度（半行 / 整行）"
                  aria-label={`调整 ${def.title} 宽度`}
                  onPointerDown={(e) => beginResize(e, mod)}
                  className="absolute bottom-0 right-0 h-3.5 w-3.5 cursor-nwse-resize touch-none text-muted/70 hover:text-accent"
                >
                  <svg viewBox="0 0 14 14" className="h-full w-full" aria-hidden>
                    <path d="M13 5 L5 13 M13 9 L9 13" stroke="currentColor" strokeWidth="1.2" fill="none" strokeLinecap="round" />
                  </svg>
                </button>
              )}
            </section>
          );
        })}
      </div>

      {/* 编辑模式：模块库 */}
      {editMode && (
        <div className="border-t border-[var(--separator)] px-1.5 py-1.5">
          <div className="mb-1 text-[10px] font-medium text-muted">添加模块</div>
          {availableModules.length === 0 ? (
            <div className="text-[10px] text-muted">所有模块都已加入当前面板。</div>
          ) : (
            <div className="flex flex-wrap gap-1">
              {availableModules.map((def) => (
                <button
                  key={def.id}
                  type="button"
                  title={def.hint}
                  onClick={() => workspace.addModule(def.id)}
                  className="inline-flex h-[22px] items-center gap-1 rounded-[2px] border border-border bg-surface px-1.5 text-[10px] text-foreground hover:border-accent/60 hover:text-accent"
                >
                  <Plus className="h-2.5 w-2.5" />
                  {def.title}
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      {notice && (
        <div className="pointer-events-none sticky bottom-1 mx-auto mt-1 w-fit rounded-[3px] border border-border bg-[var(--pal-pop-bg)] px-2 py-0.5 text-[10px] text-foreground shadow">
          {notice}
        </div>
      )}
    </div>
  );
}

export type { PaletteProfile };