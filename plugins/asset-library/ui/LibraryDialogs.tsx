// 素材库通用弹窗：文字/描述输入（分类、标签、项目）与批量操作选择弹窗。
import { useEffect, useMemo, useState } from "react";
import { Button, Input, Modal, Select } from "@/plugin-sdk";
import { flattenFolders, folderPath, parseTags, type FolderInfo, type Taxonomy } from "./al";

export function TextDialog({
  open,
  title,
  label,
  value,
  onChange,
  placeholder,
  hint,
  secondLabel,
  secondValue,
  onSecondChange,
  secondPlaceholder,
  secondMultiline,
  confirmLabel = "确定",
  busy,
  onConfirm,
  onClose,
}: {
  open: boolean;
  title: string;
  label: string;
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  hint?: string;
  secondLabel?: string;
  secondValue?: string;
  onSecondChange?: (v: string) => void;
  secondPlaceholder?: string;
  secondMultiline?: boolean;
  confirmLabel?: string;
  busy?: boolean;
  onConfirm: () => void;
  onClose: () => void;
}) {
  return (
    <Modal
      open={open}
      title={title}
      width={440}
      onClose={() => {
        if (!busy) onClose();
      }}
      footer={
        <>
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button variant="primary" loading={busy} onClick={onConfirm}>
            {confirmLabel}
          </Button>
        </>
      }
    >
      <div className="space-y-3.5 text-[13px]">
        <label className="block">
          <div className="mb-1.5 text-[12.5px] font-medium text-foreground">{label}</div>
          <Input value={value} onChange={(e) => onChange(e.target.value)} placeholder={placeholder} autoFocus />
          {hint && <div className="mt-1.5 text-[12px] leading-5 text-muted">{hint}</div>}
        </label>
        {secondLabel && onSecondChange && (
          <label className="block">
            <div className="mb-1.5 text-[12.5px] font-medium text-foreground">{secondLabel}</div>
            {secondMultiline ? (
              <textarea
                value={secondValue ?? ""}
                onChange={(e) => onSecondChange(e.target.value)}
                rows={3}
                placeholder={secondPlaceholder}
                className="focus-ring w-full resize-y rounded-[10px] border border-border bg-field px-2.5 py-2 text-[13px] text-foreground outline-none placeholder:text-muted"
              />
            ) : (
              <Input value={secondValue ?? ""} onChange={(e) => onSecondChange(e.target.value)} placeholder={secondPlaceholder} />
            )}
          </label>
        )}
      </div>
    </Modal>
  );
}

export type BatchDialogKind = "folder" | "tag" | "project" | null;

export function BatchDialog({
  kind,
  count,
  taxonomy,
  busy,
  onApply,
  onClose,
}: {
  kind: BatchDialogKind;
  count: number;
  taxonomy: Taxonomy;
  busy: boolean;
  onApply: (kind: Exclude<BatchDialogKind, null>, value: number | string) => void;
  onClose: () => void;
}) {
  const [folderId, setFolderId] = useState("0");
  const [tagText, setTagText] = useState("");
  const [projectId, setProjectId] = useState("");

  useEffect(() => {
    if (!kind) return;
    setFolderId("0");
    setTagText("");
    setProjectId(taxonomy.projects[0] ? String(taxonomy.projects[0].id) : "");
  }, [kind, taxonomy.projects]);

  const folderOptions = useMemo(() => flattenFolders(taxonomy.folders), [taxonomy.folders]);
  const tags = useMemo(() => parseTags(tagText), [tagText]);

  const title =
    kind === "folder"
      ? `移动 ${count} 张素材到分类`
      : kind === "tag"
        ? `为 ${count} 张素材添加标签`
        : `将 ${count} 张素材加入项目`;

  const canApply =
    kind === "folder" ? true : kind === "tag" ? tags.length > 0 : kind === "project" ? !!projectId : false;

  return (
    <Modal
      open={!!kind}
      title={title}
      width={440}
      onClose={() => {
        if (!busy) onClose();
      }}
      footer={
        <>
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!canApply}
            onClick={() => {
              if (kind === "folder") onApply("folder", folderId === "0" ? 0 : Number(folderId));
              else if (kind === "tag") onApply("tag", tagText);
              else if (kind === "project") onApply("project", Number(projectId));
            }}
          >
            确定
          </Button>
        </>
      }
    >
      <div className="space-y-3 text-[13px]">
        {kind === "folder" && (
          <>
            <div className="text-[12.5px] text-muted">点击目标分类即可快速移动：</div>
            <div className="grid max-h-[220px] grid-cols-2 gap-1.5 overflow-y-auto pr-0.5">
              <button
                type="button"
                onClick={() => setFolderId("0")}
                className={
                  "truncate rounded-lg border px-2.5 py-1.5 text-left text-[12px] transition-all active:scale-[0.98] " +
                  (folderId === "0" ? "border-accent bg-accent-soft text-accent" : "border-border bg-surface text-foreground hover:border-accent/60")
                }
              >
                未分类
              </button>
              {folderOptions.map((f) => (
                <button
                  key={f.id}
                  type="button"
                  onClick={() => setFolderId(String(f.id))}
                  title={folderPath(taxonomy.folders, f.id)}
                  className={
                    "truncate rounded-lg border px-2.5 py-1.5 text-left text-[12px] transition-all active:scale-[0.98] " +
                    (folderId === String(f.id) ? "border-accent bg-accent-soft text-accent" : "border-border bg-surface text-foreground hover:border-accent/60")
                  }
                >
                  {"　".repeat(Math.min(f.depth, 3))}{f.name}
                </button>
              ))}
            </div>
          </>
        )}
        {kind === "tag" && (
          <>
            <div className="text-[12.5px] text-muted">输入要追加的标签，多个用逗号或顿号分隔（不会移除素材已有的标签）：</div>
            <Input value={tagText} onChange={(e) => setTagText(e.target.value)} placeholder="输入或点下方已有标签，多个用逗号分隔" autoFocus onKeyDown={(e) => {
              if (e.key === "Enter" && tags.length) onApply("tag", tagText);
            }} />
            {taxonomy.tags.length > 0 && (
              <div className="flex max-h-[132px] flex-wrap gap-1.5 overflow-y-auto">
                {taxonomy.tags.map((t) => {
                  const active = tags.some((x) => x.toLowerCase() === t.name.toLowerCase());
                  return (
                    <button
                      key={t.id}
                      type="button"
                      onClick={() => {
                        if (active) {
                          setTagText(tags.filter((x) => x.toLowerCase() !== t.name.toLowerCase()).join("，"));
                        } else {
                          setTagText(tags.length ? `${tagText.replace(/[，,、\s]+$/, "")}，${t.name}` : t.name);
                        }
                      }}
                      className={
                        "rounded-full border px-2 py-0.5 text-[11.5px] transition-all active:scale-95 " +
                        (active ? "border-accent bg-accent text-white" : "border-border text-muted hover:border-accent hover:text-accent")
                      }
                    >
                      {active ? "✓ " : "+ "}{t.name}
                    </button>
                  );
                })}
              </div>
            )}
            {tags.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {tags.map((t) => (
                  <span key={t} className="rounded-full bg-accent-soft px-2 py-0.5 text-[11.5px] text-accent">
                    {t}
                  </span>
                ))}
              </div>
            )}
          </>
        )}
        {kind === "project" && (
          <>
            {taxonomy.projects.length === 0 ? (
              <div className="rounded-lg border border-border bg-surface-secondary px-3 py-2 text-[12.5px] text-muted">
                还没有设计项目，请先在左侧栏「设计项目」旁点击 + 新建项目集合。
              </div>
            ) : (
              <>
                <div className="text-[12.5px] text-muted">选择一个设计项目，所选素材会加入该集合：</div>
                <Select value={projectId} onChange={(e) => setProjectId(e.target.value)} className="w-full">
                  {taxonomy.projects.map((p) => (
                    <option key={p.id} value={String(p.id)}>
                      {p.name}（{p.count}）
                    </option>
                  ))}
                </Select>
              </>
            )}
          </>
        )}
      </div>
    </Modal>
  );
}