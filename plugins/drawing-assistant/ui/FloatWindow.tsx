import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  FlipHorizontal2,
  FlipVertical2,
  Lock,
  LockOpen,
  MousePointerClick,
  Pin,
  PinOff,
  RotateCcw,
  RotateCw,
  RotateCcw as ResetIcon,
  Scaling,
  Trash2,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { api, errText } from "@/plugin-sdk";
import { Spinner, cx } from "@/plugin-sdk";
import { DA_PLUGIN_ID, da, type FloatItem, type FloatPatch } from "./da";

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
  physicalX: number;
  physicalY: number;
  physicalWidth: number;
  physicalHeight: number;
  scaleFactor: number;
}

/**
 * 单图悬浮参考窗口（`float` 视图，由宿主 plugin_window_open 创建，每个 id 一个独立窗口）。
 * 图片可拖动窗口、缩放、旋转、翻转、透明度、锁定、置顶、鼠标穿透；布局与参数保存在功能自己的数据库。
 */
export function FloatWindow() {
  const label = getCurrentWindow().label;
  const injected = (
    window as unknown as { __ARTKIT_PLUGIN_WINDOW__?: { key?: string | null } }
  ).__ARTKIT_PLUGIN_WINDOW__;
  const queryId = useMemo(
    () => injected?.key ?? new URLSearchParams(window.location.search).get("key"),
    [injected],
  );
  const [id, setId] = useState<string | null>(queryId);
  const [item, setItem] = useState<FloatItem | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [flash, setFlash] = useState<string | null>(null);
  const [opacity, setOpacity] = useState(1);
  const [scale, setScale] = useState(1);
  const [rotation, setRotation] = useState(0);
  const [flipH, setFlipH] = useState(false);
  const [flipV, setFlipV] = useState(false);
  const [locked, setLocked] = useState(false);
  const [alwaysOnTop, setAlwaysOnTop] = useState(true);
  const [toolbarPinned, setToolbarPinned] = useState(false);
  const [hovering, setHovering] = useState(false);
  const [busy, setBusy] = useState(false);
  const stageRef = useRef<HTMLDivElement>(null);
  const itemRef = useRef<FloatItem | null>(null);
  const saveTimer = useRef<number | null>(null);
  const boundsRef = useRef<Bounds | null>(null);
  const flashTimer = useRef<number | null>(null);

  const showFlash = useCallback((text: string) => {
    setFlash(text);
    if (flashTimer.current) window.clearTimeout(flashTimer.current);
    flashTimer.current = window.setTimeout(() => setFlash((cur) => (cur === text ? null : cur)), 2200);
  }, []);

  useEffect(() => {
    const htmlBg = document.documentElement.style.background;
    const bodyBg = document.body.style.background;
    document.documentElement.style.background = "transparent";
    document.body.style.background = "transparent";
    return () => {
      document.documentElement.style.background = htmlBg;
      document.body.style.background = bodyBg;
    };
  }, []);

  // Backend may also deliver the id through the window-params event.
  useEffect(() => {
    let off: (() => void) | undefined;
    void listen<{ id?: string }>("artkit://plugin-window-params", (e) => {
      if (e.payload?.id) setId(e.payload.id);
    }).then((fn) => (off = fn));
    return () => off?.();
  }, []);

  const applyItem = useCallback((f: FloatItem) => {
    setItem(f);
    itemRef.current = f;
    setOpacity(f.opacity);
    setScale(f.scale);
    setRotation(f.rotation);
    setFlipH(f.flipH);
    setFlipV(f.flipV);
    setLocked(f.locked);
    setAlwaysOnTop(f.alwaysOnTop);
  }, []);

  useEffect(() => {
    if (!id) {
      setError("缺少悬浮参考图标识");
      setLoading(false);
      return;
    }
    let alive = true;
    void da
      .floatGet(id)
      .then(({ float }) => {
        if (!alive) return;
        applyItem(float);
        setError(null);
      })
      .catch((e) => alive && setError(errText(e)))
      .finally(() => alive && setLoading(false));
    return () => {
      alive = false;
    };
  }, [id, applyItem]);

  /** Saves a patch immediately (layout/persisted flags). */
  const savePatch = useCallback(
    async (patch: FloatPatch) => {
      if (!id) return;
      try {
        const next = await da.floatUpdate(id, patch);
        itemRef.current = next;
        setItem(next);
      } catch (e) {
        showFlash(`保存失败：${errText(e)}`);
      }
    },
    [id, showFlash],
  );

  /** Debounced save for continuous adjustments (opacity slider, wheel zoom…). */
  const saveLater = useCallback(
    (patch: FloatPatch) => {
      if (!id) return;
      if (saveTimer.current) window.clearTimeout(saveTimer.current);
      const merged = { ...(pendingRef.current ?? {}), ...patch };
      pendingRef.current = merged;
      saveTimer.current = window.setTimeout(() => {
        pendingRef.current = null;
        void savePatch(merged);
      }, 350);
    },
    [id, savePatch],
  );
  const pendingRef = useRef<FloatPatch | null>(null);

  // —— 窗口位置 / 尺寸持久化（轮询 getBounds，避免依赖额外窗口权限）——
  useEffect(() => {
    if (!id) return;
    let stopped = false;
    const tick = async () => {
      if (stopped) return;
      try {
        const b = (await api.pluginWindowCmd(label, "getBounds", {})) as Bounds;
        const prev = boundsRef.current;
        boundsRef.current = b;
        if (
          prev &&
          (Math.abs(prev.physicalX - b.physicalX) > 1 ||
            Math.abs(prev.physicalY - b.physicalY) > 1 ||
            Math.abs(prev.physicalWidth - b.physicalWidth) > 1 ||
            Math.abs(prev.physicalHeight - b.physicalHeight) > 1)
        ) {
          void da
            .floatUpdate(id, { winX: b.x, winY: b.y, winW: b.width, winH: b.height })
            .then((next) => {
              if (!stopped) setItem(next);
            })
            .catch(() => undefined);
        }
      } catch {
        /* window may be closing */
      }
    };
    const h = window.setInterval(tick, 450);
    return () => {
      stopped = true;
      window.clearInterval(h);
    };
  }, [id, label]);

  // —— 鼠标滚轮缩放 / Shift+滚轮旋转 ——
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (locked) return;
      e.preventDefault();
      if (e.shiftKey) {
        setRotation((r) => {
          const next = Math.round((r + (e.deltaY > 0 ? 5 : -5)) * 10) / 10;
          saveLater({ rotation: next });
          return next;
        });
      } else {
        setScale((s) => {
          const next = clamp(Math.round(s * (e.deltaY > 0 ? 0.9 : 1.1) * 100) / 100, 0.1, 8);
          saveLater({ scale: next });
          return next;
        });
      }
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [locked, saveLater]);

  // —— 键盘：Tab 固定/隐藏工具栏 ——
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Tab") {
        e.preventDefault();
        setToolbarPinned((v) => !v);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  /** Starts native window dragging; falls back to manual move through generic window bounds commands. */
  const startDrag = async (e: React.PointerEvent) => {
    if (locked) return;
    if (e.button !== 0) return;
    try {
      await getCurrentWindow().startDragging();
    } catch {
      // Fallback: manual drag by moving the window with setBounds.
      const startX = e.screenX;
      const startY = e.screenY;
      let base: Bounds | null = null;
      try {
        base = (await api.pluginWindowCmd(label, "getBounds", {})) as Bounds;
      } catch {
        return;
      }
      const onMove = (ev: PointerEvent) => {
        if (!base) return;
        const dx = (ev.screenX - startX) / base.scaleFactor;
        const dy = (ev.screenY - startY) / base.scaleFactor;
        void api.pluginWindowCmd(label, "setBounds", { x: base.x + dx, y: base.y + dy }).catch(() => undefined);
      };
      const endDrag = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", endDrag);
        window.removeEventListener("pointercancel", endDrag);
        window.removeEventListener("blur", endDrag);
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", endDrag);
      window.addEventListener("pointercancel", endDrag);
      window.addEventListener("blur", endDrag);
    }
  };

  const changeOpacity = (v: number) => {
    setOpacity(v);
    saveLater({ opacity: v });
  };
  const changeScale = (delta: number) => {
    const next = clamp(Math.round((scale + delta) * 100) / 100, 0.1, 8);
    setScale(next);
    void savePatch({ scale: next });
  };
  const changeRotation = (delta: number) => {
    const next = Math.round((rotation + delta) * 10) / 10;
    setRotation(next);
    void savePatch({ rotation: next });
  };
  const toggleFlipH = () => {
    const next = !flipH;
    setFlipH(next);
    void savePatch({ flipH: next });
  };
  const toggleFlipV = () => {
    const next = !flipV;
    setFlipV(next);
    void savePatch({ flipV: next });
  };
  const resetTransform = () => {
    setScale(1);
    setRotation(0);
    setFlipH(false);
    setFlipV(false);
    void savePatch({ scale: 1, rotation: 0, flipH: false, flipV: false });
  };
  const toggleLock = () => {
    const next = !locked;
    setLocked(next);
    void savePatch({ locked: next });
    showFlash(next ? "已锁定窗口位置（仍可通过工具栏操作）" : "已解锁，可拖动窗口");
  };
  const toggleAlwaysOnTop = async () => {
    const next = !alwaysOnTop;
    try {
      await api.pluginWindowCmd(label, "setAlwaysOnTop", { enabled: next });
      setAlwaysOnTop(next);
      void savePatch({ alwaysOnTop: next });
    } catch (e) {
      showFlash(errText(e));
    }
  };
  const enableClickThrough = async () => {
    try {
      await api.pluginWindowCmd(label, "setClickThrough", { enabled: true });
      await savePatch({ clickThrough: true });
      showFlash("鼠标穿透已开启 · 请回到 ArtKit「绘画辅助」关闭");
    } catch (e) {
      showFlash(`无法开启鼠标穿透：${errText(e)}`);
    }
  };
  const closeSelf = async () => {
    if (busy) return;
    setBusy(true);
    try {
      if (id) await da.floatClose(id);
    } catch {
      /* still close the window */
    }
    try {
      await api.pluginWindowCmd(label, "close", {});
    } catch {
      try {
        await getCurrentWindow().close();
      } catch {
        /* ignore */
      }
    }
  };

  const toolbarVisible = toolbarPinned || hovering;
  const title = item?.title || "参考图";
  const ratio = item && item.width > 0 && item.height > 0 ? `${item.width} × ${item.height}` : "";

  return (
    <div
      ref={stageRef}
      className="fixed inset-0 select-none overflow-hidden text-white"
      style={{ background: "transparent", touchAction: "none" }}
      onMouseEnter={() => setHovering(true)}
      onMouseLeave={() => setHovering(false)}
      onPointerDown={(e) => void startDrag(e)}
      onDoubleClick={(e) => e.stopPropagation()}
    >
      {/* 图片区域 */}
      {item?.dataUrl ? (
        <div className="pointer-events-none flex h-full w-full items-center justify-center p-1.5">
          <img
            src={item.dataUrl}
            alt={title}
            draggable={false}
            className={cx("max-h-full max-w-full object-contain", !locked && "cursor-move")}
            style={{
              opacity,
              transform: `scale(${scale}) rotate(${rotation}deg) scaleX(${flipH ? -1 : 1}) scaleY(${flipV ? -1 : 1})`,
              transition: "opacity 80ms linear",
              filter: "drop-shadow(0 8px 22px rgba(0,0,0,0.35))",
            }}
          />
        </div>
      ) : null}

      {/* 悬停/固定的工具栏 */}
      {toolbarVisible && item && (
        <div
          className="absolute inset-x-0 top-0 z-30 flex flex-wrap items-center gap-1 border-b border-white/10 bg-[#0f1120]/88 px-2 py-1.5 text-[11.5px] text-white shadow-lg backdrop-blur"
          onPointerDown={(e) => e.stopPropagation()}
          data-tauri-drag-region
        >
          <div className="flex min-w-0 flex-1 items-center gap-1.5 px-1" data-tauri-drag-region>
            <span className="max-w-[160px] truncate font-semibold" title={title}>
              {title}
            </span>
            {ratio && <span className="hidden shrink-0 text-white/50 sm:inline">{ratio}</span>}
            {locked && (
              <span className="inline-flex shrink-0 items-center gap-0.5 rounded bg-white/12 px-1 text-[10.5px] text-white/85">
                <Lock className="h-3 w-3" /> 已锁定
              </span>
            )}
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-0.5">
            <ToolBtn title={locked ? "解锁窗口位置" : "锁定窗口位置"} active={locked} onClick={toggleLock}>
              {locked ? <Lock className="h-3.5 w-3.5" /> : <LockOpen className="h-3.5 w-3.5" />}
            </ToolBtn>
            <ToolBtn title={alwaysOnTop ? "取消置顶" : "窗口置顶"} active={alwaysOnTop} onClick={() => void toggleAlwaysOnTop()}>
              {alwaysOnTop ? <Pin className="h-3.5 w-3.5" /> : <PinOff className="h-3.5 w-3.5" />}
            </ToolBtn>
            <ToolBtn title="鼠标穿透（开启后请回 ArtKit 关闭）" onClick={() => void enableClickThrough()}>
              <MousePointerClick className="h-3.5 w-3.5" />
            </ToolBtn>
            <Sep />
            <ToolBtn title="缩小 10%" onClick={() => changeScale(-0.1)}>
              <ZoomOut className="h-3.5 w-3.5" />
            </ToolBtn>
            <span className="w-9 text-center font-mono text-[10.5px] text-white/80">{Math.round(scale * 100)}%</span>
            <ToolBtn title="放大 10%" onClick={() => changeScale(0.1)}>
              <ZoomIn className="h-3.5 w-3.5" />
            </ToolBtn>
            <Sep />
            <ToolBtn title="逆时针旋转 15°" onClick={() => changeRotation(-15)}>
              <RotateCcw className="h-3.5 w-3.5" />
            </ToolBtn>
            <span className="w-8 text-center font-mono text-[10.5px] text-white/80">{Math.round(rotation)}°</span>
            <ToolBtn title="顺时针旋转 15°" onClick={() => changeRotation(15)}>
              <RotateCw className="h-3.5 w-3.5" />
            </ToolBtn>
            <Sep />
            <ToolBtn title="水平翻转" active={flipH} onClick={toggleFlipH}>
              <FlipHorizontal2 className="h-3.5 w-3.5" />
            </ToolBtn>
            <ToolBtn title="垂直翻转" active={flipV} onClick={toggleFlipV}>
              <FlipVertical2 className="h-3.5 w-3.5" />
            </ToolBtn>
            <ToolBtn title="重置缩放/旋转/翻转" onClick={resetTransform}>
              <ResetIcon className="h-3.5 w-3.5" />
            </ToolBtn>
            <Sep />
            <label className="flex items-center gap-1 px-1" title="图片透明度">
              <Scaling className="h-3.5 w-3.5 text-white/70" />
              <input
                type="range"
                min={5}
                max={100}
                step={5}
                value={Math.round(opacity * 100)}
                onChange={(e) => changeOpacity(Number(e.target.value) / 100)}
                className="w-16 accent-[#4b6bff]"
              />
              <span className="w-8 text-right font-mono text-[10.5px] text-white/75">{Math.round(opacity * 100)}%</span>
            </label>
            <Sep />
            <ToolBtn title={toolbarPinned ? "取消固定工具栏（Tab）" : "固定工具栏（Tab）"} active={toolbarPinned} onClick={() => setToolbarPinned((v) => !v)}>
              <span className="text-[10.5px]">📌</span>
            </ToolBtn>
            <ToolBtn title="关闭这张悬浮参考图" danger onClick={() => void closeSelf()}>
              <X className="h-3.5 w-3.5" />
            </ToolBtn>
          </div>
        </div>
      )}

      {!toolbarVisible && !loading && !error && item && (
        <div className="pointer-events-none absolute left-1/2 top-1.5 -translate-x-1/2 rounded-full bg-black/45 px-2 py-0.5 text-[10.5px] text-white/70 opacity-0">
          {title}
        </div>
      )}

      {flash && (
        <div className="pointer-events-none absolute bottom-2 left-1/2 z-40 -translate-x-1/2 whitespace-nowrap rounded-lg bg-black/78 px-2.5 py-1 text-[11.5px] text-white">
          {flash}
        </div>
      )}
      {loading && (
        <div className="absolute inset-0 z-20 flex items-center justify-center">
          <Spinner className="h-5 w-5 text-white" />
        </div>
      )}
      {error && !loading && (
        <div className="absolute inset-0 z-20 flex items-center justify-center p-3">
          <div className="flex max-w-[320px] items-center gap-2 rounded-xl border border-danger/40 bg-[#2a1218]/90 px-3 py-2 text-[12px] text-white">
            <span className="min-w-0 flex-1">{error}</span>
            <button
              className="focus-ring flex h-6 w-6 shrink-0 items-center justify-center rounded-lg hover:bg-white/12"
              title="关闭窗口"
              onClick={() => void closeSelf()}
            >
              <Trash2 className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function ToolBtn({
  title,
  onClick,
  children,
  active = false,
  danger = false,
}: {
  title: string;
  onClick: () => void;
  children: React.ReactNode;
  active?: boolean;
  danger?: boolean;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={onClick}
      className={cx(
        "focus-ring flex h-7 min-w-7 items-center justify-center rounded-lg px-1 hover:bg-white/12",
        active ? "bg-[#4b6bff]/70 text-white" : danger ? "text-[#ff9b9b] hover:bg-danger/70 hover:text-white" : "text-white/85",
      )}
    >
      {children}
    </button>
  );
}

function Sep() {
  return <span className="mx-0.5 h-4 w-px bg-white/15" />;
}