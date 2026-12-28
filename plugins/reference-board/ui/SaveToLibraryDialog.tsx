// 查图画布 → 素材库：保存前选择分类、标签、备注；来源 / 作者 / 链接自动带入。
import { useEffect, useMemo, useState } from "react";
import { Button, Input, Modal, Select } from "@/plugin-sdk";
import { api, errText } from "@/plugin-sdk";
import { BOARD_ID, type BoardItem } from "./boardApi";

const ASSET_ID = "com.artkit.asset-library";

interface LibFolder {
  id: number;
  name: string;
  parentId: number | null;
}
interface LibTag {
  id: number;
  name: string;
}
interface LibTaxonomy {
  folders: LibFolder[];
  tags: LibTag[];
}

function flattenFolders(folders: LibFolder[]): Array<{ id: number; name: string; depth: number }> {
  const byParent = new Map<number | null, LibFolder[]>();
  for (const f of folders) {
    const key = f.parentId ?? null;
    const arr = byParent.get(key) ?? [];
    arr.push(f);
    byParent.set(key, arr);
  }
  for (const arr of byParent.values()) arr.sort((a, b) => a.name.localeCompare(b.name, "zh-CN"));
  const out: Array<{ id: number; name: string; depth: number }> = [];
  const seen = new Set<number>();
  const walk = (parent: number | null, depth: number) => {
    for (const f of byParent.get(parent) ?? []) {
      if (seen.has(f.id)) continue;
      seen.add(f.id);
      out.push({ id: f.id, name: f.name, depth });
      walk(f.id, depth + 1);
    }
  };
  walk(null, 0);
  for (const f of folders) if (!seen.has(f.id)) out.push({ id: f.id, name: f.name, depth: 0 });
  return out;
}

function parseTags(text: string): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const raw of text.split(/[,，、;；\n]+/)) {
    const t = raw.trim().replace(/^#+/, "");
    if (!t || seen.has(t.toLowerCase())) continue;
    seen.add(t.toLowerCase());
    out.push(t);
  }
  return out;
}

export function SaveToLibraryDialog({
  item,
  onClose,
  onSaved,
}: {
  item: BoardItem;
  onClose: () => void;
  onSaved: (message: string, error?: boolean) => void;
}) {
  const [taxonomy, setTaxonomy] = useState<LibTaxonomy>({ folders: [], tags: [] });
  const [taxError, setTaxError] = useState<string | null>(null);
  const [folderId, setFolderId] = useState("0");
  const [tagsText, setTagsText] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void api
      .pluginInvoke<LibTaxonomy>(ASSET_ID, "library.taxonomy", {}, 8000)
      .then((t) => {
        if (!cancelled) setTaxonomy({ folders: t?.folders ?? [], tags: t?.tags ?? [] });
      })
      .catch((e) => {
        if (!cancelled) setTaxError(errText(e));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const options = useMemo(() => flattenFolders(taxonomy.folders), [taxonomy.folders]);
  const tags = useMemo(() => parseTags(tagsText), [tagsText]);

  const save = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const comm = await api.commSend(BOARD_ID, "ASSET_SAVE_FROM_BOARD", {
        dataUrl: item.dataUrl,
        name: item.name,
        options: {
          folderId: folderId === "0" ? null : Number(folderId),
          tags,
          note: note.trim(),
          source: item.source ?? "",
          sourceUrl: item.pageUrl ?? "",
          author: item.author ?? "",
          authorUrl: item.authorUrl ?? "",
          pageUrl: item.pageUrl ?? "",
          license: item.license ?? "",
        },
      });
      if (comm?.ok) {
        onSaved(`已存入素材库：${item.name || "图片"}（已带入来源与作者信息）`);
        onClose();
      } else {
        setError(comm?.message ?? "素材库功能未安装或已停用，请在「功能管理」中启用「素材库」后重试");
      }
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open
      title="存入素材库"
      width={460}
      onClose={() => {
        if (!busy) onClose();
      }}
      footer={
        <>
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button variant="primary" loading={busy} onClick={() => void save()}>
            存入素材库
          </Button>
        </>
      }
    >
      <div className="space-y-3.5 text-[13px]">
        <div className="flex items-center gap-3 rounded-[12px] border border-border bg-surface-secondary px-3 py-2.5">
          <img src={item.dataUrl} alt={item.name} className="h-12 w-12 shrink-0 rounded-[8px] object-cover" draggable={false} />
          <div className="min-w-0 flex-1">
            <div className="truncate text-[13px] font-medium text-foreground">{item.name || "未命名图片"}</div>
            <div className="truncate text-[11.5px] text-muted">
              {item.source ? item.source : "本地图片"}
              {item.author ? ` · ${item.author}` : ""}
              {item.pageUrl ? ` · ${item.pageUrl}` : ""}
            </div>
          </div>
        </div>

        {taxError && (
          <div className="rounded-lg border border-warning/40 bg-warning/10 px-3 py-2 text-[12px] text-warning">
            无法读取素材库分类（{taxError}），仍可按默认分类保存。
          </div>
        )}

        <label className="block">
          <div className="mb-1.5 text-[12.5px] font-medium text-foreground">保存到分类</div>
          <Select value={folderId} onChange={(e) => setFolderId(e.target.value)} className="w-full">
            <option value="0">未分类</option>
            {options.map((f) => (
              <option key={f.id} value={String(f.id)}>
                {"　".repeat(f.depth)}
                {f.name}
              </option>
            ))}
          </Select>
        </label>

        <label className="block">
          <div className="mb-1.5 text-[12.5px] font-medium text-foreground">标签（逗号或顿号分隔）</div>
          <Input value={tagsText} onChange={(e) => setTagsText(e.target.value)} placeholder="例如：角色、构图、暖色" />
          {taxonomy.tags.length > 0 && (
            <div className="mt-2 flex flex-wrap gap-1.5">
              {taxonomy.tags
                .filter((t) => !tags.some((x) => x.toLowerCase() === t.name.toLowerCase()))
                .slice(0, 16)
                .map((t) => (
                  <button
                    key={t.id}
                    type="button"
                    onClick={() => setTagsText(tags.length ? `${tagsText}，${t.name}` : t.name)}
                    className="rounded-full border border-border px-2 py-0.5 text-[11.5px] text-muted transition-colors hover:border-accent hover:text-accent"
                  >
                    + {t.name}
                  </button>
                ))}
            </div>
          )}
        </label>

        <label className="block">
          <div className="mb-1.5 text-[12.5px] font-medium text-foreground">备注（可选）</div>
          <textarea
            value={note}
            onChange={(e) => setNote(e.target.value)}
            rows={2}
            placeholder="这张图想参考什么？"
            className="focus-ring w-full resize-y rounded-[10px] border border-border bg-field px-2.5 py-2 text-[13px] text-foreground outline-none placeholder:text-muted"
          />
        </label>

        {error && <div className="rounded-lg border border-danger/40 bg-danger-soft px-3 py-2 text-[12px] text-danger">{error}</div>}
      </div>
    </Modal>
  );
}