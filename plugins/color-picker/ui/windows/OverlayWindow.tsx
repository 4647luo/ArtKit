import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, perfNowMs } from "@/plugin-sdk";
import type { MonitorInfo, ProbeResult, SessionPayload } from "@/plugin-sdk";

const EV_PICKER_SESSION = "artkit://picker-session";
/** 取色器功能写入的界面偏好（与工作台共享同一 WebView 源的 localStorage）。 */
export const PICKER_PREFS_KEY = "ak.colors.pickerPrefs";

interface PickerPrefs {
  grid?: boolean;
  zoom?: number;
}

function readPrefs(): PickerPrefs {
  try {
    const raw = window.localStorage.getItem(PICKER_PREFS_KEY);
    return raw ? (JSON.parse(raw) as PickerPrefs) : {};
  } catch {
    return {};
  }
}

function writePrefs(patch: PickerPrefs) {
  try {
    window.localStorage.setItem(PICKER_PREFS_KEY, JSON.stringify({ ...readPrefs(), ...patch }));
  } catch {
    /* ignore */
  }
}

/** 放大倍率：2× – 20× 滚轮档位 */
export const OVERLAY_ZOOMS = [2, 4, 6, 8, 10, 12, 16, 20];

interface Options {
  zoom: number;
  sizeScale: number;
  patchRadius: number;
  /** 显示像素网格（取色时按 G 可临时切换，按住 Shift 临时隐藏） */
  grid: boolean;
}

function cellSizeCss(zoom: number, sizeScale: number, side: number): number {
  const raw = 1.9 * zoom * sizeScale;
  const max = 360 / side;
  return Math.max(3, Math.min(raw, max));
}

export function OverlayWindow() {
  const [active, setActive] = useState(false);
  const [options, setOptions] = useState<Options>({ zoom: 8, sizeScale: 1, patchRadius: 7, grid: true });
  const [shiftHeld, setShiftHeld] = useState(false);
  const [frozen, setFrozen] = useState(false);

  const optionsRef = useRef(options);
  const monitorRef = useRef<MonitorInfo | null>(null);
  const activeRef = useRef(false);
  const confirmingRef = useRef(false);
  const probeSeq = useRef(0);
  /** 会话代次：每次会话重置递增；旧会话的在途 RPC 不得修改新会话的并发计数或触发 flush。 */
  const sessionGenRef = useRef(0);
  /** 最多 2 个采样 RPC 在途：上一帧未返回时仍发送本帧最新坐标，旧结果按序号丢弃。 */
  const inFlightRef = useRef(0);
  const pendingRef = useRef<{ x: number; y: number; eventMs: number } | null>(null);
  const rafRef = useRef<number>(0);
  const drawRafRef = useRef<number>(0);
  const pendingDrawRef = useRef<ProbeResult | null>(null);
  const flushRef = useRef<() => void>(() => {});
  const lastSentPixelRef = useRef<{ x: number; y: number } | null>(null);
  const lastLabelsRef = useRef<{ hex: string; rgbText: string; zoomText: string }>({ hex: "", rgbText: "", zoomText: "" });
  const offscreenRef = useRef<HTMLCanvasElement | null>(null);
  const cursorCssRef = useRef<{ x: number; y: number } | null>(null);
  const lastPhysRef = useRef<{ x: number; y: number } | null>(null);
  const lastProbeRef = useRef<ProbeResult | null>(null);
  const shiftRef = useRef(false);
  const lensSizeRef = useRef<{ w: number; h: number }>({ w: 200, h: 240 });
  /** Alt 冻结：锁定当前像素（物理坐标）供细看，松开 Alt 恢复跟随。 */
  const frozenRef = useRef<{ x: number; y: number } | null>(null);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const overlayCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const lensRef = useRef<HTMLDivElement | null>(null);
  const crossHRef = useRef<HTMLDivElement | null>(null);
  const crossVRef = useRef<HTMLDivElement | null>(null);
  const hexRef = useRef<HTMLDivElement | null>(null);
  const rgbRef = useRef<HTMLDivElement | null>(null);
  const swatchRef = useRef<HTMLSpanElement | null>(null);
  const hudHexRef = useRef<HTMLDivElement | null>(null);
  const hudRgbRef = useRef<HTMLDivElement | null>(null);
  const hudSwatchRef = useRef<HTMLSpanElement | null>(null);
  const zoomTagRef = useRef<HTMLSpanElement | null>(null);

  /* ----------------------------- lens placement ---------------------------- */

  const positionLens = useCallback((cx: number, cy: number) => {
    const lens = lensRef.current;
    if (!lens) return;
    const { w, h } = lensSizeRef.current;
    const offset = 26;
    const margin = 10;
    let left = cx + offset;
    let top = cy + offset;
    if (left + w > window.innerWidth - margin) left = cx - offset - w;
    if (top + h > window.innerHeight - margin) top = cy - offset - h;
    left = Math.max(margin, Math.min(left, window.innerWidth - w - margin));
    top = Math.max(margin, Math.min(top, window.innerHeight - h - margin));
    lens.style.transform = `translate3d(${Math.round(left)}px, ${Math.round(top)}px, 0)`;

    if (crossHRef.current) crossHRef.current.style.transform = `translate3d(0, ${Math.round(cy)}px, 0)`;
    if (crossVRef.current) crossVRef.current.style.transform = `translate3d(${Math.round(cx)}px, 0, 0)`;
  }, []);

  /* -------------------------------- drawing -------------------------------- */

  const updateLabels = useCallback((res: ProbeResult) => {
    const hex = res.hex;
    const rgbText = `RGB ${res.rgba[0]}, ${res.rgba[1]}, ${res.rgba[2]}`;
    const zoomText = `${optionsRef.current.zoom}×` + (frozenRef.current ? " · 已冻结" : "");
    const prev = lastLabelsRef.current;
    if (prev.hex !== hex) {
      if (hexRef.current) hexRef.current.textContent = hex;
      if (hudHexRef.current) hudHexRef.current.textContent = hex;
      if (swatchRef.current) swatchRef.current.style.background = hex;
      if (hudSwatchRef.current) hudSwatchRef.current.style.background = hex;
    }
    if (prev.rgbText !== rgbText) {
      if (rgbRef.current) rgbRef.current.textContent = rgbText;
      if (hudRgbRef.current) hudRgbRef.current.textContent = rgbText;
    }
    if (prev.zoomText !== zoomText && zoomTagRef.current) zoomTagRef.current.textContent = zoomText;
    lastLabelsRef.current = { hex, rgbText, zoomText };
  }, []);

  const drawProbe = useCallback(
    (res: ProbeResult) => {
      const canvas = canvasRef.current;
      const overlay = overlayCanvasRef.current;
      const lens = lensRef.current;
      if (!canvas || !overlay || !lens) return;
      const { width: side, height: rows, pixels } = res.grid;
      lastProbeRef.current = res;
      const dpr = window.devicePixelRatio || 1;
      const cell = cellSizeCss(optionsRef.current.zoom, optionsRef.current.sizeScale, side);
      const showGrid = optionsRef.current.grid && !shiftRef.current && cell >= 7;
      const cssW = Math.round(side * cell);
      const cssH = Math.round(rows * cell);
      const pxW = Math.round(cssW * dpr);
      const pxH = Math.round(cssH * dpr);
      for (const c of [canvas, overlay]) {
        if (c.width !== pxW || c.height !== pxH) {
          c.width = pxW;
          c.height = pxH;
        }
        c.style.width = `${cssW}px`;
        c.style.height = `${cssH}px`;
      }
      const ctx = canvas.getContext("2d");
      const octx = overlay.getContext("2d");
      if (!ctx || !octx) return;
      const kx = pxW / side;
      const ky = pxH / rows;

      // Pixel layer: write the 15×15 patch into ImageData once, then nearest-neighbour upscale
      // with a single drawImage. No per-cell fillStyle/fillRect loop.
      const off = offscreenRef.current ?? (offscreenRef.current = document.createElement("canvas"));
      if (off.width !== side || off.height !== rows) {
        off.width = side;
        off.height = rows;
      }
      const offCtx = off.getContext("2d");
      if (!offCtx) return;
      const image = offCtx.createImageData(side, rows);
      const data = image.data;
      for (let i = 0; i < side * rows; i++) {
        const v = pixels[i] ?? 0;
        const o = i * 4;
        data[o] = (v >> 16) & 255;
        data[o + 1] = (v >> 8) & 255;
        data[o + 2] = v & 255;
        data[o + 3] = 255;
      }
      offCtx.putImageData(image, 0, 0);
      ctx.imageSmoothingEnabled = false;
      ctx.clearRect(0, 0, pxW, pxH);
      ctx.drawImage(off, 0, 0, side, rows, 0, 0, pxW, pxH);

      // Overlay layer: grid, crosshair and centre-pixel highlight, redrawn independently.
      octx.clearRect(0, 0, pxW, pxH);
      octx.imageSmoothingEnabled = false;
      if (showGrid) {
        octx.strokeStyle = "rgba(0,0,0,0.22)";
        octx.lineWidth = Math.max(1, dpr * 0.75);
        octx.beginPath();
        for (let i = 1; i < side; i++) {
          const gx = Math.round(i * kx) + 0.5;
          octx.moveTo(gx, 0);
          octx.lineTo(gx, pxH);
        }
        for (let i = 1; i < rows; i++) {
          const gy = Math.round(i * ky) + 0.5;
          octx.moveTo(0, gy);
          octx.lineTo(pxW, gy);
        }
        octx.stroke();
      }
      const cx = Math.round((side / 2) * kx);
      const cy = Math.round((rows / 2) * ky);
      octx.save();
      octx.strokeStyle = "rgba(255,255,255,0.92)";
      octx.lineWidth = Math.max(1.5, dpr * 1.25);
      octx.shadowColor = "rgba(0,0,0,0.85)";
      octx.shadowBlur = 2 * dpr;
      octx.beginPath();
      octx.moveTo(cx + 0.5, 0);
      octx.lineTo(cx + 0.5, pxH);
      octx.moveTo(0, cy + 0.5);
      octx.lineTo(pxW, cy + 0.5);
      octx.stroke();
      octx.restore();
      const centerI = Math.floor((side - 1) / 2);
      const centerJ = Math.floor((rows - 1) / 2);
      const bx = Math.round(centerI * kx);
      const by = Math.round(centerJ * ky);
      const bw = Math.round(kx);
      const bh = Math.round(ky);
      const b = Math.max(2, dpr * 2);
      octx.save();
      octx.strokeStyle = "#0b0d12";
      octx.lineWidth = b + 2 * dpr;
      octx.strokeRect(bx, by, bw, bh);
      octx.strokeStyle = "#ffffff";
      octx.lineWidth = b;
      octx.strokeRect(bx, by, bw, bh);
      octx.restore();

      // Labels are updated immediately on probe arrival; this keeps zoom/frozen text in sync
      // when the grid is redrawn from local state without a new sample.
      updateLabels(res);

      const rect = lens.getBoundingClientRect();
      lensSizeRef.current = { w: rect.width || cssW + 20, h: rect.height || cssH + 64 };
      if (cursorCssRef.current) positionLens(cursorCssRef.current.x, cursorCssRef.current.y);
    },
    [positionLens, updateLabels],
  );

  const scheduleDraw = useCallback(
    (res: ProbeResult) => {
      pendingDrawRef.current = res;
      if (drawRafRef.current !== 0) return;
      drawRafRef.current = requestAnimationFrame(() => {
        drawRafRef.current = 0;
        const next = pendingDrawRef.current;
        pendingDrawRef.current = null;
        if (next && activeRef.current) drawProbe(next);
      });
    },
    [drawProbe],
  );

  /* ------------------------------- probing --------------------------------- */

  const MAX_IN_FLIGHT = 2;

  const flushProbe = useCallback(() => {
      if (!activeRef.current || inFlightRef.current >= MAX_IN_FLIGHT) return;
      const p = pendingRef.current;
      if (!p) return;
      pendingRef.current = null;
      // Same physical pixel as last successful/sent probe: no RPC, no redundant HEX redraw.
      const lastSent = lastSentPixelRef.current;
      if (lastSent && lastSent.x === p.x && lastSent.y === p.y && lastProbeRef.current) return;
      lastSentPixelRef.current = { x: p.x, y: p.y };
      inFlightRef.current += 1;
      const seq = ++probeSeq.current;
      const gen = sessionGenRef.current;
      // One sampling RPC returns both the magnifier patch and enqueues the newest colour.
      // It is pipelined (not serialized behind the previous frame's RPC): stale results are
      // discarded by sequence number, so a slow round-trip can never delay or overwrite the
      // newest cursor position.
      void api
        .pickerProbe(p.x, p.y, p.eventMs)
        .then((res) => {
          if (gen !== sessionGenRef.current || seq !== probeSeq.current || !activeRef.current) return;
          lastProbeRef.current = res;
          // Center colour / labels update synchronously; canvas grid redraw is coalesced to rAF.
          updateLabels(res);
          scheduleDraw(res);
        })
        .catch(() => {
          if (gen === sessionGenRef.current && seq === probeSeq.current) lastSentPixelRef.current = null;
        })
        .finally(() => {
          // A response from a previous session must not decrement the new session's counter
          // (which was reset to 0) nor schedule a flush on its behalf.
          if (gen !== sessionGenRef.current) return;
          inFlightRef.current = Math.max(0, inFlightRef.current - 1);
          if (activeRef.current && pendingRef.current && rafRef.current === 0) {
            rafRef.current = requestAnimationFrame(() => {
              rafRef.current = 0;
              flushRef.current();
            });
          }
        });
    }, [scheduleDraw, updateLabels]);
    flushRef.current = flushProbe;

    const requestProbe = useCallback(
      (x: number, y: number, eventMs: number = perfNowMs()) => {
        // Move the cursor/lens is done synchronously by the caller; only the sampling RPC is
        // coalesced to the next animation frame (latest position wins).
        pendingRef.current = { x, y, eventMs };
        lastPhysRef.current = { x, y };
        if (rafRef.current !== 0) return;
        rafRef.current = requestAnimationFrame(() => {
          rafRef.current = 0;
          flushRef.current();
        });
      },
      [],
    );

    useEffect(() => {
      return () => {
        if (rafRef.current !== 0) cancelAnimationFrame(rafRef.current);
        rafRef.current = 0;
        if (drawRafRef.current !== 0) cancelAnimationFrame(drawRafRef.current);
        drawRafRef.current = 0;
      };
    }, []);

  const confirmAt = useCallback(async (x: number, y: number) => {
    if (!activeRef.current || confirmingRef.current) return;
    const eventMs = perfNowMs();
    confirmingRef.current = true;
    activeRef.current = false;
    probeSeq.current += 1;
    pendingRef.current = null;
    if (rafRef.current !== 0) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = 0;
    }
    if (drawRafRef.current !== 0) {
      cancelAnimationFrame(drawRafRef.current);
      drawRafRef.current = 0;
    }
    pendingDrawRef.current = null;
    setActive(false);
    try {
      await api.pickerConfirm(x, y, eventMs);
    } catch (e) {
      console.error("picker_confirm failed", e);
    } finally {
      confirmingRef.current = false;
    }
  }, []);

  const cancelNow = useCallback(async () => {
    if (!activeRef.current) return;
    activeRef.current = false;
    probeSeq.current += 1;
    pendingRef.current = null;
    if (rafRef.current !== 0) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = 0;
    }
    if (drawRafRef.current !== 0) {
      cancelAnimationFrame(drawRafRef.current);
      drawRafRef.current = 0;
    }
    pendingDrawRef.current = null;
    setActive(false);
    try {
      await api.pickerCancel();
    } catch (e) {
      console.error("picker_cancel failed", e);
    }
  }, []);

  // Redraw the magnifier immediately when the grid preference or Shift state changes
  useEffect(() => {
    if (active && lastProbeRef.current) drawProbe(lastProbeRef.current);
  }, [active, options.grid, options.zoom, options.sizeScale, shiftHeld, drawProbe]);

  /* ----------------------------- session sync ------------------------------ */

  const applySession = useCallback(
    (s: SessionPayload) => {
      if (s.options) {
        const prefs = readPrefs();
        const prefZoom = typeof prefs.zoom === "number" && OVERLAY_ZOOMS.includes(prefs.zoom) ? prefs.zoom : null;
        optionsRef.current = {
          zoom: prefZoom ?? s.options.zoom,
          sizeScale: s.options.sizeScale,
          patchRadius: s.options.patchRadius,
          grid: prefs.grid ?? optionsRef.current.grid,
        };
        setOptions(optionsRef.current);
      }
      if (s.monitor) monitorRef.current = s.monitor;
      if (s.active) {
        if (activeRef.current) return;
        sessionGenRef.current += 1;
        activeRef.current = true;
        confirmingRef.current = false;
        pendingRef.current = null;
        inFlightRef.current = 0;
        probeSeq.current += 1;
        pendingDrawRef.current = null;
        lastSentPixelRef.current = null;
        lastProbeRef.current = null;
        lastLabelsRef.current = { hex: "", rgbText: "", zoomText: "" };
        cursorCssRef.current = null;
        frozenRef.current = null;
        setFrozen(false);
        lastPhysRef.current = null;
        if (rafRef.current !== 0) {
          cancelAnimationFrame(rafRef.current);
          rafRef.current = 0;
        }
        if (drawRafRef.current !== 0) {
          cancelAnimationFrame(drawRafRef.current);
          drawRafRef.current = 0;
        }
        setActive(true);
        // Probe immediately at the physical cursor position reported by the host.
        const dpr = window.devicePixelRatio || 1;
        const m = monitorRef.current;
        const cur = s.cursor;
        if (cur && m) {
          const cx = (cur[0] - m.x) / dpr;
          const cy = (cur[1] - m.y) / dpr;
          if (cx >= 0 && cy >= 0 && cx <= window.innerWidth && cy <= window.innerHeight) {
            cursorCssRef.current = { x: cx, y: cy };
            positionLens(cx, cy);
            // 等 React 提交遮罩 DOM 后再发第一次采样：否则 RPC 可能先于 canvas 挂载返回，
            // 放大镜画布会停在空白/默认尺寸，预览看起来“没有效果”。
            const gen = sessionGenRef.current;
            requestAnimationFrame(() => {
              if (!activeRef.current || sessionGenRef.current !== gen) return;
              requestProbe(cur[0], cur[1], perfNowMs());
            });
          }
        }
      } else {
        sessionGenRef.current += 1;
        activeRef.current = false;
        probeSeq.current += 1;
        inFlightRef.current = 0;
        pendingRef.current = null;
        pendingDrawRef.current = null;
        lastSentPixelRef.current = null;
        if (rafRef.current !== 0) {
          cancelAnimationFrame(rafRef.current);
          rafRef.current = 0;
        }
        if (drawRafRef.current !== 0) {
          cancelAnimationFrame(drawRafRef.current);
          drawRafRef.current = 0;
        }
        setActive(false);
      }
    },
    [positionLens, requestProbe],
  );

  useEffect(() => {
    document.body.classList.add("ak-transparent");
    const off = listen<SessionPayload>(EV_PICKER_SESSION, (e) => applySession(e.payload));
    void api
      .pickerSessionInfo()
      .then((info) => applySession(info))
      .catch(() => undefined);
    return () => {
      void off.then((f) => f());
    };
  }, [applySession]);

  /* --------------------------- input while active -------------------------- */

  useEffect(() => {
    // Keep the input listeners attached even while idle: the overlay window is reused across
    // sessions, and attaching them only after `active` renders would drop a click that lands
    // right after the session becomes active (before React commits the active effect).
    document.body.style.cursor = active ? "crosshair" : "";
    const phys = (clientX: number, clientY: number) => {
      const dpr = window.devicePixelRatio || 1;
      const m = monitorRef.current;
      const ox = m?.x ?? 0;
      const oy = m?.y ?? 0;
      return { x: ox + Math.round(clientX * dpr), y: oy + Math.round(clientY * dpr) };
    };

    const onMove = (e: MouseEvent) => {
      if (!activeRef.current || frozenRef.current) return;
      cursorCssRef.current = { x: e.clientX, y: e.clientY };
      positionLens(e.clientX, e.clientY);
      const p = phys(e.clientX, e.clientY);
      // Use the browser's high-resolution event timestamp (DOMHighResTimeStamp), converted
      // to epoch ms compatible with Rust SystemTime; never Date.now() integer rounding.
      const ts = typeof e.timeStamp === "number" && e.timeStamp > 0 ? performance.timeOrigin + e.timeStamp : perfNowMs();
      requestProbe(p.x, p.y, ts);
    };
    const onDown = (e: MouseEvent) => {
      if (!activeRef.current) return;
      e.preventDefault();
      e.stopPropagation();
      const p = frozenRef.current ?? phys(e.clientX, e.clientY);
      if (e.button === 0) void confirmAt(p.x, p.y);
      else if (e.button === 2) void cancelNow();
    };
    const onContext = (e: MouseEvent) => e.preventDefault();
    const onKey = (e: KeyboardEvent) => {
      if (!activeRef.current) return;
      if (e.key === "Escape") {
        e.preventDefault();
        void cancelNow();
        return;
      }
      if (e.key === "Shift" && !shiftRef.current) {
        shiftRef.current = true;
        setShiftHeld(true);
        return;
      }
      if (e.key === "Alt") {
        e.preventDefault();
        if (!frozenRef.current && lastPhysRef.current && cursorCssRef.current) {
          frozenRef.current = { ...lastPhysRef.current };
          setFrozen(true);
          if (lastProbeRef.current) drawProbe(lastProbeRef.current);
        }
        return;
      }
      if (e.key === "1" || e.key === "2" || e.key === "3") {
        // 采样粒度提示：当前版本按像素精确取色（1×1）；2/3 待宿主支持后启用。
        return;
      }
      if (e.key === "Enter") {
        e.preventDefault();
        const p = frozenRef.current ?? lastPhysRef.current ?? (cursorCssRef.current ? phys(cursorCssRef.current.x, cursorCssRef.current.y) : null);
        if (p) void confirmAt(p.x, p.y);
        return;
      }
      if ((e.key === "g" || e.key === "G") && !e.ctrlKey && !e.altKey && !e.metaKey) {
        e.preventDefault();
        const next = !optionsRef.current.grid;
        optionsRef.current = { ...optionsRef.current, grid: next };
        writePrefs({ grid: next });
        setOptions(optionsRef.current);
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (!activeRef.current) return;
      if (e.key === "Shift" && shiftRef.current) {
        shiftRef.current = false;
        setShiftHeld(false);
      }
      if (e.key === "Alt" && frozenRef.current) {
        frozenRef.current = null;
        setFrozen(false);
        if (lastProbeRef.current) drawProbe(lastProbeRef.current);
      }
    };

    // 鼠标滚轮调整放大倍率（5× / 8× / 12× / 16×），并记住偏好
    const onWheel = (e: WheelEvent) => {
      if (!activeRef.current) return;
      e.preventDefault();
      e.stopPropagation();
      if (e.deltaY === 0) return;
      const cur = OVERLAY_ZOOMS.indexOf(optionsRef.current.zoom);
      const idx = cur < 0 ? Math.floor(OVERLAY_ZOOMS.length / 2) : cur;
      const nextIdx = Math.max(0, Math.min(OVERLAY_ZOOMS.length - 1, idx + (e.deltaY < 0 ? 1 : -1)));
      const next = OVERLAY_ZOOMS[nextIdx];
      if (next === optionsRef.current.zoom) return;
      optionsRef.current = { ...optionsRef.current, zoom: next };
      writePrefs({ zoom: next });
      setOptions(optionsRef.current);
      if (lastProbeRef.current) drawProbe(lastProbeRef.current);
    };
    window.addEventListener("mousemove", onMove, true);
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("contextmenu", onContext, true);
    window.addEventListener("wheel", onWheel, { capture: true, passive: false });
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("keyup", onKeyUp, true);
    return () => {
      document.body.style.cursor = "";
      window.removeEventListener("mousemove", onMove, true);
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("contextmenu", onContext, true);
      window.removeEventListener("wheel", onWheel, true);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("keyup", onKeyUp, true);
    };
  }, [active, confirmAt, cancelNow, positionLens, requestProbe, drawProbe]);

  if (!active) return null;

  const lineH = "linear-gradient(90deg, rgba(125,140,255,0) 0%, rgba(125,140,255,0.9) 10%, rgba(125,140,255,0.9) 90%, rgba(125,140,255,0) 100%)";
  const lineV = "linear-gradient(180deg, rgba(125,140,255,0) 0%, rgba(125,140,255,0.9) 10%, rgba(125,140,255,0.9) 90%, rgba(125,140,255,0) 100%)";
  // 与 drawProbe 使用同一套尺寸计算；此前 JSX 写死 180×180 会在每次 React 重渲染时
  // 覆盖滚轮缩放后的画布尺寸，导致放大镜预览/缩放看起来没有变化。
  const previewCss = Math.round(15 * cellSizeCss(options.zoom, options.sizeScale, 15));

  return (
    <div className="fixed inset-0 select-none overflow-hidden" style={{ background: "transparent" }}>
      {/* Screen-wide crosshair */}
      <div ref={crossHRef} className="pointer-events-none absolute left-0 top-0 h-px w-full will-change-transform" style={{ background: lineH }} />
      <div ref={crossVRef} className="pointer-events-none absolute left-0 top-0 h-full w-px will-change-transform" style={{ background: lineV }} />

      {/* Top-left HUD */}
      <div className="pointer-events-none absolute left-4 top-4 flex items-center gap-3 rounded-2xl border border-white/12 bg-[#0c0e14]/92 px-3.5 py-2.5 text-white shadow-[0_16px_40px_rgba(0,0,0,0.5)] ring-1 ring-black/40 backdrop-blur-md">
        <span ref={hudSwatchRef} className="h-10 w-10 rounded-xl ring-1 ring-white/25" style={{ background: "#000" }} />
        <div className="min-w-0">
          <div ref={hudHexRef} className="font-mono text-[20px] font-semibold leading-6 tracking-wide">
            #000000
          </div>
          <div ref={hudRgbRef} className="font-mono text-[11px] leading-4 text-white/60">
            RGB 0, 0, 0
          </div>
        </div>
        <div className="ml-3 hidden flex-col gap-0.5 text-[11px] leading-4 text-white/55 sm:flex">
          <span>屏幕取色模式</span>
          <span>移动时实时同步绘画软件前景色</span>
          <span>单击左键确认</span>
        </div>
      </div>

      {/* Magnifier */}
      <div ref={lensRef} className="pointer-events-none absolute left-0 top-0 will-change-transform" style={{ transform: "translate3d(-9999px,-9999px,0)" }}>
        <div
          className="rounded-2xl border border-white/15 bg-[#0c0e14]/95 p-2 shadow-[0_22px_60px_rgba(0,0,0,0.6)] ring-1 ring-black/50 backdrop-blur-md"
          style={{ width: "fit-content" }}
        >
          <div className="relative">
            <canvas
              ref={canvasRef}
              className="block rounded-lg bg-black/60"
              style={{ imageRendering: "pixelated", width: previewCss, height: previewCss }}
            />
            <canvas
              ref={overlayCanvasRef}
              aria-hidden="true"
              className="pointer-events-none absolute left-0 top-0 block rounded-lg"
              style={{ imageRendering: "pixelated", width: previewCss, height: previewCss }}
            />
          </div>
          <div className="flex items-center gap-2 px-1 pb-0.5 pt-2">
            <span ref={swatchRef} className="h-7 w-7 shrink-0 rounded-lg ring-1 ring-white/25" style={{ background: "#000" }} />
            <div className="min-w-0">
              <div ref={hexRef} className="font-mono text-[15px] font-semibold leading-5 tracking-wide text-white">
                #000000
              </div>
              <div ref={rgbRef} className="font-mono text-[10.5px] leading-4 text-white/60">
                RGB 0, 0, 0
              </div>
            </div>
            <span ref={zoomTagRef} className="ml-auto shrink-0 self-start rounded-md bg-white/10 px-1.5 py-0.5 text-[10px] font-semibold text-white/75">
              {options.zoom}×
            </span>
          </div>
        </div>
      </div>

      {/* Bottom hint bar */}
      <div className="pointer-events-none absolute bottom-6 left-1/2 flex -translate-x-1/2 items-center gap-4 rounded-full border border-white/12 bg-[#0c0e14]/92 px-5 py-2.5 text-[12.5px] text-white/85 shadow-[0_16px_40px_rgba(0,0,0,0.5)] ring-1 ring-black/40 backdrop-blur-md">
        <span className="flex items-center gap-1.5">
          <kbd className="rounded-md bg-white/12 px-2 py-0.5 font-sans text-[11.5px] font-semibold text-white">左键</kbd>
          确认取色
        </span>
        <span className="h-3.5 w-px bg-white/15" />
        <span className="flex items-center gap-1.5">
          <kbd className="rounded-md bg-white/12 px-2 py-0.5 font-sans text-[11.5px] font-semibold text-white">右键 / Esc</kbd>
          取消
        </span>
        <span className="h-3.5 w-px bg-white/15" />
        <span className="flex items-center gap-1.5">
          <kbd className="rounded-md bg-white/12 px-2 py-0.5 font-sans text-[11.5px] font-semibold text-white">G</kbd>
          {options.grid ? "网格：开" : "网格：关"}
        </span>
        <span className="h-3.5 w-px bg-white/15" />
        <span className="flex items-center gap-1.5">
          <kbd className="rounded-md bg-white/12 px-2 py-0.5 font-sans text-[11.5px] font-semibold text-white">滚轮</kbd>
          缩放 {options.zoom}×
        </span>
        <span className="flex items-center gap-1.5">
          <kbd className="rounded-md bg-white/12 px-2 py-0.5 font-sans text-[11.5px] font-semibold text-white">Alt</kbd>
          {frozen ? "已冻结 · 松开继续" : "按住冻结画面"}
        </span>
        <span className="text-white/60">左键确认并复制 HEX · Shift 隐藏网格</span>
      </div>
    </div>
  );
}