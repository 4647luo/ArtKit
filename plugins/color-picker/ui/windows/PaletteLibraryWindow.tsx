import { useCallback, useEffect, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Check, GripVertical, Plus, X } from "lucide-react";
import { api } from "@/plugin-sdk";
import { applyTheme } from "@/plugin-sdk";
import {
  EV_PALETTE_LIBRARY_CLOSE,
  EV_PALETTE_LIBRARY_DRAG,
  EV_PALETTE_STATE,
  MODULE_DEFS,
  PALETTE_THEME_VARS,
  paletteSurfaceVars,
  type ModuleId,
} from "./PaletteWindow";

interface Layout {
  left: string[];
  right: string[];
}

/** 独立的「添加模块」窗口：把模块拖到调色面板的左右栏即可添加，也可点击添加到左栏。 */
export function PaletteLibraryWindow() {
  const [layout, setLayout] = useState<Layout>({ left: [], right: [] });
  const [themePref, setThemePref] = useState<"system" | "light" | "dark">("system");
  const [systemDark, setSystemDark] = useState(() => window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? false);
  const [dragging, setDragging] = useState<ModuleId | null>(null);
  const [status, setStatus] = useState("");
  const layoutRef = useRef(layout);
  layoutRef.current = layout;

  const syncState = useCallback((st?: {
    layout?: Layout;
    theme?: "system" | "light" | "dark";
  } | null) => {
    if (!st) return;
    if (st.layout) setLayout({ left: [...(st.layout.left ?? [])], right: [...(st.layout.right ?? [])] });
    if (st.theme) setThemePref(st.theme);
  }, []);

  useEffect(() => {
    void api
      .paletteGetState()
      .then((st) => syncState(st as unknown as Parameters<typeof syncState>[0]))
      .catch(() => undefined);
    const off = listen<Parameters<typeof syncState>[0]>(EV_PALETTE_STATE, (e) => syncState(e.payload));
    const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
    const onScheme = () => setSystemDark(Boolean(mq?.matches));
    mq?.addEventListener?.("change", onScheme);
    return () => {
      off?.then?.((fn) => fn());
      mq?.removeEventListener?.("change", onScheme);
    };
  }, [syncState]);

  const effectiveTheme: "dark" | "light" = themePref === "system" ? (systemDark ? "dark" : "light") : themePref;

  useEffect(() => {
    const vars = { ...PALETTE_THEME_VARS[effectiveTheme], ...paletteSurfaceVars(effectiveTheme, "solid"), colorScheme: effectiveTheme };
    for (const [k, v] of Object.entries(vars)) document.documentElement.style.setProperty(k, v);
    document.documentElement.style.background = "transparent";
    document.body.style.background = "transparent";
    applyTheme(effectiveTheme);
  }, [effectiveTheme]);

  const dragStateRef = useRef<{
    id: ModuleId;
    pointerId: number;
    startX: number;
    startY: number;
    dragging: boolean;
  } | null>(null);

  const emitDrag = (phase: "start" | "move" | "drop" | "cancel", id: ModuleId, screenX: number, screenY: number) => {
    void emit(EV_PALETTE_LIBRARY_DRAG, { phase, id, screenX, screenY }).catch(() => undefined);
  };

  const addToLeft = async (id: ModuleId) => {
    const cur = layoutRef.current;
    if (cur.left.includes(id) || cur.right.includes(id)) return;
    const next = { left: [...cur.left, id], right: [...cur.right] };
    setLayout(next);
    try {
      await api.paletteSetLayout(next.left, next.right);
      setStatus("已添加到左栏");
      window.setTimeout(() => setStatus(""), 1400);
    } catch (e) {
      setLayout(cur);
      setStatus("添加失败");
    }
  };

  const onItemPointerDown = (e: ReactPointerEvent<HTMLDivElement>, id: ModuleId, isAdded: boolean) => {
    if (e.button !== 0 || isAdded) return;
    e.preventDefault();
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    dragStateRef.current = { id, pointerId: e.pointerId, startX: e.clientX, startY: e.clientY, dragging: false };
  };

  const onItemPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const st = dragStateRef.current;
    if (!st || st.pointerId !== e.pointerId) return;
    if (!st.dragging) {
      if (Math.hypot(e.clientX - st.startX, e.clientY - st.startY) < 6) return;
      st.dragging = true;
      setDragging(st.id);
      setStatus("拖到调色面板后松开");
      emitDrag("start", st.id, e.screenX, e.screenY);
    }
    emitDrag("move", st.id, e.screenX, e.screenY);
  };

  const finishItemPointer = (e: ReactPointerEvent<HTMLDivElement>, cancelled: boolean) => {
    const st = dragStateRef.current;
    if (!st || st.pointerId !== e.pointerId) return;
    dragStateRef.current = null;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    if (st.dragging) {
      emitDrag(cancelled ? "cancel" : "drop", st.id, e.screenX, e.screenY);
      setDragging(null);
      window.setTimeout(() => setStatus((s) => (s === "拖到调色面板后松开" ? "" : s)), 800);
      return;
    }
    if (!cancelled) void addToLeft(st.id);
  };

  const startDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement | null)?.closest("button, input, [data-no-drag]")) return;
    try {
      void getCurrentWindow().startDragging();
    } catch {
      /* ignore */
    }
  };

  const closeWindow = useCallback(async () => {
    const win = getCurrentWindow();
    try {
      await api.pluginWindowCmd(win.label, "close");
    } catch {
      try {
        await win.close();
      } catch {
        /* ignore */
      }
    }
  }, []);

  // 退出编辑模式时由调色面板发事件关闭本窗口；同时支持 Esc 关闭，与调色模块弹窗保持一致。
  useEffect(() => {
    const off = listen(EV_PALETTE_LIBRARY_CLOSE, () => {
      void closeWindow();
    });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void closeWindow();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      void off.then((f) => f());
    };
  }, [closeWindow]);

  return (
    <div
      data-theme={effectiveTheme}
      className="flex h-screen w-screen flex-col overflow-hidden rounded-[14px] border text-foreground shadow-2xl"
      style={{ background: "var(--pal-panel-bg)", borderColor: "var(--pal-panel-border)" }}
    >
      <div
        className="flex h-[38px] shrink-0 cursor-grab select-none items-center gap-2 px-2.5 active:cursor-grabbing"
        onPointerDown={startDrag}
      >
        <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-accent-soft text-accent">
          <Plus className="h-3.5 w-3.5" />
        </span>
        <span className="truncate text-[12.5px] font-semibold">添加模块</span>
        <span className="flex-1" />
        <button
          type="button"
          aria-label="关闭添加模块窗口"
          title="关闭"
          onPointerDown={(e) => e.stopPropagation()}
          onClick={() => void closeWindow()}
          className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-muted transition-colors hover:bg-danger-soft hover:text-danger"
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>

      <div className="px-2.5 pb-1.5 text-[10.5px] leading-4 text-muted">拖到调色面板，或点击添加到左栏</div>

      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-2">
        <div className="space-y-0.5">
          {MODULE_DEFS.map((d) => {
            const isAdded = layout.left.includes(d.id) || layout.right.includes(d.id);
            const isDragging = dragging === d.id;
            return (
              <div
                key={d.id}
                data-library-item={d.id}
                data-added={isAdded ? "1" : "0"}
                onPointerDown={(e) => onItemPointerDown(e, d.id, isAdded)}
                onPointerMove={onItemPointerMove}
                onPointerUp={(e) => finishItemPointer(e, false)}
                onPointerCancel={(e) => finishItemPointer(e, true)}
                title={isAdded ? "已在面板中" : "拖到调色面板，或点击添加到左栏"}
                className={
                  "flex items-center gap-2 rounded-lg px-2 py-1.5 text-[12px] transition-colors " +
                  (isAdded
                    ? "cursor-default text-muted/55"
                    : "cursor-grab select-none text-foreground hover:bg-surface-secondary active:cursor-grabbing") +
                  (isDragging ? " bg-accent-soft/40 text-accent" : "")
                }
              >
                {isAdded ? (
                  <Check className="h-3.5 w-3.5 shrink-0 text-accent/70" />
                ) : (
                  <GripVertical className="h-3.5 w-3.5 shrink-0 text-muted" />
                )}
                <span className="min-w-0 flex-1 truncate">
                  {d.kind === "wheel" ? `${d.title} 色轮` : d.kind === "sliders" ? `${d.title} 滑块` : d.title}
                </span>
                {isAdded && <span className="shrink-0 text-[10px] text-muted/60">已添加</span>}
              </div>
            );
          })}
        </div>
      </div>

      {status && (
        <div className="shrink-0 border-t border-border px-3 py-1.5 text-[10.5px] text-accent" data-library-status>
          {status}
        </div>
      )}
    </div>
  );
}