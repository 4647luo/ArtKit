// 素材大图预览 + 编辑 + 删除（移除 / 彻底删除）/ 重新加入参考图画布。
import { useEffect, useMemo, useState } from "react";
import {
  ExternalLink,
  FolderMinus,
  Heart,
  ImageOff,
  Loader2,
  Pipette,
  Plus,
  Send,
  Star,
  Trash2,
  X,
} from "lucide-react";
import { Button, ConfirmDialog, Input, Modal, Select } from "@/plugin-sdk";
import { api } from "@/plugin-sdk";
import { extractPalette, sendColorToPicker } from "./palette";
import {
  al,
  errText,
  flattenFolders,
  folderPath,
  formatBytes,
  formatTime,
  parseTags,
  type AssetMeta,
  type Taxonomy,
} from "./al";

const RATINGS = [1, 2, 3, 4, 5];

export function AssetDetail({
  assetId,
  taxonomy,
  onClose,
  onSaved,
  onDeleted,
  onAddToBoard,
  onNotify,
}: {
  assetId: string | null;
  taxonomy: Taxonomy;
  onClose: () => void;
  onSaved: (asset: AssetMeta) => void;
  onDeleted: (summary: { mode: "remove" | "purge"; removed: number; deletedFiles: number }) => void;
  onAddToBoard: (asset: AssetMeta) => Promise<void>;
  onNotify: (text: string, error?: boolean) => void;
}) {
  const [asset, setAsset] = useState<AssetMeta | null>(null);
  const [originalUrl, setOriginalUrl] = useState<string | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [palette, setPalette] = useState<string[]>([]);
  const [paletteLoading, setPaletteLoading] = useState(false);
  const [sendingColor, setSendingColor] = useState<string | null>(null);

  // 可编辑字段
  const [name, setName] = useState("");
  const [note, setNote] = useState("");
  const [folderId, setFolderId] = useState("0");
  const [tagsText, setTagsText] = useState("");
  const [favorite, setFavorite] = useState(false);
  const [rating, setRating] = useState(0);
  const [projectIds, setProjectIds] = useState<number[]>([]);
  const [source, setSource] = useState("");
  const [sourceUrl, setSourceUrl] = useState("");
  const [author, setAuthor] = useState("");
  const [authorUrl, setAuthorUrl] = useState("");
  const [pageUrl, setPageUrl] = useState("");
  const [license, setLicense] = useState("");

  const [confirmMode, setConfirmMode] = useState<"remove" | "purge" | null>(null);
  const [deleting, setDeleting] = useState(false);

  const applyAsset = (a: AssetMeta) => {
    setAsset(a);
    setName(a.name);
    setNote(a.note ?? "");
    setFolderId(a.folderId != null ? String(a.folderId) : "0");
    setTagsText((a.tags ?? []).join("，"));
    setFavorite(!!a.favorite);
    setRating(a.rating ?? 0);
    setProjectIds(a.projectIds ?? []);
    setSource(a.source ?? "");
    setSourceUrl(a.sourceUrl ?? "");
    setAuthor(a.author ?? "");
    setAuthorUrl(a.authorUrl ?? "");
    setPageUrl(a.pageUrl ?? "");
    setLicense(a.license ?? "");
  };

  useEffect(() => {
    if (!assetId) {
      setAsset(null);
      setOriginalUrl(null);
      setPalette([]);
      setConfirmMode(null);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setError(null);
    setPreviewError(null);
    setOriginalUrl(null);
    setAsset(null);
    void (async () => {
      try {
        const a = await al<AssetMeta>("asset.get", { id: assetId });
        if (cancelled) return;
        applyAsset(a);
        try {
          const orig = await al<{ dataUrl: string }>("asset.original", { id: assetId }, 30000);
          if (!cancelled) setOriginalUrl(orig.dataUrl);
        } catch (e) {
          if (!cancelled) setPreviewError(errText(e));
        }
      } catch (e) {
        if (!cancelled) setError(errText(e));
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [assetId]);

  // 原图加载后提取一组主色，供“发给取色器”使用
  useEffect(() => {
    if (!originalUrl) {
      setPalette([]);
      return;
    }
    let cancelled = false;
    setPaletteLoading(true);
    void extractPalette(originalUrl, 5)
      .then((list) => {
        if (!cancelled) setPalette(list);
      })
      .catch(() => {
        if (!cancelled) setPalette([]);
      })
      .finally(() => {
        if (!cancelled) setPaletteLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [originalUrl]);

  const sendColor = async (hex: string) => {
    if (!asset || sendingColor) return;
    setSendingColor(hex);
    try {
      const res = await sendColorToPicker(hex, `${asset.name} · 主色`);
      if (res.ok) {
        onNotify(`已把 ${hex} 发给取色器`);
      } else {
        onNotify(res.message?.trim() || "取色器未响应：请确认取色器功能已安装并启用", true);
      }
    } catch (e) {
      onNotify(`发送到取色器失败：${errText(e)}`, true);
    } finally {
      setSendingColor(null);
    }
  };

  const folderOptions = useMemo(() => flattenFolders(taxonomy.folders), [taxonomy.folders]);
  const tags = useMemo(() => parseTags(tagsText), [tagsText]);

  const addTag = (t: string) => {
    if (tags.some((x) => x.toLowerCase() === t.toLowerCase())) return;
    setTagsText(tags.length ? `${tagsText}，${t}` : t);
  };

  const save = async () => {
    if (!asset || saving) return;
    if (!name.trim()) {
      setError("素材名称不能为空");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const updated = await al<AssetMeta>("asset.update", {
        id: asset.id,
        patch: {
          name: name.trim(),
          note: note.trim(),
          folderId: folderId === "0" ? 0 : Number(folderId),
          tags,
          projectIds,
          favorite,
          rating,
          source: source.trim(),
          sourceUrl: sourceUrl.trim(),
          author: author.trim(),
          authorUrl: authorUrl.trim(),
          pageUrl: pageUrl.trim(),
          license: license.trim(),
        },
      });
      applyAsset(updated);
      onSaved(updated);
      onNotify("素材信息已保存");
    } catch (e) {
      setError(errText(e));
    } finally {
      setSaving(false);
    }
  };

  const doDelete = async () => {
    if (!asset || !confirmMode || deleting) return;
    setDeleting(true);
    try {
      const res = await al<{ removed: number; deletedFiles: number }>("asset.remove", {
        ids: [asset.id],
        deleteFiles: confirmMode === "purge",
      });
      onDeleted({ mode: confirmMode, removed: res.removed ?? 0, deletedFiles: res.deletedFiles ?? 0 });
      setConfirmMode(null);
      onClose();
    } catch (e) {
      onNotify(`删除失败：${errText(e)}`, true);
      setConfirmMode(null);
    } finally {
      setDeleting(false);
    }
  };

  const addToBoard = async () => {
    if (!asset || adding) return;
    setAdding(true);
    try {
      await onAddToBoard(asset);
    } finally {
      setAdding(false);
    }
  };

  const openLink = (url: string) => {
    const u = (url ?? "").trim();
    if (!/^https?:\/\//i.test(u)) {
      onNotify("只有 http / https 链接可以打开", true);
      return;
    }
    void api.openUrl(u).catch((e) => onNotify(`打开链接失败：${errText(e)}`, true));
  };

  const importedLabel =
    asset?.importedFrom === "reference-board"
      ? "参考画布"
      : asset?.importedFrom === "local-import"
        ? "本地文件"
        : asset?.importedFrom === "local-drop"
          ? "拖拽 / 粘贴"
          : (asset?.importedFrom ?? "");

  return (
    <>
      <Modal
        open={!!assetId}
        title={asset ? asset.name : loading ? "正在读取素材…" : "素材详情"}
        onClose={() => {
          if (!saving && !deleting) onClose();
        }}
        width={900}
        footer={
          asset ? (
            <div className="flex w-full flex-wrap items-center gap-2">
              <Button variant="ghost" size="sm" disabled={deleting || saving} onClick={() => setConfirmMode("remove")} className="gap-1.5 text-muted">
                <FolderMinus className="h-3.5 w-3.5" />
                从素材库移除
              </Button>
              <Button variant="ghost" size="sm" disabled={deleting || saving} onClick={() => setConfirmMode("purge")} className="gap-1.5 text-danger hover:bg-danger-soft">
                <Trash2 className="h-3.5 w-3.5" />
                彻底删除本地文件
              </Button>
              <div className="min-w-0 flex-1" />
              <Button variant="secondary" size="sm" loading={adding} disabled={saving} onClick={() => void addToBoard()} icon={<Send className="h-3.5 w-3.5" />}>
                在参考画布中打开
              </Button>
              <Button
                variant="secondary"
                size="sm"
                loading={!!sendingColor && sendingColor === palette[0]}
                disabled={saving || palette.length === 0 || !!sendingColor}
                onClick={() => {
                  const hex = palette[0];
                  if (hex) void sendColor(hex);
                }}
                icon={<Pipette className="h-3.5 w-3.5" />}
              >
                取主色到取色器
              </Button>
              <Button variant="primary" size="sm" loading={saving} disabled={deleting} onClick={() => void save()}>
                保存修改
              </Button>
            </div>
          ) : undefined
        }
      >
        <div className="max-h-[72vh] overflow-y-auto pr-1">
          {error && <div className="mb-3 rounded-lg border border-danger/40 bg-danger-soft px-3 py-2 text-[12.5px] text-danger">{error}</div>}
          {loading && !asset && (
            <div className="flex items-center justify-center gap-2 py-20 text-[13px] text-muted">
              <Loader2 className="h-4 w-4 animate-spin" /> 正在读取素材…
            </div>
          )}
          {!loading && !asset && !error && <div className="py-16 text-center text-[13px] text-muted">素材不存在或已被删除</div>}
          {asset && (
            <div className="grid grid-cols-1 gap-5 lg:grid-cols-[minmax(0,1.1fr)_minmax(300px,0.9fr)]">
              {/* 左：大图预览 */}
              <div className="min-w-0">
                <div
                  className="flex min-h-[260px] max-h-[58vh] items-center justify-center overflow-hidden rounded-[12px] border border-border"
                  style={{
                    backgroundColor: "var(--surface-secondary)",
                    backgroundImage:
                      "linear-gradient(45deg, color-mix(in srgb, var(--muted) 10%, transparent) 25%, transparent 25%, transparent 75%, color-mix(in srgb, var(--muted) 10%, transparent) 75%), linear-gradient(45deg, color-mix(in srgb, var(--muted) 10%, transparent) 25%, transparent 25%, transparent 75%, color-mix(in srgb, var(--muted) 10%, transparent) 75%)",
                    backgroundSize: "18px 18px",
                    backgroundPosition: "0 0, 9px 9px",
                  }}
                >
                  {originalUrl ? (
                    <img
                      src={originalUrl}
                      alt={asset.name}
                      className="max-h-[58vh] max-w-full object-contain"
                      draggable={false}
                    />
                  ) : previewError ? (
                    <div className="flex flex-col items-center gap-2 p-6 text-center text-[12.5px] text-muted">
                      <ImageOff className="h-8 w-8" />
                      {previewError}
                    </div>
                  ) : (
                    <div className="flex items-center gap-2 p-6 text-[12.5px] text-muted">
                      <Loader2 className="h-4 w-4 animate-spin" /> 正在加载原图…
                    </div>
                  )}
                </div>
                <div className="mt-3 rounded-[10px] border border-border bg-surface-secondary px-3 py-2.5">
                  <div className="mb-2 flex items-center gap-1.5 text-[12px] text-muted">
                    <Pipette className="h-3.5 w-3.5" />
                    <span>主色（点击色块发给取色器）</span>
                    {paletteLoading && <Loader2 className="h-3 w-3 animate-spin" />}
                  </div>
                  {palette.length > 0 ? (
                    <div className="flex flex-wrap items-center gap-2">
                      {palette.map((hex) => (
                        <button
                          key={hex}
                          type="button"
                          title={`发给取色器 ${hex}`}
                          aria-label={`发给取色器 ${hex}`}
                          disabled={!!sendingColor}
                          onClick={() => void sendColor(hex)}
                          className="group flex items-center gap-1.5 rounded-full border border-border bg-surface px-1.5 py-1 pr-2.5 text-[12px] text-foreground transition hover:border-accent disabled:opacity-60"
                        >
                          <span
                            className="h-5 w-5 rounded-full border border-black/10 shadow-inner"
                            style={{ backgroundColor: hex }}
                          />
                          <span className="font-mono">{hex}</span>
                          {sendingColor === hex && <Loader2 className="h-3 w-3 animate-spin" />}
                        </button>
                      ))}
                    </div>
                  ) : (
                    <div className="text-[12px] text-muted">
                      {paletteLoading ? "正在提取主色…" : "这张图片暂未提取到主色（可能透明度较高或只有黑白）"}
                    </div>
                  )}
                </div>
                <div className="mt-2 flex flex-wrap gap-x-3 gap-y-1 text-[12px] text-muted">
                  <span>{asset.width && asset.height ? `${asset.width} × ${asset.height}` : "尺寸未知"}</span>
                  <span>{asset.mime.replace("image/", "").toUpperCase()}</span>
                  <span>{formatBytes(asset.bytes)}</span>
                  <span>{folderPath(taxonomy.folders, asset.folderId)}</span>
                  <span>{formatTime(asset.createdAt)}</span>
                  <span>{importedLabel}</span>
                </div>
                {(asset.author || asset.source || asset.pageUrl || asset.sourceUrl) && (
                  <div className="mt-3 space-y-1 rounded-[10px] border border-border bg-surface-secondary px-3 py-2 text-[12.5px]">
                    {asset.author && <div className="text-foreground">作者：{asset.author}</div>}
                    {asset.source && <div className="text-muted">来源：{asset.source}</div>}
                    {(asset.pageUrl || asset.sourceUrl) && (
                      <button
                        type="button"
                        onClick={() => openLink(asset.pageUrl || asset.sourceUrl)}
                        className="inline-flex max-w-full items-center gap-1 text-accent hover:underline"
                      >
                        <ExternalLink className="h-3.5 w-3.5 shrink-0" />
                        <span className="truncate">{asset.pageUrl || asset.sourceUrl}</span>
                      </button>
                    )}
                    {asset.authorUrl && (
                      <button
                        type="button"
                        onClick={() => openLink(asset.authorUrl)}
                        className="inline-flex max-w-full items-center gap-1 text-accent hover:underline"
                      >
                        <ExternalLink className="h-3.5 w-3.5 shrink-0" />
                        <span className="truncate">作者主页：{asset.authorUrl}</span>
                      </button>
                    )}
                    {asset.license && <div className="text-muted">许可：{asset.license}</div>}
                  </div>
                )}
              </div>

              {/* 右：编辑表单 */}
              <div className="min-w-0 space-y-3.5 text-[13px]">
                <label className="block">
                  <div className="mb-1 text-[12px] font-medium text-muted">名称</div>
                  <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="素材名称" />
                </label>

                <div className="flex items-center gap-4">
                  <button
                    type="button"
                    onClick={() => setFavorite((v) => !v)}
                    className={
                      "inline-flex h-9 items-center gap-1.5 rounded-[10px] border px-3 text-[13px] transition-colors " +
                      (favorite ? "border-accent/60 bg-accent-soft text-accent" : "border-border text-muted hover:text-foreground")
                    }
                  >
                    <Heart className={"h-4 w-4 " + (favorite ? "fill-current" : "")} />
                    {favorite ? "已收藏" : "收藏"}
                  </button>
                  <div className="flex items-center gap-0.5" title="1～5 星评分">
                    {RATINGS.map((n) => (
                      <button
                        key={n}
                        type="button"
                        aria-label={`${n} 星`}
                        onClick={() => setRating(rating === n ? 0 : n)}
                        className="rounded p-1 text-amber-400 transition-transform hover:scale-110"
                      >
                        <Star className={"h-4 w-4 " + (n <= rating ? "fill-current" : "opacity-35")} />
                      </button>
                    ))}
                    {rating > 0 && (
                      <button type="button" onClick={() => setRating(0)} className="ml-1 text-[11.5px] text-muted hover:text-foreground">
                        清除
                      </button>
                    )}
                  </div>
                </div>

                <label className="block">
                  <div className="mb-1 text-[12px] font-medium text-muted">分类</div>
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

                <div>
                  <div className="mb-1 text-[12px] font-medium text-muted">标签</div>
                  <Input value={tagsText} onChange={(e) => setTagsText(e.target.value)} placeholder="用逗号或顿号分隔多个标签" />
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
                  {taxonomy.tags.filter((t) => !tags.some((x) => x.toLowerCase() === t.name.toLowerCase())).length > 0 && (
                    <div className="mt-2 flex flex-wrap gap-1.5">
                      {taxonomy.tags
                        .filter((t) => !tags.some((x) => x.toLowerCase() === t.name.toLowerCase()))
                        .slice(0, 16)
                        .map((t) => (
                          <button
                            key={t.id}
                            type="button"
                            onClick={() => addTag(t.name)}
                            className="rounded-full border border-border px-2 py-0.5 text-[11.5px] text-muted hover:border-accent hover:text-accent"
                          >
                            + {t.name}
                          </button>
                        ))}
                    </div>
                  )}
                </div>

                <label className="block">
                  <div className="mb-1 text-[12px] font-medium text-muted">备注</div>
                  <textarea
                    value={note}
                    onChange={(e) => setNote(e.target.value)}
                    rows={3}
                    placeholder="记录用途、参考点、配色思路…"
                    className="focus-ring w-full resize-y rounded-[10px] border border-border bg-field px-2.5 py-2 text-[13px] text-foreground outline-none placeholder:text-muted"
                  />
                </label>

                <div>
                  <div className="mb-1.5 text-[12px] font-medium text-muted">设计项目集合</div>
                  {taxonomy.projects.length === 0 ? (
                    <div className="text-[12px] text-muted">还没有项目，可在左侧栏「设计项目」新建。</div>
                  ) : (
                    <div className="flex flex-wrap gap-1.5">
                      {taxonomy.projects.map((p) => {
                        const on = projectIds.includes(p.id);
                        return (
                          <button
                            key={p.id}
                            type="button"
                            onClick={() =>
                              setProjectIds((cur) => (on ? cur.filter((id) => id !== p.id) : [...cur, p.id]))
                            }
                            className={
                              "inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[12px] transition-colors " +
                              (on
                                ? "border-accent/60 bg-accent-soft text-accent"
                                : "border-border text-muted hover:border-accent/60 hover:text-foreground")
                            }
                          >
                            {on ? <X className="h-3 w-3" /> : <Plus className="h-3 w-3" />}
                            {p.name}
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>

                <div className="rounded-[10px] border border-border p-3">
                  <div className="mb-2 text-[12px] font-semibold text-muted">来源与版权信息</div>
                  <div className="grid grid-cols-2 gap-2.5">
                    <label className="block">
                      <div className="mb-1 text-[11.5px] text-muted">来源 / 网站</div>
                      <Input value={source} onChange={(e) => setSource(e.target.value)} placeholder="Pixiv" />
                    </label>
                    <label className="block">
                      <div className="mb-1 text-[11.5px] text-muted">作者</div>
                      <Input value={author} onChange={(e) => setAuthor(e.target.value)} placeholder="原作者" />
                    </label>
                    <label className="block">
                      <div className="mb-1 text-[11.5px] text-muted">作品页 / 来源链接</div>
                      <Input value={pageUrl} onChange={(e) => setPageUrl(e.target.value)} placeholder="https://..." />
                    </label>
                    <label className="block">
                      <div className="mb-1 text-[11.5px] text-muted">作者主页</div>
                      <Input value={authorUrl} onChange={(e) => setAuthorUrl(e.target.value)} placeholder="https://..." />
                    </label>
                    <label className="block">
                      <div className="mb-1 text-[11.5px] text-muted">其他来源链接</div>
                      <Input value={sourceUrl} onChange={(e) => setSourceUrl(e.target.value)} placeholder="https://..." />
                    </label>
                    <label className="block">
                      <div className="mb-1 text-[11.5px] text-muted">许可 / 版权说明</div>
                      <Input value={license} onChange={(e) => setLicense(e.target.value)} placeholder="仅个人练习参考" />
                    </label>
                  </div>
                </div>
              </div>
            </div>
          )}
        </div>
      </Modal>

      <ConfirmDialog
        open={!!confirmMode}
        title={confirmMode === "purge" ? "彻底删除本地文件？" : "从素材库移除？"}
        message={
          confirmMode === "purge" ? (
            <>
              将同时删除素材库里的<b className="text-foreground">索引记录、缩略图和托管的原图文件</b>，不可恢复。
              <br />
              不会影响你最初导入前的外部源文件；如素材是从参考画布或网页保存的，画布与网页副本也不受影响。
            </>
          ) : (
            <>
              只从素材库的浏览列表里移除，<b className="text-foreground">原图文件仍保留在本地素材库的 originals 目录</b>；之后重新导入同一张图会恢复为同一个素材。
            </>
          )
        }
        confirmLabel={confirmMode === "purge" ? "彻底删除" : "从素材库移除"}
        danger={confirmMode === "purge"}
        loading={deleting}
        onConfirm={() => void doDelete()}
        onCancel={() => setConfirmMode(null)}
      />
    </>
  );
}