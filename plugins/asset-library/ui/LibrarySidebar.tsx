// 素材库左侧导航：快捷入口、多级分类树、标签、设计项目集合。
import { useMemo, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Clock,
  Folder,
  FolderKanban,
  FolderOpen,
  FolderPlus,
  Heart,
  Inbox,
  LibraryBig,
  Pencil,
  Plus,
  Tag,
  Trash2,
} from "lucide-react";
import {
  buildFolderTree,
  type FolderInfo,
  type FolderTreeNode,
  type ProjectInfo,
  type TagInfo,
  type Taxonomy,
} from "./al";

export type Scope =
  | { kind: "all" | "recent" | "uncategorized" | "favorites" }
  | { kind: "folder" | "tag" | "project"; id: number };

interface Props {
  taxonomy: Taxonomy;
  scope: Scope;
  onScope: (s: Scope) => void;
  onNewFolder: (parentId: number | null) => void;
  onRenameFolder: (f: FolderInfo) => void;
  onDeleteFolder: (f: FolderInfo) => void;
  onNewTag: () => void;
  onRenameTag: (t: TagInfo) => void;
  onDeleteTag: (t: TagInfo) => void;
  onNewProject: () => void;
  onEditProject: (p: ProjectInfo) => void;
  onDeleteProject: (p: ProjectInfo) => void;
}

function SectionHeader({
  title,
  onAdd,
  addTitle,
}: {
  title: string;
  onAdd?: () => void;
  addTitle?: string;
}) {
  return (
    <div className="mb-1 flex items-center justify-between px-2">
      <span className="text-[11px] font-semibold uppercase tracking-wider text-muted">{title}</span>
      {onAdd && (
        <button
          type="button"
          title={addTitle}
          aria-label={addTitle}
          onClick={onAdd}
          className="flex h-5 w-5 items-center justify-center rounded-md text-muted transition-colors hover:bg-surface-secondary hover:text-foreground"
        >
          <Plus className="h-3.5 w-3.5" />
        </button>
      )}
    </div>
  );
}

function rowClass(active: boolean): string {
  return (
    "group flex w-full items-center gap-1.5 rounded-[8px] px-2 py-[6px] text-left text-[12.5px] transition-colors " +
    (active
      ? "bg-accent-soft font-medium text-accent"
      : "text-muted hover:bg-surface-secondary hover:text-foreground")
  );
}

function HoverAction({
  title,
  onClick,
  danger,
  children,
}: {
  title: string;
  onClick: () => void;
  danger?: boolean;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      title={title}
      aria-label={title}
      onClick={(e) => {
        e.stopPropagation();
        onClick();
      }}
      className={
        "flex h-5 w-5 shrink-0 items-center justify-center rounded text-muted opacity-0 transition-all group-hover:opacity-100 " +
        (danger ? "hover:bg-danger-soft hover:text-danger" : "hover:bg-surface hover:text-foreground")
      }
    >
      {children}
    </button>
  );
}

function FolderRow({
  node,
  scope,
  collapsed,
  onToggleCollapse,
  onScope,
  onNewFolder,
  onRenameFolder,
  onDeleteFolder,
}: {
  node: FolderTreeNode;
  scope: Scope;
  collapsed: Set<number>;
  onToggleCollapse: (id: number) => void;
  onScope: (s: Scope) => void;
  onNewFolder: (parentId: number | null) => void;
  onRenameFolder: (f: FolderInfo) => void;
  onDeleteFolder: (f: FolderInfo) => void;
}) {
  const hasChildren = node.children.length > 0;
  const isCollapsed = collapsed.has(node.id);
  const active = scope.kind === "folder" && scope.id === node.id;
  return (
    <div>
      <div
        className={rowClass(active)}
        style={{ paddingLeft: 6 + node.depth * 14 }}
      >
        {hasChildren ? (
          <button
            type="button"
            aria-label={isCollapsed ? "展开子分类" : "收起子分类"}
            onClick={(e) => {
              e.stopPropagation();
              onToggleCollapse(node.id);
            }}
            className="flex h-4 w-4 shrink-0 items-center justify-center rounded text-muted hover:text-foreground"
          >
            {isCollapsed ? <ChevronRight className="h-3.5 w-3.5" /> : <ChevronDown className="h-3.5 w-3.5" />}
          </button>
        ) : (
          <span className="h-4 w-4 shrink-0" />
        )}
        <button
          type="button"
          onClick={() => onScope({ kind: "folder", id: node.id })}
          className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
          title={node.name}
        >
          {active ? (
            <FolderOpen className="h-3.5 w-3.5 shrink-0" />
          ) : (
            <Folder className="h-3.5 w-3.5 shrink-0" />
          )}
          <span className="min-w-0 flex-1 truncate">{node.name}</span>
          <span className="shrink-0 text-[11px] tabular-nums opacity-70">{node.count}</span>
        </button>
        <HoverAction title="新建子分类" onClick={() => onNewFolder(node.id)}>
          <Plus className="h-3 w-3" />
        </HoverAction>
        <HoverAction title="重命名分类" onClick={() => onRenameFolder(node)}>
          <Pencil className="h-3 w-3" />
        </HoverAction>
        <HoverAction title="删除分类（不删除图片）" danger onClick={() => onDeleteFolder(node)}>
          <Trash2 className="h-3 w-3" />
        </HoverAction>
      </div>
      {hasChildren && !isCollapsed && (
        <div>
          {node.children.map((child) => (
            <FolderRow
              key={child.id}
              node={child}
              scope={scope}
              collapsed={collapsed}
              onToggleCollapse={onToggleCollapse}
              onScope={onScope}
              onNewFolder={onNewFolder}
              onRenameFolder={onRenameFolder}
              onDeleteFolder={onDeleteFolder}
            />
          ))}
        </div>
      )}
    </div>
  );
}

export function LibrarySidebar({
  taxonomy,
  scope,
  onScope,
  onNewFolder,
  onRenameFolder,
  onDeleteFolder,
  onNewTag,
  onRenameTag,
  onDeleteTag,
  onNewProject,
  onEditProject,
  onDeleteProject,
}: Props) {
  const [collapsed, setCollapsed] = useState<Set<number>>(new Set());
  const tree = useMemo(() => buildFolderTree(taxonomy.folders), [taxonomy.folders]);

  const toggleCollapse = (id: number) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const quick: Array<{
    key: Scope["kind"];
    label: string;
    icon: React.ComponentType<{ className?: string }>;
    count?: number;
  }> = [
    { key: "all", label: "全部素材", icon: LibraryBig, count: taxonomy.stats.total },
    { key: "recent", label: "最近添加", icon: Clock },
    { key: "uncategorized", label: "未分类", icon: Inbox, count: taxonomy.stats.uncategorized },
    { key: "favorites", label: "收藏素材", icon: Heart, count: taxonomy.stats.favorites },
  ];

  return (
    <aside className="flex h-full w-[244px] shrink-0 flex-col border-r border-border bg-surface">
      <div className="min-h-0 flex-1 overflow-y-auto px-2 py-3">
        <SectionHeader title="快捷入口" />
        <div className="space-y-0.5">
          {quick.map((q) => {
            const active = scope.kind === q.key;
            const Icon = q.icon;
            return (
              <button
                key={q.key}
                type="button"
                onClick={() => onScope({ kind: q.key } as Scope)}
                className={rowClass(active)}
              >
                <Icon className={"h-3.5 w-3.5 shrink-0 " + (q.key === "favorites" && active ? "fill-current" : "")} />
                <span className="min-w-0 flex-1 truncate">{q.label}</span>
                {q.count != null && <span className="text-[11px] tabular-nums opacity-70">{q.count}</span>}
              </button>
            );
          })}
        </div>

        <div className="my-3 h-px bg-border" />
        <SectionHeader title="分类" onAdd={() => onNewFolder(null)} addTitle="新建一级分类" />
        <div className="space-y-0.5">
          {tree.length === 0 ? (
            <div className="px-2 py-2 text-[12px] text-muted">还没有分类，点击 + 新建。</div>
          ) : (
            tree.map((node) => (
              <FolderRow
                key={node.id}
                node={node}
                scope={scope}
                collapsed={collapsed}
                onToggleCollapse={toggleCollapse}
                onScope={onScope}
                onNewFolder={onNewFolder}
                onRenameFolder={onRenameFolder}
                onDeleteFolder={onDeleteFolder}
              />
            ))
          )}
        </div>

        <div className="my-3 h-px bg-border" />
        <SectionHeader title="标签" onAdd={onNewTag} addTitle="新建标签" />
        {taxonomy.tags.length === 0 ? (
          <div className="px-2 py-2 text-[12px] text-muted">导入或编辑素材时可添加标签。</div>
        ) : (
          <div className="max-h-[230px] space-y-0.5 overflow-y-auto pr-0.5">
            {taxonomy.tags.map((t) => {
              const active = scope.kind === "tag" && scope.id === t.id;
              return (
                <div key={t.id} className={rowClass(active)}>
                  <button
                    type="button"
                    onClick={() => onScope({ kind: "tag", id: t.id })}
                    className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
                    title={t.name}
                  >
                    <Tag className="h-3.5 w-3.5 shrink-0" />
                    <span className="min-w-0 flex-1 truncate">{t.name}</span>
                    <span className="text-[11px] tabular-nums opacity-70">{t.count}</span>
                  </button>
                  <HoverAction title="重命名标签" onClick={() => onRenameTag(t)}>
                    <Pencil className="h-3 w-3" />
                  </HoverAction>
                  <HoverAction title="删除标签" danger onClick={() => onDeleteTag(t)}>
                    <Trash2 className="h-3 w-3" />
                  </HoverAction>
                </div>
              );
            })}
          </div>
        )}

        <div className="my-3 h-px bg-border" />
        <SectionHeader title="设计项目" onAdd={onNewProject} addTitle="新建设计项目" />
        {taxonomy.projects.length === 0 ? (
          <div className="px-2 py-2 text-[12px] leading-5 text-muted">为不同设计项目创建独立素材集合。</div>
        ) : (
          <div className="space-y-0.5">
            {taxonomy.projects.map((p) => {
              const active = scope.kind === "project" && scope.id === p.id;
              return (
                <div key={p.id} className={rowClass(active)} title={p.description || p.name}>
                  <button
                    type="button"
                    onClick={() => onScope({ kind: "project", id: p.id })}
                    className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
                  >
                    <FolderKanban className="h-3.5 w-3.5 shrink-0" />
                    <span className="min-w-0 flex-1 truncate">{p.name}</span>
                    <span className="text-[11px] tabular-nums opacity-70">{p.count}</span>
                  </button>
                  <HoverAction title="编辑项目" onClick={() => onEditProject(p)}>
                    <Pencil className="h-3 w-3" />
                  </HoverAction>
                  <HoverAction title="删除项目集合" danger onClick={() => onDeleteProject(p)}>
                    <Trash2 className="h-3 w-3" />
                  </HoverAction>
                </div>
              );
            })}
          </div>
        )}
      </div>
      <div className="flex items-center gap-1.5 border-t border-border px-3 py-2.5 text-[11px] text-muted">
        <FolderPlus className="h-3.5 w-3.5" />
        本地存储 · 原图不压缩
      </div>
    </aside>
  );
}