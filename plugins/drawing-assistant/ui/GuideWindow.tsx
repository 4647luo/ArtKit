import { useEffect, useMemo, useState } from "react";
import { da, type GuidesConfig } from "./da";

interface Seg {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  dash?: boolean;
}

/**
 * 绘画辅助线 · 独立透明覆盖窗口（`guides` 视图）。
 * 宿主把窗口铺满某台显示器并设置为鼠标穿透，本组件只负责按后端保存的设置绘制辅助线；
 * 它不修改任何绘画软件的画布内容，也不是笔刷对称/图层镜像。
 */
export function GuideWindow() {
  const [guides, setGuides] = useState<GuidesConfig | null>(null);
  const [size, setSize] = useState({ w: window.innerWidth, h: window.innerHeight });

  useEffect(() => {
    const htmlBg = document.documentElement.style.background;
    const bodyBg = document.body.style.background;
    document.documentElement.style.background = "transparent";
    document.body.style.background = "transparent";
    const onResize = () => setSize({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("resize", onResize);
      document.documentElement.style.background = htmlBg;
      document.body.style.background = bodyBg;
    };
  }, []);

  // 设置由“绘画辅助”主页面写入功能后端；这里轻量轮询保持同步（覆盖窗口自身不接受输入）。
  useEffect(() => {
    let alive = true;
    const pull = async () => {
      try {
        const { guides: g } = await da.guidesGet();
        if (alive) setGuides(g);
      } catch {
        /* backend restarting — keep last drawn guides */
      }
    };
    void pull();
    const h = window.setInterval(pull, 600);
    return () => {
      alive = false;
      window.clearInterval(h);
    };
  }, []);

  const segs = useMemo<Seg[]>(() => {
    if (!guides || !guides.visible) return [];
    const W = size.w;
    const H = size.h;
    const out: Seg[] = [];
    const addV = (x: number, dash = false) => out.push({ x1: x, y1: 0, x2: x, y2: H, dash });
    const addH = (y: number, dash = false) => out.push({ x1: 0, y1: y, x2: W, y2: y, dash });

    if (guides.grid.enabled) {
      const step = Math.max(8, Math.min(400, guides.grid.size || 80));
      if (W / step <= 400 && H / step <= 400) {
        for (let x = step; x < W; x += step) addV(x);
        for (let y = step; y < H; y += step) addH(y);
      }
    }
    if (guides.thirds.enabled) {
      addV(W / 3);
      addV((W * 2) / 3);
      addH(H / 3);
      addH((H * 2) / 3);
    }
    if (guides.center.enabled) {
      addV(W / 2);
      addH(H / 2);
    }
    if (guides.diagonal.enabled) {
      out.push({ x1: 0, y1: 0, x2: W, y2: H, dash: true });
      out.push({ x1: W, y1: 0, x2: 0, y2: H, dash: true });
    }
    if (guides.golden.enabled) {
      addV(W * 0.382);
      addV(W * 0.618);
      addH(H * 0.382);
      addH(H * 0.618);
    }
    if (guides.horizontal.enabled) addH(Math.max(0, Math.min(1, guides.horizontal.pos)) * H);
    if (guides.vertical.enabled) addV(Math.max(0, Math.min(1, guides.vertical.pos)) * W);
    if (guides.symmetry.enabled) {
      if (guides.symmetry.axis === "v" || guides.symmetry.axis === "both") addV(W / 2, true);
      if (guides.symmetry.axis === "h" || guides.symmetry.axis === "both") addH(H / 2, true);
    }
    const addAngled = (angleDeg: number, spacing: number, offset: number, count: number) => {
      const a = (angleDeg * Math.PI) / 180;
      const nx = Math.cos(a);
      const ny = Math.sin(a);
      const tx = -ny;
      const ty = nx;
      const cx = W / 2;
      const cy = H / 2;
      const L = W + H + Math.abs(spacing) * count + Math.abs(offset) + 50;
      for (let i = 0; i < count; i++) {
        const k = i - (count - 1) / 2;
        const d = offset + k * spacing;
        const px = cx + nx * d;
        const py = cy + ny * d;
        out.push({ x1: px - tx * L, y1: py - ty * L, x2: px + tx * L, y2: py + ty * L });
      }
    };
    if (guides.parallel.enabled) {
      const count = Math.max(1, Math.min(24, Math.round(guides.parallel.count) || 1));
      const spacing = Math.max(8, Math.min(2000, guides.parallel.spacing || 120));
      addAngled(guides.parallel.angle || 0, spacing, guides.parallel.offset || 0, count);
    }
    if (guides.custom.enabled) {
      addAngled(guides.custom.angle || 0, 0, guides.custom.offset || 0, 1);
    }
    return out;
  }, [guides, size]);

  if (!guides || !guides.visible) {
    return <div className="pointer-events-none fixed inset-0 bg-transparent" />;
  }

  const stroke = guides.color || "#FFD666";
  const opacity = Math.max(0.05, Math.min(1, guides.opacity));
  const thickness = Math.max(0.5, Math.min(12, guides.thickness || 1));
  const W = size.w;
  const H = size.h;
  const rulerTop = guides.ruler.enabled && (guides.ruler.edges === "top" || guides.ruler.edges === "both");
  const rulerLeft = guides.ruler.enabled && (guides.ruler.edges === "left" || guides.ruler.edges === "both");
  const ticks: Array<{ x1: number; y1: number; x2: number; y2: number; label?: string; lx: number; ly: number }> = [];
  if (rulerTop) {
    for (let x = 0; x <= W; x += 25) {
      const major = x % 100 === 0;
      ticks.push({ x1: x, y1: 0, x2: x, y2: major ? 12 : 6, label: major ? String(x) : undefined, lx: x + 2, ly: 22 });
    }
  }
  if (rulerLeft) {
    for (let y = 0; y <= H; y += 25) {
      const major = y % 100 === 0;
      ticks.push({ x1: 0, y1: y, x2: major ? 12 : 6, y2: y, label: major ? String(y) : undefined, lx: 14, ly: y + 3 });
    }
  }

  return (
    <div className="pointer-events-none fixed inset-0 overflow-hidden bg-transparent">
      <svg width={W} height={H} className="block" style={{ width: "100%", height: "100%" }} shapeRendering="geometricPrecision">
        <g stroke={stroke} strokeOpacity={opacity} strokeWidth={thickness} fill="none">
          {segs.map((s, i) => (
            <line
              key={i}
              x1={s.x1}
              y1={s.y1}
              x2={s.x2}
              y2={s.y2}
              strokeDasharray={s.dash ? `${Math.max(4, thickness * 4)} ${Math.max(3, thickness * 3)}` : undefined}
            />
          ))}
          {guides.ruler.enabled &&
            ticks.map((t, i) => (
              <line key={`r${i}`} x1={t.x1} y1={t.y1} x2={t.x2} y2={t.y2} strokeOpacity={Math.min(1, opacity + 0.15)} />
            ))}
        </g>
        {guides.ruler.enabled && (
          <g fill={stroke} fillOpacity={opacity} fontSize={10} fontFamily="ui-monospace, monospace">
            {ticks
              .filter((t) => t.label)
              .map((t, i) => (
                <text key={`t${i}`} x={t.lx} y={t.ly}>
                  {t.label}
                </text>
              ))}
          </g>
        )}
      </svg>
    </div>
  );
}