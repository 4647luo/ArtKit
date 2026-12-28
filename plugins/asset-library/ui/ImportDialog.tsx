// 导入确认弹窗：本地选择 / 拖拽进来的图片，在入库前统一选择分类、标签、备注与来源信息。
import { useEffect, useMemo, useState } from "react";
import { FolderInput, X } from "lucide-react";
import { Button, Input, Modal, Select, cx } from "@/plugin-sdk";
import {
  EMPTY_IMPORT_OPTIONS,
  al,
  errText,
  flattenFolders,
  parseTags,
  type ImportInput,
  type ImportOptions,
  type ImportPathsResult,
  type Taxonomy,
} from "./al";

export interface ImportSummary {
  imported: number;
  duplicates: number;
  failed: number;
  firstError?: string;
}

export function ImportDialog({
  open,
  inputs,
  taxonomy,
  onClose,
  onDone,
}: {
  open: boolean;
  inputs: ImportInput[];
  taxonomy: Taxonomy;
  onClose: () => void;
  onDone: (summary: ImportSummary) => void;
}) {
  const [folderId, setFolderId] = useState("0");
  const [tagsText, setTagsText] = useState("");
  const [note, setNote] = useState("");
  const [source, setSource] = useState("");
  const [author, setAuthor] = useState("");
  const [authorUrl, setAuthorUrl] = useState("");
  const [pageUrl, setPageUrl] = useState("");
  const [license, setLicense] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setFolderId("0");
    setTagsText("");
    setNote("");
    setSource("");
    setAuthor("");
    setAuthorUrl("");
    setPageUrl("");
    setLicense("");
    setBusy(false);
    setError(null);
  }, [open]);

  const folderOptions = useMemo(() => flattenFolders(taxonomy.folders), [taxonomy.folders]);
  const tags = useMemo(() => parseTags(tagsText), [tagsText]);

  const addTag = (name: string) => {
    if (tags.some((t) => t.toLowerCase() === name.toLowerCase())) return;
    setTagsText(tags.length ? `${tagsText}，${name}` : name);
  };

  const submit = async () => {
    if (!inputs.length || busy) return;
    setBusy(true);
    setError(null);
    const options: ImportOptions = {
      ...EMPTY_IMPORT_OPTIONS,
      folderId: folderId === "0" ? null : Number(folderId),
      tags,
      note: note.trim(),
      source: source.trim(),
      sourceUrl: pageUrl.trim(),
      author: author.trim(),
      authorUrl: authorUrl.trim(),
      pageUrl: pageUrl.trim(),
      license: license.trim(),
    };
    let imported = 0;
    let duplicates = 0;
    let failed = 0;
    let firstError: string | undefined;
    try {
      const pathInputs = inputs.filter((i) => i.kind === "path" && i.path);
      if (pathInputs.length) {
        const res = await al<ImportPathsResult>(
          "asset.importPaths",
          { paths: pathInputs.map((i) => i.path), options },
          120000,
        );
        imported += res.imported ?? 0;
        duplicates += res.duplicates ?? 0;
        for (const e of res.errors ?? []) {
          failed += 1;
          if (!firstError) firstError = `${e.path.split(/[\\/]/).pop() ?? "文件"}：${e.error}`;
        }
      }
      for (const item of inputs.filter((i) => i.kind === "data" && i.dataUrl)) {
        try {
          const res = await al<{ asset: { id: string }; duplicate: boolean }>(
            "asset.importData",
            {
              dataUrl: item.dataUrl,
              name: item.name ?? "",
              options,
              importedFrom: "local-drop",
            },
            120000,
          );
          if (res.duplicate) duplicates += 1;
          else imported += 1;
        } catch (e) {
          failed += 1;
          if (!firstError) firstError = `${item.name ?? "拖入的图片"}：${errText(e)}`;
        }
      }
      onDone({ imported, duplicates, failed, firstError });
      onClose();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };

  const firstNames = inputs
    .slice(0, 3)
    .map((i) => i.name ?? i.path?.split(/[\\/]/).pop() ?? "图片")
    .join("、");

  return (
    <Modal
      open={open}
      title={`导入到素材库（${inputs.length} 张）`}
      onClose={() => {
        if (!busy) onClose();
      }}
      width={560}
      footer={
        <>
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button variant="primary" loading={busy} onClick={() => void submit()} icon={<FolderInput className="h-4 w-4" />}>
            导入 {inputs.length} 张
          </Button>
        </>
      }
    >
      <div className="space-y-4 text-[13px]">
        <div className="truncate rounded-lg border border-border bg-surface-secondary px-3 py-2 text-[12.5px] text-muted" title={firstNames}>
          已选：{firstNames}
          {inputs.length > 3 ? ` 等 ${inputs.length} 张` : ""}
        </div>

        <div className="grid grid-cols-2 gap-3">
          <label className="col-span-2 block">
            <div className="mb-1.5 text-[12.5px] font-medium text-foreground">保存到分类</div>
            <Select value={folderId} onChange={(e) => setFolderId(e.target.value)} className="w-full">
              <option value="0">未分类</option>
              {folderOptions.map((f) => (
                <option key={f.id} value={String(f.id)}>
                  {"　".repeat(f.depth)}
                  {f.name}
                </option>
              ))}
            </Select>
          </label>

          <label className="col-span-2 block">
            <div className="mb-1.5 text-[12.5px] font-medium text-foreground">标签（逗号或顿号分隔）</div>
            <Input value={tagsText} onChange={(e) => setTagsText(e.target.value)} placeholder="例如：女性、盔甲、侧脸" />
            {tags.length > 0 && (
              <div className="mt-2 flex flex-wrap gap-1.5">
                {tags.map((t) => (
                  <span key={t} className="inline-flex items-center gap-1 rounded-full bg-accent-soft px-2 py-0.5 text-[11.5px] text-accent">
                    {t}
                    <button
                      type="button"
                      aria-label={`移除标签 ${t}`}
                      onClick={() => setTagsText(tags.filter((x) => x !== t).join("，"))}
                      className="rounded-full hover:bg-accent/20"
                    >
                      <X className="h-3 w-3" />
                    </button>
                  </span>
                ))}
              </div>
            )}
            {taxonomy.tags.length > 0 && (
              <div className="mt-2 flex max-h-[52px] flex-wrap gap-1.5 overflow-y-auto">
                {taxonomy.tags
                  .filter((t) => !tags.some((x) => x.toLowerCase() === t.name.toLowerCase()))
                  .slice(0, 24)
                  .map((t) => (
                    <button
                      key={t.id}
                      type="button"
                      onClick={() => addTag(t.name)}
                      className="rounded-full border border-border px-2 py-0.5 text-[11.5px] text-muted transition-colors hover:border-accent hover:text-accent"
                    >
                      + {t.name}
                    </button>
                  ))}
              </div>
            )}
          </label>

          <label className="col-span-2 block">
            <div className="mb-1.5 text-[12.5px] font-medium text-foreground">备注</div>
            <textarea
              value={note}
              onChange={(e) => setNote(e.target.value)}
              rows={2}
              placeholder="这组图想用来参考什么？"
              className="focus-ring w-full resize-y rounded-[10px] border border-border bg-field px-2.5 py-2 text-[13px] text-foreground outline-none placeholder:text-muted"
            />
          </label>
        </div>

        <div>
          <div className="mb-2 text-[12px] font-semibold uppercase tracking-wider text-muted">来源信息（可选）</div>
          <div className="grid grid-cols-2 gap-3">
            <label className="block">
              <div className="mb-1 text-[12px] text-muted">来源 / 网站</div>
              <Input value={source} onChange={(e) => setSource(e.target.value)} placeholder="Pixiv / 画师主页" />
            </label>
            <label className="block">
              <div className="mb-1 text-[12px] text-muted">作者</div>
              <Input value={author} onChange={(e) => setAuthor(e.target.value)} placeholder="原作者" />
            </label>
            <label className="block">
              <div className="mb-1 text-[12px] text-muted">来源链接 / 作品页</div>
              <Input value={pageUrl} onChange={(e) => setPageUrl(e.target.value)} placeholder="https://..." />
            </label>
            <label className="block">
              <div className="mb-1 text-[12px] text-muted">作者主页</div>
              <Input value={authorUrl} onChange={(e) => setAuthorUrl(e.target.value)} placeholder="https://..." />
            </label>
            <label className="col-span-2 block">
              <div className="mb-1 text-[12px] text-muted">许可 / 版权说明</div>
              <Input value={license} onChange={(e) => setLicense(e.target.value)} placeholder="例如：仅个人练习参考" />
            </label>
          </div>
        </div>

        {error && <div className="rounded-lg border border-danger/40 bg-danger-soft px-3 py-2 text-[12.5px] text-danger">{error}</div>}
        <div className={cx("text-[12px] leading-5 text-muted")}>
          原图会按原始字节保存到本地素材库，不重新压缩；缩略图单独生成，之后可随时在详情里修改分类、标签和备注。
        </div>
      </div>
    </Modal>
  );
}