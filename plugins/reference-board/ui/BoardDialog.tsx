// 参考图画布管理弹窗：新建、选择打开、重命名、删除画布。
import { useEffect, useState } from "react";
import { Button, Input, Modal } from "@/plugin-sdk";
import { Check, FolderOpen, Layers, Pencil, Plus, Trash2, X } from "lucide-react";
import type { BoardMeta } from "./boardApi";

function fmtTime(ms: number): string {
  if (!ms) return "";
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getMonth() + 1}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function BoardDialog({
  boards,
  activeId,
  busy,
  onClose,
  onOpen,
  onCreate,
  onRename,
  onDelete,
}: {
  boards: BoardMeta[];
  activeId: string;
  busy: boolean;
  onClose: () => void;
  onOpen: (id: string) => Promise<void>;
  onCreate: (name: string) => Promise<void>;
  onRename: (id: string, name: string) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
}) {
  const [newName, setNewName] = useState("");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingName, setEditingName] = useState("");
  const [actionBusy, setActionBusy] = useState(false);

  useEffect(() => {
    setEditingId(null);
    setEditingName("");
  }, [boards.length]);

  const run = async (fn: () => Promise<void>) => {
    if (actionBusy || busy) return;
    setActionBusy(true);
    try {
      await fn();
    } finally {
      setActionBusy(false);
    }
  };

  const create = () => {
    const name = newName.trim() || `画布 ${boards.length + 1}`;
    void run(async () => {
      await onCreate(name);
      setNewName("");
    });
  };

  const active = boards.find((b) => b.id === activeId);
  const sorted = [...boards].sort((a, b) => Number(b.active) - Number(a.active) || b.updatedAt - a.updatedAt);

  return (
    <Modal open title="画布管理" width={520} onClose={onClose}>
      <div className="space-y-3 text-[13px]">
        <div className="flex items-center gap-2 rounded-[12px] border border-border bg-surface-secondary px-3 py-2">
          <Layers className="h-4 w-4 shrink-0 text-accent" />
          <span className="min-w-0 flex-1 truncate text-[12.5px] text-muted">
            当前画布：<span className="font-medium text-foreground">{active?.name || "默认画布"}</span>
          </span>
          <span className="shrink-0 text-[11.5px] text-muted">共 {boards.length} 个画布</span>
        </div>

        <div className="flex items-center gap-2">
          <Input
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            autoFocus
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                create();
              }
            }}
            placeholder={`新画布名称（默认：画布 ${boards.length + 1}）`}
            className="h-9 min-w-0 flex-1 text-[12.5px]"
          />
          <Button variant="primary" className="h-9 shrink-0 gap-1.5 px-3 text-[12.5px]" loading={actionBusy} onClick={create}>
            <Plus className="h-3.5 w-3.5" />
            新建画布
          </Button>
        </div>

        <div className="max-h-[min(46vh,360px)] space-y-1.5 overflow-y-auto overscroll-contain pr-0.5" data-board-list>
          {sorted.map((b) => {
            const isActive = b.id === activeId;
            const isEditing = editingId === b.id;
            return (
              <div
                key={b.id}
                className={
                  "flex items-center gap-2 rounded-[12px] border px-2.5 py-2 transition-colors " +
                  (isActive ? "border-accent/50 bg-accent-soft/50" : "border-border bg-surface hover:bg-surface-secondary")
                }
              >
                {isEditing ? (
                  <>
                    <Input
                      value={editingName}
                      onChange={(e) => setEditingName(e.target.value)}
                      autoFocus
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          const name = editingName.trim();
                          if (!name) return;
                          void run(async () => {
                            await onRename(b.id, name);
                            setEditingId(null);
                          });
                        } else if (e.key === "Escape") {
                          setEditingId(null);
                        }
                      }}
                      className="h-8 min-w-0 flex-1 text-[12.5px]"
                    />
                    <button
                      type="button"
                      title="保存名称"
                      aria-label="保存名称"
                      disabled={actionBusy || !editingName.trim()}
                      onClick={() =>
                        void run(async () => {
                          await onRename(b.id, editingName.trim());
                          setEditingId(null);
                        })
                      }
                      className="flex h-8 w-7 shrink-0 items-center justify-center rounded-md text-accent hover:bg-surface-secondary disabled:opacity-40"
                    >
                      <Check className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      title="取消重命名"
                      aria-label="取消重命名"
                      onClick={() => setEditingId(null)}
                      className="flex h-8 w-7 shrink-0 items-center justify-center rounded-md text-muted hover:bg-surface-secondary"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  </>
                ) : (
                  <>
                    <FolderOpen className={"h-4 w-4 shrink-0 " + (isActive ? "text-accent" : "text-muted")} />
                    <button
                      type="button"
                      onClick={() => {
                        if (isActive) {
                          onClose();
                        } else {
                          void run(() => onOpen(b.id));
                        }
                      }}
                      className="min-w-0 flex-1 text-left"
                      title={isActive ? "当前画布" : "打开这个画布"}
                    >
                      <div className="flex items-center gap-1.5">
                        <span className="truncate text-[12.5px] font-medium text-foreground">{b.name}</span>
                        {isActive && (
                          <span className="shrink-0 rounded-full bg-accent px-1.5 py-0.5 text-[9.5px] font-medium leading-none text-accent-foreground">
                            当前
                          </span>
                        )}
                      </div>
                      <div className="mt-0.5 truncate text-[11px] text-muted">
                        {b.itemCount} 张图片{b.updatedAt ? ` · 更新于 ${fmtTime(b.updatedAt)}` : ""}
                      </div>
                    </button>
                    {!isActive && (
                      <Button
                        size="sm"
                        variant="secondary"
                        className="h-7 shrink-0 px-2 text-[11.5px]"
                        disabled={actionBusy || busy}
                        onClick={() => void run(() => onOpen(b.id))}
                      >
                        打开
                      </Button>
                    )}
                    <button
                      type="button"
                      title="重命名画布"
                      aria-label={`重命名 ${b.name}`}
                      onClick={() => {
                        setEditingId(b.id);
                        setEditingName(b.name);
                      }}
                      className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-muted hover:bg-surface-secondary hover:text-foreground"
                    >
                      <Pencil className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      title={boards.length <= 1 ? "至少保留一个画布" : "删除画布"}
                      aria-label={`删除 ${b.name}`}
                      disabled={boards.length <= 1 || actionBusy || busy}
                      onClick={() => void run(() => onDelete(b.id))}
                      className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-muted hover:bg-danger-soft hover:text-danger disabled:pointer-events-none disabled:opacity-30"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </>
                )}
              </div>
            );
          })}
        </div>

        <div className="text-[11px] leading-4 text-muted">
          画布会自动保存；切换或新建前也会先保存当前画布。删除画布会同时删除其中的图片副本，无法恢复。
        </div>
      </div>
    </Modal>
  );
}