// 调色面板标题栏：颜色编号复制、拖动窗口、编辑布局、设置、常驻、尺寸与隐藏按钮。

import type { PointerEvent as ReactPointerEvent } from "react";
import { LayoutGrid, Lock, Ruler, Settings2, Unlock, X } from "lucide-react";

export interface PaletteTitleBarProps {
  solidBg: boolean;
  shortcut: string;
  onStartDrag: (e: ReactPointerEvent<HTMLDivElement>) => void;
  hex: string;
  status: string;
  copiedHex: boolean;
  onCopyHex: () => void | Promise<void>;
  editMode: boolean;
  onToggleEdit: () => void;
  showSettings: boolean;
  onToggleSettings: () => void;
  mode: string;
  onTogglePin: () => void | Promise<void>;
  showSize: boolean;
  onToggleSize: () => void;
  onHide: () => void | Promise<void>;
}

export function PaletteTitleBar({
  solidBg,
  shortcut,
  onStartDrag,
  hex,
  status,
  copiedHex,
  onCopyHex,
  editMode,
  onToggleEdit,
  showSettings,
  onToggleSettings,
  mode,
  onTogglePin,
  showSize,
  onToggleSize,
  onHide,
}: PaletteTitleBarProps) {
  return (
    <div
      className={
        "flex h-[38px] shrink-0 cursor-grab items-center gap-1.5 bg-[var(--pal-header-bg)] px-2.5 active:cursor-grabbing " +
        (solidBg ? "border-b border-border" : "")
      }
      onPointerDown={onStartDrag}
      title={shortcut ? `${shortcut} · 拖动移动` : "拖动移动"}
    >
      <span
        className="h-4 w-4 shrink-0 rounded-full border border-white/20 shadow-inner"
        style={{ backgroundColor: hex }}
        title={status ? `${hex} · ${status}` : hex}
      />
      <button
        type="button"
        data-hex-copy
        data-no-drag
        aria-label={`复制颜色编号 ${hex.toUpperCase()}`}
        title={status ? `点击复制 ${hex.toUpperCase()} · ${status}` : `点击复制颜色编号 ${hex.toUpperCase()}`}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={() => void onCopyHex()}
        className="shrink-0 rounded-md px-1 py-0.5 font-mono text-[12.5px] font-semibold tracking-tight text-foreground transition-colors hover:bg-surface-secondary"
      >
        {hex.toUpperCase()}
      </button>
      {copiedHex && <span className="shrink-0 rounded bg-success/15 px-1 text-[10px] font-medium text-success">已复制</span>}
      <div className="min-w-0 flex-1" />
      <button
        type="button"
        aria-label="编辑面板布局"
        aria-pressed={editMode}
        title={editMode ? "退出编辑：隐藏拖动、删除和添加控件" : "编辑面板：拖动模块到左/右栏、添加或删除模块"}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={onToggleEdit}
        className={
          "flex h-6 w-6 shrink-0 items-center justify-center rounded-md transition-colors " +
          (editMode ? "bg-accent-soft text-accent" : "text-muted hover:bg-surface-secondary hover:text-foreground")
        }
      >
        <LayoutGrid className="h-3.5 w-3.5" />
      </button>
      <button
        type="button"
        data-popover-trigger="settings"
        aria-label="调色面板设置"
        title="设置"
        onPointerDown={(e) => e.stopPropagation()}
        onClick={onToggleSettings}
        className={
          "flex h-6 w-6 shrink-0 items-center justify-center rounded-md transition-colors " +
          (showSettings ? "bg-accent-soft text-accent" : "text-muted hover:bg-surface-secondary hover:text-foreground")
        }
      >
        <Settings2 className="h-3.5 w-3.5" />
      </button>
      <button
        type="button"
        aria-label="长期常驻"
        title={mode === "long" ? "已长期常驻：点击取消；快捷键切换显示/隐藏" : "长期常驻：跨重启保留在屏幕上，可用快捷键打开或关闭"}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={onTogglePin}
        className={
          "flex h-6 w-6 shrink-0 items-center justify-center rounded-md transition-colors " +
          (mode === "long" ? "bg-accent-soft text-accent" : "text-muted hover:bg-surface-secondary hover:text-foreground")
        }
      >
        {mode === "long" ? <Lock className="h-3.5 w-3.5" /> : <Unlock className="h-3.5 w-3.5" />}
      </button>
      <button
        type="button"
        data-popover-trigger="size"
        aria-label="调整面板尺寸"
        title="面板尺寸"
        onPointerDown={(e) => e.stopPropagation()}
        onClick={onToggleSize}
        className={
          "flex h-6 w-6 shrink-0 items-center justify-center rounded-md transition-colors " +
          (showSize ? "bg-accent-soft text-accent" : "text-muted hover:bg-surface-secondary hover:text-foreground")
        }
      >
        <Ruler className="h-3.5 w-3.5" />
      </button>
      <button
        type="button"
        aria-label="隐藏调色面板"
        title="隐藏面板（不改变固定模式）"
        onPointerDown={(e) => e.stopPropagation()}
        onClick={onHide}
        className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-muted transition-colors hover:bg-danger-soft hover:text-danger"
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}