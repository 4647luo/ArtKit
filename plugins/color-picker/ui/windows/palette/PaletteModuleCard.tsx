// 调色面板单个模块卡片：标题栏、拖动/移除控件、模块内容与自由布局缩放手柄。

import type { DragEvent as ReactDragEvent, PointerEvent as ReactPointerEvent, ReactNode } from "react";
import { GripVertical, Plus, X } from "lucide-react";
import type { FreeCardPos, ModuleId, PanelColumn } from "./paletteStorage";

export interface PaletteModuleCardProps {
  id: ModuleId;
  col: PanelColumn;
  pos: FreeCardPos | null;
  title: string;
  dragging: boolean;
  over: boolean;
  moving: boolean;
  editMode: boolean;
  frosted: boolean;
  hex: string;
  onCardRef: (id: ModuleId, el: HTMLDivElement | null) => void;
  onDragOver: (e: ReactDragEvent<HTMLDivElement>, id: ModuleId, col: PanelColumn) => void;
  onDragLeave: (e: ReactDragEvent<HTMLDivElement>, id: ModuleId, col: PanelColumn) => void;
  onDrop: (e: ReactDragEvent<HTMLDivElement>, id: ModuleId, col: PanelColumn) => void;
  onStartPointerDrag: (e: ReactPointerEvent<HTMLDivElement>, id: ModuleId, col: PanelColumn) => void;
  onStartResize: (e: ReactPointerEvent<HTMLDivElement>, id: ModuleId) => void;
  onAddSwatch: () => void;
  onRemoveModule: (id: ModuleId) => void;
  children: ReactNode;
}

export function PaletteModuleCard({
  id,
  col,
  pos,
  title,
  dragging,
  over,
  moving,
  editMode,
  frosted,
  hex,
  onCardRef,
  onDragOver,
  onDragLeave,
  onDrop,
  onStartPointerDrag,
  onStartResize,
  onAddSwatch,
  onRemoveModule,
  children,
}: PaletteModuleCardProps) {
  return (
    <div
      ref={(el) => {
        onCardRef(id, el);
      }}
      data-module={id}
      data-card="1"
      data-column={col}
      onDragOver={(e) => onDragOver(e, id, col)}
      onDragLeave={(e) => onDragLeave(e, id, col)}
      onDrop={(e) => onDrop(e, id, col)}
      className={
        "group/card rounded-xl border p-2 shadow-[var(--pal-card-shadow)] transition-shadow " +
        (pos ? "absolute " : "relative w-full ") +
        (moving ? "z-20 " : "z-10 ") +
        (over ? "ring-2 ring-accent/70 " : "") +
        (dragging ? "opacity-45 " : "")
      }
      style={{
        background: "var(--pal-card-bg)",
        borderColor: "var(--pal-card-border)",
        backdropFilter: frosted ? "var(--pal-card-blur)" : undefined,
        WebkitBackdropFilter: frosted ? "var(--pal-card-blur)" : undefined,
        ...(pos ? { left: pos.x, top: pos.y, width: pos.w } : null),
      }}
    >
      <div
        className={
          "flex h-6 items-center gap-0.5 " +
          (editMode ? "cursor-grab select-none active:cursor-grabbing" : "")
        }
        onPointerDown={editMode ? (e) => onStartPointerDrag(e, id, col) : undefined}
      >
        {editMode && (
          <span
            aria-label={`拖动模块 ${title}`}
            title="按住拖到左栏或右栏"
            className="flex h-5 w-4 shrink-0 items-center justify-center text-muted"
          >
            <GripVertical className="h-3.5 w-3.5" />
          </span>
        )}
        <span className={"min-w-0 truncate select-none text-[11.5px] font-semibold " + (id === "swatches" ? "" : "flex-1")}>{title}</span>
        {id === "swatches" && (
          <>
            <button
              type="button"
              onPointerDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation();
                onAddSwatch();
              }}
              aria-label="收藏当前颜色"
              title={`收藏 ${hex}`}
              className="ml-0.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-md border border-border bg-surface shadow-sm transition-colors hover:border-accent/60"
            >
              <Plus className="h-3 w-3 text-accent" />
            </button>
            <span className="min-w-0 flex-1" />
          </>
        )}
        {editMode && (
          <button
            type="button"
            aria-label={`移除 ${title} 模块`}
            title="从面板移除该模块"
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation();
              onRemoveModule(id);
            }}
            className="flex h-5 w-5 shrink-0 items-center justify-center rounded text-muted transition-colors hover:bg-danger-soft hover:text-danger"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        )}
      </div>
      <div className="pt-1">{children}</div>
      {pos && editMode && (
        <div
          role="separator"
          aria-label={`调整 ${title} 卡片宽度`}
          title="按住拖动调整卡片宽度"
          onPointerDown={(e) => onStartResize(e, id)}
          className="absolute bottom-0 right-0 flex h-4 w-4 cursor-nwse-resize items-end justify-end p-[3px] text-muted/70 opacity-60 transition-opacity hover:text-accent hover:opacity-100"
        >
          <span className="block h-2 w-2 rotate-45 border-b-2 border-r-2 border-current" />
        </div>
      )}
    </div>
  );
}