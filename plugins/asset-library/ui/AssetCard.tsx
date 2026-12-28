// 素材卡片：懒加载缩略图、选择框、收藏 / 评分标记；支持网格与瀑布流两种布局。
import { memo, useEffect, useRef } from "react";
import { Check, Heart, ImageOff, Loader2, Star } from "lucide-react";
import type { AssetMeta } from "./al";

export const AssetCard = memo(function AssetCard({
  asset,
  thumb,
  selected,
  masonry,
  folderLabel,
  onVisible,
  onOpen,
  onToggle,
}: {
  asset: AssetMeta;
  /** undefined = 尚未加载；"" = 加载失败；其他为 data URL。 */
  thumb: string | undefined;
  selected: boolean;
  masonry: boolean;
  folderLabel: string;
  onVisible: (id: string) => void;
  onOpen: (id: string) => void;
  onToggle: (id: string, range?: boolean) => void;
}) {
  const ref = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (thumb !== undefined) return;
    const el = ref.current;
    if (!el) return;
    if (typeof IntersectionObserver === "undefined") {
      onVisible(asset.id);
      return;
    }
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          onVisible(asset.id);
          io.disconnect();
        }
      },
      { rootMargin: "360px 0px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [asset.id, thumb, onVisible]);

  const ratio =
    asset.width > 0 && asset.height > 0
      ? `${asset.width} / ${asset.height}`
      : "4 / 3";

  return (
    <div
      ref={ref}
      data-asset-id={asset.id}
      className={
        "group relative overflow-hidden rounded-[12px] border bg-surface transition-all duration-150 " +
        (masonry ? "mb-3 break-inside-avoid " : "") +
        (selected
          ? "border-accent ring-2 ring-accent/30"
          : "border-border hover:-translate-y-0.5 hover:border-accent/50 hover:shadow-[0_8px_24px_-14px_rgba(0,0,0,0.45)]")
      }
    >
      {/* 缩略图 / 原图（SVG） */}
      <button
        type="button"
        onClick={() => onOpen(asset.id)}
        className="relative block w-full cursor-zoom-in overflow-hidden bg-surface-secondary text-left"
        style={masonry ? { aspectRatio: ratio } : undefined}
        title={`${asset.name}${asset.width && asset.height ? ` · ${asset.width}×${asset.height}` : ""}`}
      >
        {thumb === undefined && (
          <div className={"flex w-full items-center justify-center text-muted " + (masonry ? "absolute inset-0" : "h-40")}>
            <Loader2 className="h-4 w-4 animate-spin opacity-60" />
          </div>
        )}
        {thumb === "" && (
          <div className={"flex w-full flex-col items-center justify-center gap-1.5 text-muted " + (masonry ? "absolute inset-0" : "h-40")}>
            <ImageOff className="h-6 w-6 opacity-60" />
            <span className="text-[11px]">缩略图不可用</span>
          </div>
        )}
        {thumb ? (
          <img
            src={thumb}
            alt={asset.name}
            loading="lazy"
            draggable={false}
            className={
              masonry
                ? "block h-full w-full object-cover"
                : "block h-40 w-full object-cover transition-transform duration-200 group-hover:scale-[1.025]"
            }
          />
        ) : null}

        {asset.favorite && (
          <span className="absolute right-2 top-2 flex h-6 w-6 items-center justify-center rounded-full bg-black/45 text-rose-400 backdrop-blur-sm">
            <Heart className="h-3.5 w-3.5 fill-current" />
          </span>
        )}
        {asset.rating > 0 && (
          <span className="absolute bottom-2 right-2 inline-flex items-center gap-0.5 rounded-full bg-black/50 px-1.5 py-0.5 text-[10.5px] font-medium text-amber-300 backdrop-blur-sm">
            <Star className="h-3 w-3 fill-current" />
            {asset.rating}
          </span>
        )}
      </button>

      {/* 选择框 */}
      <button
        type="button"
        aria-label={selected ? `取消选择 ${asset.name}` : `选择 ${asset.name}`}
        title={selected ? "取消选择" : "选择（用于批量操作）"}
        onClick={(e) => {
          e.stopPropagation();
          onToggle(asset.id, e.shiftKey);
        }}
        className={
          "absolute left-2 top-2 z-10 flex h-[22px] w-[22px] items-center justify-center rounded-[7px] border backdrop-blur-sm transition-all " +
          (selected
            ? "border-accent bg-accent text-white shadow-sm opacity-100"
            : "border-white/70 bg-black/40 text-transparent opacity-75 hover:border-white hover:text-white hover:opacity-100 group-hover:opacity-100")
        }
      >
        <Check className="h-3.5 w-3.5" strokeWidth={3} />
      </button>

      {/* 底部信息 */}
      <div className="px-2.5 py-2">
        <div className="flex items-center gap-1.5">
          <div className="min-w-0 flex-1 truncate text-[12.5px] font-medium text-foreground" title={asset.name}>
            {asset.name}
          </div>
          <span className="shrink-0 text-[10.5px] text-muted" title={`分类：${folderLabel}`}>
            {folderLabel.length > 7 ? `${folderLabel.slice(-7)}` : folderLabel}
          </span>
        </div>
        {asset.tags.length > 0 && (
          <div className="mt-1 flex flex-wrap gap-1 overflow-hidden" style={{ maxHeight: 20 }}>
            {asset.tags.slice(0, 3).map((t) => (
              <span key={t} className="whitespace-nowrap rounded bg-surface-secondary px-1.5 py-[1px] text-[10.5px] text-muted">
                #{t}
              </span>
            ))}
            {asset.tags.length > 3 && (
              <span className="text-[10.5px] leading-[18px] text-muted">+{asset.tags.length - 3}</span>
            )}
          </div>
        )}
      </div>
    </div>
  );
});