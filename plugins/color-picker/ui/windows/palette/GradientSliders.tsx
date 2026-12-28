// 渐变模块：三条可自定义端点的渐变滑块；色块位于滑块左右，不显示十六进制或小字。
import { useCallback, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { hexToRgb, rgbToHex } from "../../colorMath";
import type { RGB } from "./paletteTypes";

interface GradientRow {
  id: string;
  from: string;
  to: string;
  at: number;
}

const STORAGE_KEY = "artkit.palette.gradientSliders.v1";

function clamp01(n: number): number {
  return Math.min(1, Math.max(0, n));
}

function mix(from: string, to: string, t: number): RGB {
  const a = hexToRgb(from) ?? { r: 0, g: 0, b: 0 };
  const b = hexToRgb(to) ?? { r: 255, g: 255, b: 255 };
  const k = clamp01(t);
  return {
    r: Math.round(a.r + (b.r - a.r) * k),
    g: Math.round(a.g + (b.g - a.g) * k),
    b: Math.round(a.b + (b.b - a.b) * k),
  };
}

function loadRows(rgb: RGB): GradientRow[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as unknown;
      if (Array.isArray(parsed) && parsed.length === 3) {
        const rows = parsed.filter(
          (x): x is GradientRow =>
            !!x &&
            typeof x === "object" &&
            typeof (x as GradientRow).from === "string" &&
            typeof (x as GradientRow).to === "string" &&
            typeof (x as GradientRow).at === "number" &&
            /^#[0-9a-f]{6}$/i.test((x as GradientRow).from) &&
            /^#[0-9a-f]{6}$/i.test((x as GradientRow).to),
        );
        if (rows.length === 3) return rows;
      }
    }
  } catch {
    /* ignore corrupt cache */
  }
  const current = rgbToHex(rgb.r, rgb.g, rgb.b);
  return [
    { id: "tint", from: "#FFFFFF", to: current, at: 0.5 },
    { id: "hue", from: "#808080", to: current, at: 0.5 },
    { id: "shade", from: "#000000", to: current, at: 0.5 },
  ];
}

export function GradientSliders({ rgb, onChange }: { rgb: RGB; onChange: (rgb: RGB) => void }) {
  const [rows, setRows] = useState<GradientRow[]>(() => loadRows(rgb));
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const dragRef = useRef<{ index: number; el: HTMLDivElement } | null>(null);

  const persist = (next: GradientRow[]) => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    } catch {
      /* ignore */
    }
  };

  const updateRow = useCallback((index: number, patch: Partial<GradientRow>) => {
    setRows((prev) => {
      const next = prev.map((row, i) => (i === index ? { ...row, ...patch } : row));
      persist(next);
      return next;
    });
  }, []);

  const applyAt = useCallback(
    (index: number, el: HTMLDivElement, clientX: number) => {
      const rect = el.getBoundingClientRect();
      if (rect.width < 1) return;
      const at = clamp01((clientX - rect.left) / rect.width);
      const row = rowsRef.current[index];
      if (!row) return;
      updateRow(index, { at });
      onChange(mix(row.from, row.to, at));
    },
    [onChange, updateRow],
  );

  const onPointerDown = (index: number) => (e: ReactPointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    const el = e.currentTarget;
    dragRef.current = { index, el };
    el.setPointerCapture(e.pointerId);
    applyAt(index, el, e.clientX);
  };
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.el !== e.currentTarget) return;
    applyAt(drag.index, e.currentTarget, e.clientX);
  };
  const onPointerEnd = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (dragRef.current?.el === e.currentTarget) dragRef.current = null;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
  };

  return (
    <div className="flex w-full flex-col gap-2 select-none" data-gradient-sliders>
      {rows.map((row, index) => (
        <div key={row.id} className="flex items-center gap-1.5" data-gradient-row={index}>
          <label
            className="relative block h-[18px] w-[18px] shrink-0 cursor-pointer overflow-hidden rounded-[3px] border border-[var(--pal-track-border)] shadow-inner"
            style={{ backgroundColor: row.from }}
            aria-label="渐变起点"
          >
            <input
              type="color"
              value={row.from}
              onChange={(e) => updateRow(index, { from: e.target.value.toUpperCase() })}
              onPointerDown={(e) => e.stopPropagation()}
              className="absolute inset-0 h-full w-full cursor-pointer opacity-0"
            />
          </label>

          <div
            className="relative h-[18px] min-w-0 flex-1 cursor-pointer touch-none rounded-full border border-[var(--pal-track-border)]"
            style={{ background: `linear-gradient(90deg, ${row.from} 0%, ${row.to} 100%)` }}
            data-gradient-track={index}
            onPointerDown={onPointerDown(index)}
            onPointerMove={onPointerMove}
            onPointerUp={onPointerEnd}
            onPointerCancel={onPointerEnd}
          >
            <div
              className="pointer-events-none absolute top-1/2 h-[14px] w-[8px] -translate-x-1/2 -translate-y-1/2 rounded-[1px] border border-black/70 bg-white shadow-[0_0_0_1px_rgba(255,255,255,0.35)]"
              style={{ left: `${row.at * 100}%` }}
            />
          </div>

          <label
            className="relative block h-[18px] w-[18px] shrink-0 cursor-pointer overflow-hidden rounded-[3px] border border-[var(--pal-track-border)] shadow-inner"
            style={{ backgroundColor: row.to }}
            aria-label="渐变终点"
          >
            <input
              type="color"
              value={row.to}
              onChange={(e) => updateRow(index, { to: e.target.value.toUpperCase() })}
              onPointerDown={(e) => e.stopPropagation()}
              className="absolute inset-0 h-full w-full cursor-pointer opacity-0"
            />
          </label>
        </div>
      ))}
    </div>
  );
}