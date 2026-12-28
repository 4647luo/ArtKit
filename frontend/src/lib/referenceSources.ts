/** 参考图 / 参考画布共用的来源展示信息（纯展示，不含网络请求）。 */

export interface ReferenceSourceSettings {
  sources?: Array<{
    id: string;
    name: string;
    needsProxy?: boolean;
    externalUrl?: string;
    url?: string;
  }>;
}

export interface SearchSourceMeta {
  id: string;
  label: string;
  color: string;
  needsProxy?: boolean;
  externalUrl?: string;
}

const BUILTIN_META: Record<string, { label: string; color: string; note: string }> = {
  huaban: { label: "花瓣网", color: "#E8362D", note: "国内设计、插画与绘画灵感图库" },
  pinterest: { label: "Pinterest", color: "#E60023", note: "全球灵感图库" },
  pixiv: { label: "Pixiv", color: "#0096FA", note: "日本插画与二次元创作社区，适合找画风、角色与构图参考" },
};

export const BUILTIN_SEARCH_SOURCES: SearchSourceMeta[] = [
  { id: "huaban", label: "花瓣网", color: "#E8362D", externalUrl: "https://huaban.com/search?q={query}" },
  { id: "pinterest", label: "Pinterest", color: "#E60023", needsProxy: true, externalUrl: "https://www.pinterest.com/search/pins/?q={query}" },
  { id: "pixiv", label: "Pixiv", color: "#0096FA", externalUrl: "https://www.pixiv.net/tags/{query}/artworks" },
];

/** 来源展示信息：内置来源使用固定品牌色，自定义来源使用统一的中性色，名称取设置里的名称。 */
export function searchSourceMeta(id: string, settings?: ReferenceSourceSettings | null): SearchSourceMeta {
  const fromSettings = settings?.sources?.find((s) => s.id === id);
  const builtin = BUILTIN_META[id];
  if (builtin) {
    return {
      id,
      label: fromSettings?.name || builtin.label,
      color: builtin.color,
      needsProxy: id === "pinterest" || !!fromSettings?.needsProxy,
      externalUrl: fromSettings?.externalUrl || BUILTIN_SEARCH_SOURCES.find((s) => s.id === id)?.externalUrl,
    };
  }
  if (fromSettings) {
    return {
      id,
      label: fromSettings.name || "自定义网站",
      color: "#6366F1",
      needsProxy: !!fromSettings.needsProxy,
      externalUrl: fromSettings.externalUrl || fromSettings.url,
    };
  }
  if (id.startsWith("custom:")) {
    return { id, label: "自定义网站", color: "#6366F1" };
  }
  return { id, label: id || "搜索", color: "#6B7280" };
}