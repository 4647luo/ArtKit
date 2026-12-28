// 查图 · 浏览器式搜索首页（主界面「找参考」和快捷搜索弹窗共用）：
// 一个搜索框 + 花瓣网 / Pinterest / 自定义网站来源；
// 结果以轻量瀑布流展示，点击看大图，可一键加入参考图画布或打开单图悬浮窗。
// 来源失败时展示真实原因与「在网页中搜索」外链，不伪造任何结果。

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { LogicalSize } from "@tauri-apps/api/dpi";
import {
  Check,
  ExternalLink,
  Globe,
  ImageOff,
  Languages,
  Loader2,
  PictureInPicture2,
  Plus,
  RotateCcw,
  Search,
  Settings2,
  Sparkles,
  Trash2,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { Button, Input, Modal } from "@heroui/react";
import { BUILTIN_SEARCH_SOURCES, Switch, errText, openExternal, searchSourceMeta } from "@/plugin-sdk";
import { addSearchItemToBoard, openSingleImageWindow } from "@plugin/reference-board";
import {
  fillSearchTemplate,
  rb,
  type CustomSource,
  type SearchError,
  type SearchItem,
  type SearchResponse,
  type SearchSettings,
} from "./searchApi";

const QUICK_WORDS = ["角色设计", "场景概念", "龙", "配色参考", "动态姿势", "机械结构"];

const FALLBACK_SETTINGS: SearchSettings = {
  enabled: { huaban: true, pinterest: true, pixiv: true },
  sources: [
    { id: "huaban", name: "花瓣网", kind: "builtin", enabled: true, externalUrl: "https://huaban.com/search?q={query}" },
    { id: "pinterest", name: "Pinterest", kind: "builtin", enabled: true, externalUrl: "https://www.pinterest.com/search/pins/?q={query}" },
    { id: "pixiv", name: "Pixiv", kind: "builtin", enabled: true, externalUrl: "https://www.pixiv.net/tags/{query}/artworks" },
  ],
  custom: [],
  externalUrls: {
    huaban: "https://huaban.com/search?q={query}",
    pinterest: "https://www.pinterest.com/search/pins/?q={query}",
    pixiv: "https://www.pixiv.net/tags/{query}/artworks",
  },
  pageSize: 20,
  filterAi: true,
  recommend: true,
};

/** 结果网格直接显示原图（优先 previewUrl，其次 addUrl，最后 thumbUrl），不再请求缩略图。 */
const displayImageUrl = (it: { previewUrl?: string; addUrl?: string; thumbUrl?: string }) =>
  it.previewUrl || it.addUrl || it.thumbUrl || "";

/** 花瓣 / Pinterest 的 CDN 允许被 WebView 直接加载：浏览器原生并发 + 缓存，速度最快；失败再走插件代理兜底。 */
const directImageUrl = (it: { source: string; previewUrl?: string; addUrl?: string; thumbUrl?: string }) =>
  it.source === "huaban" || it.source === "pinterest" ? displayImageUrl(it) : "";
/** 结果网格直连 CDN 的小尺寸缩略图（花瓣 236 / Pinterest 474），比直接拉原图快很多；看大图和加入画布仍用原图。 */
const gridDirectImageUrl = (it: { source: string; previewUrl?: string; addUrl?: string; thumbUrl?: string }) =>
  it.source === "huaban" || it.source === "pinterest" ? it.thumbUrl || displayImageUrl(it) : "";

/** 大图进程内缓存（LRU）：key = `${source}|${url}`；空字符串表示加载失败，避免反复重试。 */
const thumbCache = new Map<string, string>();
let thumbCacheBytes = 0;
const THUMB_CACHE_MAX_ENTRIES = 240;
/** 实际 JS 堆预算：base64 dataURL 每个 UTF-16 码元占 2 字节，因此按 value.length * 2 计量（48 MB 约 2400 万字符）。 */
const THUMB_CACHE_MAX_BYTES = 48 * 1024 * 1024;
const thumbStringBytes = (value: string): number => value.length * 2;
function cacheThumb(key: string, value: string): void {
  const old = thumbCache.get(key);
  if (old !== undefined) {
    thumbCacheBytes -= thumbStringBytes(old);
    thumbCache.delete(key);
  }
  thumbCache.set(key, value);
  thumbCacheBytes += thumbStringBytes(value);
  while (thumbCache.size > THUMB_CACHE_MAX_ENTRIES || thumbCacheBytes > THUMB_CACHE_MAX_BYTES) {
    const first = thumbCache.keys().next().value as string | undefined;
    if (first === undefined) break;
    const oldVal = thumbCache.get(first) || "";
    thumbCache.delete(first);
    thumbCacheBytes -= thumbStringBytes(oldVal);
  }
}
const thumbKey = (it: { source: string; previewUrl?: string; addUrl?: string; thumbUrl?: string }) =>
  `${it.source}|${displayImageUrl(it)}`;
function absorbThumbResults(batch: SearchItem[], got: string[]): Record<string, string> {
  const next: Record<string, string> = {};
  batch.forEach((it, i) => {
    const key = thumbKey(it);
    const data = got[i] || thumbCache.get(key) || "";
    if (data) {
      cacheThumb(key, data);
      next[key] = data;
    } else {
      cacheThumb(key, "");
    }
  });
  return next;
}
// 一次提交当前所有待加载的图片（插件端多线程并发 + 每张成功立即通过 search.thumb 事件回传）。
const THUMB_BATCH_SIZE = 160;
const WATT_TOOLKIT_STORE_URL = "https://apps.microsoft.com/search?query=Watt%20Toolkit";

type TranslateMode = "off" | "en" | "ja";
const TRANSLATE_LABEL: Record<TranslateMode, string> = { off: "原词", en: "译英", ja: "译日" };

function dedupe(list: SearchItem[]): SearchItem[] {
  const seen = new Set<string>();
  const out: SearchItem[] = [];
  for (const it of list) {
    if (seen.has(it.id)) continue;
    seen.add(it.id);
    out.push(it);
  }
  return out;
}

interface SearchBrowserProps {
  /** main：主窗口工具页；popup：快捷搜索弹窗。 */
  variant?: "main" | "popup";
  onOpenBoard?: () => void;
}

export function SearchBrowser({ variant = "main", onOpenBoard }: SearchBrowserProps) {
  const [settings, setSettings] = useState<SearchSettings>(FALLBACK_SETTINGS);
  const [input, setInput] = useState("");
  const [submitted, setSubmitted] = useState("");
  const [items, setItems] = useState<SearchItem[]>([]);
  const [errors, setErrors] = useState<SearchError[]>([]);
  const [filtered, setFiltered] = useState<{ ai: number }>({ ai: 0 });
  const [page, setPage] = useState(1);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [recommending, setRecommending] = useState(false);
  const [recommended, setRecommended] = useState(false);
  const [preview, setPreview] = useState<SearchItem | null>(null);
  const [addingId, setAddingId] = useState<string | null>(null);
  const [floatId, setFloatId] = useState<string | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [translateTo, setTranslateTo] = useState<TranslateMode>("off");
  const [translating, setTranslating] = useState(false);
  const [translatedFrom, setTranslatedFrom] = useState<{ source: string; to: "en" | "ja"; text: string } | null>(null);
  const [thumbs, setThumbs] = useState<Record<string, string>>({});
  const [directFailed, setDirectFailed] = useState<Record<string, true>>({});
  const [thumbTick, setThumbTick] = useState(0);
  const thumbBusyRef = useRef(false);
  const thumbJobSeqRef = useRef(0);
  const thumbJobRef = useRef<{ id: string; batch: SearchItem[]; timer: number } | null>(null);
  const seqRef = useRef(0);
  const activeRequestIdRef = useRef("");
  const doneWaitersRef = useRef(new Map<string, { resolve: (res: SearchResponse) => void; timer: number }>());
  const inputRef = useRef<HTMLInputElement | null>(null);
  const resultsRef = useRef<HTMLDivElement | null>(null);
  const [colCount, setColCount] = useState(4);
  const lastPrefetchAtRef = useRef(0);
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  const moreLockRef = useRef(false);
  const noticeTimer = useRef<number | null>(null);
  const settingsRef = useRef(settings);
  settingsRef.current = settings;

  const showNotice = useCallback((text: string) => {
    setNotice(text);
    if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => setNotice(null), 3800);
  }, []);

  useEffect(() => {
    return () => {
      if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
      const job = thumbJobRef.current;
      if (job) window.clearTimeout(job.timer);
      thumbJobRef.current = null;
      void rb("search.thumbs.cancel").catch(() => undefined);
    };
  }, []);

  const cancelThumbJob = useCallback(() => {
    const job = thumbJobRef.current;
    if (job) window.clearTimeout(job.timer);
    thumbJobRef.current = null;
    thumbBusyRef.current = false;
    void rb("search.thumbs.cancel").catch(() => undefined);
  }, []);

  // 初始读取来源设置；失败时退回默认设置，不阻断搜索。
  useEffect(() => {
    let cancelled = false;
    void rb<SearchSettings>("search.settings")
      .then((s) => {
        if (cancelled || !s || !Array.isArray(s.sources)) return;
        setSettings(s);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  // 按结果区实际宽度决定固定列数：窗口变化时只重排列数，平时每列等宽、追加新图不会重排已有图片。
  useEffect(() => {
    const root = resultsRef.current;
    if (!root) return;
    const update = () => {
      const w = root.clientWidth;
      // 按约 210px 最小列宽动态增加列数：窗口放大/最大化时增加列数，而不是把图片拉大铺满左右。
      const minCol = variant === "popup" ? 132 : 210;
      const cols = Math.floor((w + 8) / (minCol + 8));
      setColCount(Math.max(variant === "popup" ? 3 : 2, Math.min(12, cols)));
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(root);
    return () => ro.disconnect();
  }, [variant]);

  // 弹窗打开时自动聚焦搜索框；Ctrl+L / Ctrl+K / "/" 快捷聚焦搜索框。
  useEffect(() => {
    if (variant === "popup") {
      const t = window.setTimeout(() => inputRef.current?.focus(), 80);
      return () => window.clearTimeout(t);
    }
  }, [variant]);

  // 快捷搜索弹窗：无结果时只占一条搜索栏高度，开始搜索/有结果时再展开，保持窗口尽量小。
  useEffect(() => {
    if (variant !== "popup") return;
    const expanded = submitted.trim().length > 0 || loading || items.length > 0;
    const h = expanded ? 560 : 88;
    const t = window.setTimeout(() => {
      void getCurrentWindow().setSize(new LogicalSize(660, h)).catch(() => undefined);
    }, 40);
    return () => window.clearTimeout(t);
  }, [variant, submitted, loading, items.length]);

  // 首页推荐图片：仅在主界面、未提交搜索且设置开启时加载一次；来源失败不打断搜索。
  useEffect(() => {
    if (variant !== "main") return;
    if (settings.recommend === false) {
      if (!submitted) {
        setItems([]);
        setErrors([]);
        setRecommended(false);
      }
      return;
    }
    if (submitted || recommended || recommending || loading) return;
    let cancelled = false;
    setRecommending(true);
    void rb<SearchResponse>("search.recommend", {}, 20000)
      .then((res) => {
        if (cancelled) return;
        setItems(dedupe(res.items ?? []));
        setFiltered({ ai: res.filtered?.ai ?? 0 });
      })
      .catch(() => {
        if (!cancelled) setItems([]);
      })
      .finally(() => {
        if (!cancelled) {
          setRecommended(true);
          setRecommending(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [variant, settings.recommend, submitted, recommended, recommending, loading]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const typing = !!target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable);
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        inputRef.current?.focus();
        inputRef.current?.select();
      } else if (e.key === "/" && !typing) {
        e.preventDefault();
        inputRef.current?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const runSearch = useCallback(
    async (q: string, nextPage: number, cfg: SearchSettings) => {
      const text = q.trim();
      if (!text) {
        showNotice("请输入要搜索的关键词，例如：角色设计、场景、龙");
        return;
      }
      const sources = (cfg.sources ?? []).filter((s) => s.enabled).map((s) => s.id);
      if (!sources.length) {
        showNotice("请至少开启一个来源，或点「来源设置」添加自定义网站");
        return;
      }
      const seq = ++seqRef.current;
      const requestId = `r${seq}`;
      activeRequestIdRef.current = requestId;
      const first = nextPage <= 1;
      if (first) {
        // 通知后端取消上一轮仍在进行的异步搜索，旧结果不要再推送。
        void rb("search.cancel", {}, 5000).catch(() => undefined);
        cancelThumbJob();
        moreLockRef.current = false;
        setLoading(true);
        setItems([]);
        setThumbs({});
        setDirectFailed({});
        setErrors([]);
        setHasMore(false);
        setPreview(null);
        setSubmitted(text);
        resultsRef.current?.scrollTo({ top: 0 });
      } else {
        if (moreLockRef.current) return;
        moreLockRef.current = true;
        setLoadingMore(true);
      }
      try {
        // 后台线程执行搜索：RPC 立即返回，主循环可同时处理原图代理请求，慢来源不再卡住图片加载。
        const waiter = new Promise<SearchResponse>((resolve) => {
          const timer = window.setTimeout(() => {
            doneWaitersRef.current.delete(requestId);
            resolve({
              query: text,
              items: [],
              errors: [{ source: "all", sourceName: "搜索", message: "搜索超时，请检查网络或稍后重试" }],
              hasMore: false,
              page: nextPage,
              perSource: 0,
            });
          }, 120000);
          doneWaitersRef.current.set(requestId, {
            resolve: (done) => {
              window.clearTimeout(timer);
              resolve(done);
            },
            timer,
          });
        });
        const ack = await rb<{ ok?: boolean; accepted?: boolean }>(
          "search.query.async",
          { query: text, page: nextPage, sources, requestId },
          15000,
        );
        if ((ack as { error?: unknown })?.error) throw ack;
        const res = await waiter;
        if (seq !== seqRef.current) return;
        const incoming = res.items ?? [];
        // 保留来源事件先到先显示的顺序；最终响应只补齐尚未到达的条目，避免完成瞬间整页重排。
        setItems((prev) => dedupe([...prev, ...incoming]));
        setErrors(res.errors ?? []);
        setFiltered({ ai: res.filtered?.ai ?? 0 });
        setHasMore(!!res.hasMore);
        setPage(res.page || nextPage);
        if (first && incoming.length === 0 && (res.errors ?? []).length === 0) showNotice("没有找到相关图片，换个关键词试试");
        if (variant === "popup" && first && incoming.length > 0) showNotice(`找到 ${incoming.length} 张参考图`);
      } catch (e) {
        const waiter = doneWaitersRef.current.get(requestId);
        if (waiter) {
          window.clearTimeout(waiter.timer);
          doneWaitersRef.current.delete(requestId);
        }
        if (seq !== seqRef.current) return;
        setErrors([{ source: "all", sourceName: "搜索", message: errText(e) }]);
        if (first) {
          setItems([]);
          setHasMore(false);
        }
        showNotice(`搜索失败：${errText(e)}`);
      } finally {
        if (!first) moreLockRef.current = false;
        if (seq === seqRef.current) {
          activeRequestIdRef.current = "";
          setLoading(false);
          setLoadingMore(false);
        } else if (!first) {
          setLoadingMore(false);
        }
      }
    },
    [cancelThumbJob, showNotice, variant],
  );

  const submit = useCallback(
    (raw?: string) => {
      const text = (raw ?? input).trim();
      if (!text) {
        showNotice("请输入要搜索的关键词");
        inputRef.current?.focus();
        return;
      }
      if (raw !== undefined) setInput(raw);
      if (translateTo === "off" || translating) {
        if (translating) return;
        setTranslatedFrom(null);
        void runSearch(text, 1, settingsRef.current);
        return;
      }
      const mode = translateTo;
      setTranslating(true);
      void (async () => {
        try {
          const res = await rb<{ text: string }>("search.translate", { query: text, to: mode }, 15000);
          const translated = (res?.text || "").trim();
          if (!translated) throw new Error("翻译结果为空");
          setTranslatedFrom({ source: text, to: mode, text: translated });
          setInput(translated);
          showNotice(`已${mode === "en" ? "译为英语" : "译为日语"}：${translated}`);
          void runSearch(translated, 1, settingsRef.current);
        } catch (e) {
          setTranslatedFrom(null);
          showNotice(`翻译失败，已改用原词搜索：${errText(e)}`);
          void runSearch(text, 1, settingsRef.current);
        } finally {
          setTranslating(false);
        }
      })();
    },
    [input, runSearch, showNotice, translateTo, translating],
  );

  const toggleFilter = useCallback(
    async (key: "filterAi") => {
      const current = settingsRef.current;
      const nextVal = current.filterAi === false;
      const optimistic: SearchSettings = { ...current, [key]: nextVal };
      setSettings(optimistic);
      settingsRef.current = optimistic;
      try {
        const saved = await rb<SearchSettings>("search.settings.set", { [key]: nextVal });
        if (saved && Array.isArray(saved.sources)) {
          setSettings(saved);
          settingsRef.current = saved;
        }
        showNotice(nextVal ? "已开启：减少 AI 生成图片" : "已关闭 AI 图过滤");
        if (submitted) void runSearch(submitted, 1, settingsRef.current);
      } catch (e) {
        setSettings(current);
        settingsRef.current = current;
        showNotice(`保存过滤设置失败：${errText(e)}`);
      }
    },
    [runSearch, showNotice, submitted],
  );

  // 自动无限加载：结果列表底部哨兵进入视口（提前 200px）时静默请求下一页，无需点击按钮。
  // 观察器只随「是否有下一页 / 搜索词」重建，不随 loadingMore / page 重建：
  // 否则每次加载完成后会立刻对仍在视口内的哨兵再次回调，导致连续自动翻页失控。
  const autoStateRef = useRef({ submitted: "", page: 1, hasMore: false, busy: false, settings: settingsRef.current });
  autoStateRef.current = {
    submitted,
    page,
    hasMore,
    busy: loading || loadingMore,
    settings: settingsRef.current,
  };

  useEffect(() => {
    const root = resultsRef.current;
    const target = sentinelRef.current;
    if (!root || !target || !hasMore || !submitted) return;
    const io = new IntersectionObserver(
      (entries) => {
        const s = autoStateRef.current;
        if (entries.some((en) => en.isIntersecting) && s.hasMore && !s.busy && s.submitted && !moreLockRef.current) {
          void runSearch(s.submitted, s.page + 1, s.settings);
        }
      },
      { root, rootMargin: "200px 0px", threshold: 0.01 },
    );
    io.observe(target);
    return () => io.disconnect();
  }, [hasMore, submitted, runSearch]);

  // 提前在剩余 ≤600px 时预取下一页，滚动更顺；每次滚动节流 220ms，加载期间由 moreLockRef 防止重复请求。
  useEffect(() => {
    const root = resultsRef.current;
    if (!root) return;
    const onScroll = () => {
      const s = autoStateRef.current;
      if (!s.submitted || !s.hasMore || s.busy || moreLockRef.current) return;
      const remaining = root.scrollHeight - root.scrollTop - root.clientHeight;
      if (remaining > 600) return;
      const now = performance.now();
      if (now - lastPrefetchAtRef.current < 220) return;
      lastPrefetchAtRef.current = now;
      void runSearch(s.submitted, s.page + 1, s.settings);
    };
    root.addEventListener("scroll", onScroll, { passive: true });
    return () => root.removeEventListener("scroll", onScroll);
  }, [runSearch]);

  // 增量搜索事件：每个来源一完成就回传该来源的结果/错误，界面先渲染先到的来源，
    // 不再等最慢的来源超时；同时对缩略图流式回传（search.thumb）立刻显示图片。
  useEffect(() => {
    let disposed = false;
    const offs: Array<() => void> = [];
    type SourceEvent = {
      requestId?: string;
      page?: number;
      source?: string;
      sourceName?: string;
      items?: SearchItem[];
      hasMore?: boolean;
      error?: SearchError | null;
    };
    void listen<{ pluginId?: string; event?: string; data?: (SourceEvent & { url?: string; dataUrl?: string }) }>(
      "artkit://plugin-event",
      (e) => {
        const p = e.payload;
        if (!p || p.pluginId !== "com.artkit.reference-finder") return;
        const d = p.data;
        if (!d) return;
        if (p.event === "search.thumb") {
          if (!d.dataUrl || !d.source || !d.url) return;
          const job = thumbJobRef.current;
          const reqId = (d as unknown as { requestId?: string }).requestId;
          if (!job || (reqId && reqId !== job.id)) return;
          const key = `${d.source}|${d.url}`;
          const dataUrl: string = d.dataUrl;
          cacheThumb(key, dataUrl);
          setThumbs((prev) => (prev[key] === dataUrl ? prev : { ...prev, [key]: dataUrl }));
          return;
        }
        if (p.event === "search.thumbs.done") {
          const doneThumbs = d as unknown as { requestId?: string; items?: string[] };
          const job = thumbJobRef.current;
          if (!job || doneThumbs.requestId !== job.id) return;
          window.clearTimeout(job.timer);
          thumbJobRef.current = null;
          thumbBusyRef.current = false;
          const next = absorbThumbResults(job.batch, Array.isArray(doneThumbs.items) ? doneThumbs.items : []);
          if (Object.keys(next).length > 0) setThumbs((prev) => ({ ...prev, ...next }));
          setThumbTick((t) => t + 1);
          return;
        }
        if (p.event === "search.done") {
          const done = d as unknown as SearchResponse & { requestId?: string };
          if (!done.requestId) return;
          const waiter = doneWaitersRef.current.get(done.requestId);
          if (waiter) {
            doneWaitersRef.current.delete(done.requestId);
            waiter.resolve(done);
          }
          return;
        }
        if (p.event !== "search.source") return;
        if (!d.requestId || d.requestId !== activeRequestIdRef.current) return;
        const incoming = Array.isArray(d.items) ? d.items : [];
        if (incoming.length > 0) setItems((prev) => dedupe([...prev, ...incoming]));
        if (d.hasMore) setHasMore(true);
        if (d.error && d.error.source) {
          const err = d.error;
          setErrors((prev) => (prev.some((x) => x.source === err.source) ? prev : [...prev, err]));
        }
      },
    ).then((f) => (disposed ? f() : offs.push(f)));
    return () => {
      disposed = true;
      offs.forEach((f) => f());
    };
  }, []);

  // 原图按批提交（一次最多 120 张）：插件端多线程并发下载，成功后立即通过事件回传；主地址失败自动尝试备用地址。
  useEffect(() => {
    if (thumbBusyRef.current || items.length === 0) return;
    const batch: SearchItem[] = [];
    for (const it of items) {
      if (batch.length >= THUMB_BATCH_SIZE) break;
      if (!displayImageUrl(it)) continue;
      const key = thumbKey(it);
      // 可直连的 CDN 由 WebView 自己加载；只有直连失败或必须带 Referer 的来源（Pixiv / 自定义）才走插件代理。
      if (directImageUrl(it) && !directFailed[key]) continue;
      if (thumbCache.has(key)) continue;
      batch.push(it);
    }
    if (batch.length === 0) return;
    thumbBusyRef.current = true;
    const jobId = `th-${Date.now()}-${++thumbJobSeqRef.current}`;
    const timer = window.setTimeout(() => {
      const job = thumbJobRef.current;
      if (!job || job.id !== jobId) return;
      thumbJobRef.current = null;
      thumbBusyRef.current = false;
      for (const it of job.batch) cacheThumb(thumbKey(it), "");
      setThumbTick((t) => t + 1);
    }, 65000);
    thumbJobRef.current = { id: jobId, batch, timer };
    // 插件端在后台线程逐张 emit search.thumb / search.thumbs.done；这里只负责发起与兜底。
    void rb<{ ok?: boolean; accepted?: boolean }>(
      "search.thumbs",
      {
        requestId: jobId,
        items: batch.map((it) => {
          const primary = displayImageUrl(it);
          return {
            source: it.source,
            url: primary,
            alts: Array.from(new Set([it.addUrl, it.previewUrl, it.thumbUrl].filter((u) => u && u !== primary))),
          };
        }),
      },
      15000,
    )
      .then((ack) => {
        if ((ack as { error?: unknown })?.error) throw ack;
      })
      .catch(() => {
        const job = thumbJobRef.current;
        if (!job || job.id !== jobId) return;
        window.clearTimeout(job.timer);
        thumbJobRef.current = null;
        thumbBusyRef.current = false;
        for (const it of job.batch) cacheThumb(thumbKey(it), "");
        setThumbTick((t) => t + 1);
      });
  }, [items, thumbTick, directFailed]);

  const handleAdd = useCallback(
    async (it: SearchItem): Promise<boolean> => {
      if (addingId) return false;
      setAddingId(it.id);
      try {
        await addSearchItemToBoard(it);
        showNotice(`已加入参考画布：${it.title || it.author || it.sourceName}`);
        return true;
      } catch (e) {
        showNotice(`加入画布失败：${errText(e)}`);
        return false;
      } finally {
        setAddingId(null);
      }
    },
    [addingId, showNotice],
  );

  const handleFloat = useCallback(
    async (it: SearchItem) => {
      if (floatId) return;
      setFloatId(it.id);
      try {
        await openSingleImageWindow(it);
        showNotice(`已打开单图浮窗：${it.title || it.sourceName}`);
      } catch (e) {
        showNotice(`打开单图浮窗失败：${errText(e)}`);
      } finally {
        setFloatId(null);
      }
    },
    [floatId, showNotice],
  );

  const noSource = !(settings.sources ?? []).some((s) => s.enabled);
  const focused = loading;
  const popup = variant === "popup";
  const empty = !loading && !recommending && items.length === 0 && errors.length === 0;
  const sourceList = settings.sources ?? FALLBACK_SETTINGS.sources;

  // 固定列瀑布流：按已知宽高（未知给 4:5 稳定占位）预测高度，依次放入当前最短列。
  // 追加下一页时已有条目的列归属保持不变，不会整页重排或上下乱跳。
  const columnsData = useMemo(() => {
    const cols: SearchItem[][] = Array.from({ length: colCount }, () => []);
    const heights = new Array<number>(colCount).fill(0);
    for (const it of items) {
      let target = 0;
      for (let i = 1; i < colCount; i++) if (heights[i] < heights[target]) target = i;
      cols[target].push(it);
      const ratio = it.width > 0 && it.height > 0 ? it.width / it.height : 0.8;
      heights[target] += 1 / ratio + 0.06;
    }
    return cols;
  }, [items, colCount]);

  // 瀑布流固定比例：已知宽高用真实比例，未知尺寸用 4:5 稳定占位，图片加载完成后也不再改高度，避免整页跳动。
  const ratioOf = (it: SearchItem): number => (it.width > 0 && it.height > 0 ? it.width / it.height : 0.8);

  return (
    <div className={popup ? "flex h-full min-h-0 w-full flex-col bg-transparent p-1.5 text-foreground" : "flex h-full min-h-0 w-full flex-col bg-background text-foreground"}>
      {/* 浏览器式搜索区：快捷弹窗只保留一条半透明搜索栏 + 翻译按钮 */}
      <div className={popup ? "shrink-0 rounded-2xl border border-white/25 bg-surface/70 px-2 py-2 shadow-2xl backdrop-blur-2xl" : "shrink-0 border-b border-border bg-surface px-5 pb-3 pt-4"}>
        <div className={popup ? "w-full" : "mx-auto w-full max-w-[900px]"}>
          <form
            className="flex items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              submit();
            }}
          >
            <div className="relative min-w-0 flex-1">
              <Search className="pointer-events-none absolute left-3.5 top-1/2 h-4 w-4 -translate-y-1/2 text-muted" />
              <Input
                ref={inputRef}
                aria-label="搜索参考图"
                variant="secondary"
                value={input}
                onChange={(e) => setInput(e.target.value)}
                placeholder={popup ? "搜索参考图…" : "搜索参考图：角色设计 / 场景 / 龙 / 配色…"}
                spellCheck={false}
                autoComplete="off"
                className={
                  "w-full rounded-full border border-border bg-surface-secondary pl-10 pr-9 text-foreground shadow-none focus-within:border-accent " +
                  (popup ? "h-9 rounded-xl border-white/20 bg-surface/60 pl-9 pr-9 text-[13px]" : "h-11 text-[14px]")
                }
              />
              {input && (
                <button
                  type="button"
                  onClick={() => {
                    setInput("");
                    inputRef.current?.focus();
                  }}
                  title="清空"
                  className="absolute right-3 top-1/2 -translate-y-1/2 rounded p-0.5 text-muted hover:text-foreground"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              )}
            </div>
            <button
              type="button"
              title={`关键词翻译：${TRANSLATE_LABEL[translateTo]}。点击切换 原词 → 译英 → 译日；开启后搜索会自动把中文关键词翻译后同时搜索所有来源。`}
              aria-label="切换关键词翻译语言"
              disabled={translating}
              onClick={() =>
                setTranslateTo((t) => (t === "off" ? "en" : t === "en" ? "ja" : "off"))
              }
              className={
                "inline-flex shrink-0 items-center gap-1 rounded-full border px-3 text-[12.5px] font-medium transition-colors disabled:opacity-60 " +
                (popup ? "h-9 " : "h-11 ") +
                (translateTo !== "off"
                  ? "border-accent/40 bg-accent-soft text-accent"
                  : "border-border bg-surface-secondary text-muted hover:text-foreground")
              }
            >
              {translating ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Languages className="h-3.5 w-3.5" />}
              {TRANSLATE_LABEL[translateTo]}
            </button>
            <Button
              type="submit"
              variant="primary"
              isPending={loading || translating}
              isIconOnly={popup}
              onPress={() => submit()}
              aria-label="搜索"
              className={popup ? "h-9 w-9 min-w-9 shrink-0 rounded-xl p-0" : "h-11 shrink-0 gap-1.5 rounded-full px-5 text-[13.5px] font-medium"}
            >
              {loading || translating ? null : <Search className="h-4 w-4" />}
              {!popup && "搜索"}
            </Button>
            {!popup && (
              <button
                type="button"
                onClick={() => setSettingsOpen(true)}
                title="来源设置：开启 / 关闭搜索网站，添加自定义网站"
                aria-label="来源设置"
                className="inline-flex h-11 w-11 shrink-0 items-center justify-center rounded-full border border-border bg-surface-secondary text-muted transition-colors hover:border-accent hover:text-accent"
              >
                <Settings2 className="h-4 w-4" />
              </button>
            )}
          </form>
          {!popup && <div className="mt-2 flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              aria-pressed={settings.filterAi !== false}
              title="按标题 / 标签 / 作者名过滤 AI 生成图（未标注的 AI 图无法保证识别）"
              onClick={() => void toggleFilter("filterAi")}
              className={
                "inline-flex h-7 items-center gap-1 rounded-full border px-2.5 text-[11.5px] transition-colors " +
                (settings.filterAi !== false
                  ? "border-accent/40 bg-accent-soft text-accent"
                  : "border-border bg-surface-secondary text-muted hover:text-foreground")
              }
            >
              <Sparkles className="h-3 w-3" />
              减少 AI 图
              {settings.filterAi !== false && <Check className="h-3 w-3" />}
            </button>
            {submitted && filtered.ai > 0 && (
              <span className="ml-1 text-[11px] text-muted">已过滤 {filtered.ai} 张 AI 图</span>
            )}
          </div>}
          {!popup && translatedFrom && (
            <div className="mt-2 truncate text-[11.5px] text-muted">
              已将「{translatedFrom.source}」{translatedFrom.to === "en" ? "译为英语" : "译为日语"}：
              <span className="font-medium text-accent">{translatedFrom.text}</span>
            </div>
          )}
        </div>
      </div>

      {/* 提示条：快捷弹窗中用一条轻量胶囊提示，不额外撑高界面 */}
      {notice && !popup && (
        <div className="shrink-0 border-b border-border bg-accent-soft/60 px-5 py-1.5 text-center text-[12px] text-foreground">
          {notice}
        </div>
      )}

      {/* 结果区 */}
      <div ref={resultsRef} className={popup ? "mt-1.5 min-h-0 flex-1 overflow-y-auto rounded-2xl border border-white/25 bg-surface/70 shadow-2xl backdrop-blur-2xl" : "min-h-0 flex-1 overflow-y-auto"}>
        <div className={popup ? "mx-auto w-full px-2.5 py-2" : "mx-auto w-full max-w-[1180px] px-4 py-3 sm:px-5"}>
          {/* 无关键词：首页引导 */}
          {!popup && !loading && !recommending && !submitted && (
            <div className="flex flex-col items-center px-4 py-10 text-center">
              <div className="flex h-12 w-12 items-center justify-center rounded-2xl bg-accent-soft text-accent">
                <Search className="h-5 w-5" />
              </div>
              <div className="mt-3 text-[16px] font-semibold">找一个参考</div>
              <div className="mt-1 max-w-[440px] text-[12.5px] leading-5 text-muted">
                输入关键词，同时搜索多个绘画与设计网站；需要英文或日文关键词时，点搜索框旁的「原词 / 译英 / 译日」切换。
              </div>
              <div className="mt-4 flex flex-wrap justify-center gap-2">
                {QUICK_WORDS.map((w) => (
                  <button
                    key={w}
                    type="button"
                    onClick={() => submit(w)}
                    className="h-7 rounded-full border border-border bg-surface px-3 text-[12px] text-foreground transition-colors hover:border-accent hover:text-accent"
                  >
                    {w}
                  </button>
                ))}
              </div>
              {noSource && (
                <div className="mt-4 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-[12px] text-foreground">
                  所有来源都已关闭，请点搜索框右侧的齿轮按钮开启至少一个网站。
                </div>
              )}
            </div>
          )}

          {/* 搜索中骨架 */}
          {loading && items.length === 0 && (
            <div>
              <div className={"mb-3 flex items-center gap-2 text-[12px] text-muted " + (popup ? "px-1.5 pt-1" : "")}>
                <Loader2 className="h-3.5 w-3.5 animate-spin text-accent" />
                正在搜索「{submitted}」…
              </div>
              <div className="columns-2 gap-2.5 sm:columns-3 md:columns-4 lg:columns-5">
                {[220, 300, 180, 260, 320, 200, 240, 280, 190, 300].map((h, i) => (
                  <div key={i} className="mb-2.5 break-inside-avoid rounded-lg bg-surface-secondary" style={{ height: h }}>
                    <div className="h-full w-full animate-pulse rounded-lg bg-black/5" />
                  </div>
                ))}
              </div>
            </div>
          )}

          {/* 来源错误提示精简为一行：来源 + 原因 + 浏览器打开；Pinterest 额外提供 Watt Toolkit 加速引导 */}
          {errors.length > 0 && (
            <div className="mb-3 space-y-1.5">
              {errors.map((e, idx) => {
                const meta = searchSourceMeta(e.source, settings);
                const ext =
                  e.externalUrl ||
                  (meta.externalUrl && submitted ? fillSearchTemplate(meta.externalUrl, submitted, 1) : "");
                const isPinterestNoImage = e.source === "pinterest" && !items.some((it) => it.source === "pinterest");
                return (
                  <div key={`${e.source}-${idx}`} className="rounded-lg border border-border bg-surface-secondary px-3 py-1.5 text-[12px] leading-5">
                    <div className="flex items-center gap-2">
                      <span className="shrink-0 font-medium">{e.sourceName || meta.label || "搜索"}</span>
                      <span className="min-w-0 flex-1 truncate text-muted" title={e.message}>
                        {e.message}
                      </span>
                      {ext && (
                        <button
                          type="button"
                          onClick={() => void openExternal(ext).then((ok) => !ok && showNotice("打开浏览器失败"))}
                          className="inline-flex shrink-0 items-center gap-1 text-[11.5px] font-medium text-accent hover:underline"
                        >
                          浏览器打开 <ExternalLink className="h-3 w-3" />
                        </button>
                      )}
                    </div>
                    {isPinterestNoImage && (
                      <div className="mt-1 flex flex-wrap items-center gap-x-1.5 gap-y-1 border-t border-border/70 pt-1 text-[11.5px] text-muted">
                        <span>Pinterest 没有图片？可到微软商店下载</span>
                        <button
                          type="button"
                          onClick={() => void openExternal(WATT_TOOLKIT_STORE_URL).then((ok) => !ok && showNotice("打开微软商店失败"))}
                          className="inline-flex items-center gap-1 font-medium text-accent hover:underline"
                        >
                          Watt Toolkit 加速 <ExternalLink className="h-3 w-3" />
                        </button>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          {/* 空结果 */}
          {empty && submitted && errors.length === 0 && (
            <div className="flex flex-col items-center px-4 py-12 text-center text-[12.5px] text-muted">
              <ImageOff className="h-7 w-7" />
              <div className="mt-2 text-foreground">没有找到「{submitted}」的图片</div>
              <div className="mt-1">换个更短或更具体的关键词，或到原网站搜索。</div>
            </div>
          )}

          {/* 结果头部：未搜索时展示真实来源推荐图片 */}
          {items.length > 0 && (
            <div className={"mb-2 flex flex-wrap items-center gap-2 text-[12px] text-muted " + (popup ? "px-1 pt-0.5 text-[11px]" : "")}>
              {submitted ? (
                <span>
                  「<span className="text-foreground">{submitted}</span>」的参考图
                </span>
              ) : (
                <span className="inline-flex items-center gap-1">
                  <Sparkles className="h-3 w-3 text-accent" />
                  <span className="font-medium text-foreground">推荐图片</span>
                  <span className="text-[11px]">· 来自花瓣网发现</span>
                </span>
              )}
              <span>·</span>
              <span>{recommended && !submitted ? `已加载 ${items.length} 张` : `已加载 ${items.length} 张`}</span>
              {loadingMore && (
                <span className="inline-flex items-center gap-1">
                  <Loader2 className="h-3 w-3 animate-spin" /> 正在加载更多…
                </span>
              )}
              <div className="flex-1" />
              {variant === "popup" && onOpenBoard && (
                <button type="button" onClick={onOpenBoard} className="text-[11.5px] text-accent hover:underline">
                  打开参考画布
                </button>
              )}
            </div>
          )}

          {/* 固定列瀑布流：每列等宽，追加新图只出现在最短列底部，旧图不重排 */}
          {items.length > 0 && (
            <div className={"flex w-full items-start gap-2.5 " + (focused ? "opacity-60" : "")}>
              {columnsData.map((col, ci) => (
                <div key={ci} className="flex min-w-0 flex-1 flex-col gap-2.5">
                  {col.map((it) => {
                    const isAdding = addingId === it.id;
                    const imgKey = thumbKey(it);
                    const ratio = ratioOf(it);
                    return (
                      <div
                        key={it.id}
                        className="group relative overflow-hidden rounded-lg border border-border bg-surface-secondary transition-shadow hover:shadow-md"
                      >
                        <button
                          type="button"
                          onClick={() => setPreview(it)}
                          className="block w-full cursor-zoom-in"
                          title={`查看大图：${it.title || it.sourceName}`}
                        >
                          {(() => {
                            const data = thumbs[imgKey] || it.thumbDataUrl || thumbCache.get(imgKey) || "";
                            const direct = gridDirectImageUrl(it);
                            const ratioStyle = { aspectRatio: `${ratio}` };
                            if (direct && !directFailed[imgKey] && !data) {
                              // 浏览器原生直连 CDN 原图：立即加载，不等滚动到视口才请求。
                              return (
                                <img
                                  src={direct}
                                  alt={it.title || it.sourceName}
                                  draggable={false}
                                  loading="eager"
                                  decoding="async"
                                  fetchPriority="high"
                                  referrerPolicy="no-referrer"
                                  onError={() =>
                                    setDirectFailed((prev) => (prev[imgKey] ? prev : { ...prev, [imgKey]: true }))
                                  }
                                  style={ratioStyle}
                                  className="block h-auto w-full bg-surface-secondary object-cover"
                                />
                              );
                            }
                            if (data) {
                              return (
                                <img
                                  src={data}
                                  alt={it.title || it.sourceName}
                                  draggable={false}
                                  loading="eager"
                                  decoding="async"
                                  style={ratioStyle}
                                  className="block h-auto w-full bg-surface-secondary object-cover"
                                />
                              );
                            }
                            if (thumbCache.has(imgKey)) {
                              return (
                                <div className="flex aspect-square w-full flex-col items-center justify-center gap-1 text-muted">
                                  <ImageOff className="h-5 w-5" />
                                  <span className="text-[10.5px]">图片不可用</span>
                                </div>
                              );
                            }
                            return (
                              <div className="flex w-full items-center justify-center bg-surface-secondary" style={ratioStyle}>
                                <Loader2 className="h-4 w-4 animate-spin text-muted/70" />
                              </div>
                            );
                          })()}
                        </button>
                        <Button
                          isIconOnly
                          size="sm"
                          variant="secondary"
                          isDisabled={addingId !== null || floatId !== null}
                          isPending={isAdding}
                          onPress={() => void handleAdd(it)}
                          aria-label="加入参考画布"
                          className="absolute right-1.5 top-1.5 h-7 w-7 min-w-7 rounded-full bg-black/55 text-white opacity-0 backdrop-blur transition-opacity hover:bg-black/75 group-hover:opacity-100 focus-visible:opacity-100"
                        >
                          {isAdding ? null : <Plus className="h-3.5 w-3.5" />}
                        </Button>
                        <div className="pointer-events-none absolute inset-x-0 bottom-0 bg-gradient-to-t from-black/70 via-black/25 to-transparent px-2 pb-1.5 pt-6 text-white opacity-0 transition-opacity group-hover:opacity-100">
                          <div className="truncate text-[11.5px] font-medium leading-4">{it.title || "（无标题）"}</div>
                          <div className="truncate text-[10.5px] leading-4 text-white/80">{it.author || "未知作者"}</div>
                        </div>
                      </div>
                    );
                  })}
                </div>
              ))}
            </div>
          )}

          {/* 自动加载：滚到底部附近即静默加载下一页 */}
          {items.length > 0 && (
            <div className="flex flex-col items-center gap-1 py-4">
              {hasMore ? (
                <div ref={sentinelRef} className="flex h-8 items-center gap-1.5 text-[12px] text-muted">
                  <Loader2 className={loadingMore ? "h-3.5 w-3.5 animate-spin text-accent" : "h-3.5 w-3.5 opacity-0"} />
                  <span>{loadingMore ? "正在加载更多…" : "继续下滑，自动加载更多"}</span>
                </div>
              ) : (
                <span className="text-[11px] text-muted">{submitted ? "已加载全部结果" : "已显示推荐图片，输入关键词开始搜索"}</span>
              )}
              <span className="mt-1 text-[10.5px] text-muted">
                图片版权归原作者所有；点击图片查看作者与原始作品页。
              </span>
            </div>
          )}
        </div>
      </div>

      {preview && (
        <PreviewDialog
          item={preview}
          settings={settings}
          initialData={thumbs[thumbKey(preview)] || thumbCache.get(thumbKey(preview)) || ""}
          directSrc={directImageUrl(preview) && !directFailed[thumbKey(preview)] ? directImageUrl(preview) : ""}
          onClose={() => setPreview(null)}
          onAdd={handleAdd}
          onFloat={handleFloat}
          adding={addingId === preview.id}
          floating={floatId === preview.id}
          onNotice={showNotice}
        />
      )}
      {settingsOpen && (
        <SourceSettingsDialog
          settings={settings}
          onClose={() => setSettingsOpen(false)}
          onNotice={showNotice}
          onSaved={(saved) => {
            setSettingsOpen(false);
            setSettings(saved);
            settingsRef.current = saved;
            showNotice("来源设置已保存");
            if (submitted && (saved.sources ?? []).some((s) => s.enabled)) void runSearch(submitted, 1, saved);
          }}
        />
      )}
    </div>
  );
}

/* -------------------------------- 大图预览 -------------------------------- */

function PreviewDialog({
  item,
  settings,
  initialData,
  directSrc,
  onClose,
  onAdd,
  onFloat,
  adding,
  floating,
  onNotice,
}: {
  item: SearchItem;
  settings: SearchSettings;
  initialData?: string;
  directSrc?: string;
  onClose: () => void;
  onAdd: (item: SearchItem) => Promise<boolean>;
  onFloat: (item: SearchItem) => Promise<void>;
  adding: boolean;
  floating: boolean;
  onNotice: (text: string) => void;
}) {
  const [hiUrl, setHiUrl] = useState<string | null>(null);
  const [hiLoading, setHiLoading] = useState(false);
  const [directFailed, setDirectFailed] = useState(false);
  const [zoom, setZoom] = useState(1);
  const [natural, setNatural] = useState<{ w: number; h: number } | null>(null);
  const [viewport, setViewport] = useState(() => ({ w: window.innerWidth, h: window.innerHeight }));
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const panRef = useRef<{ active: boolean; x: number; y: number; left: number; top: number }>({ active: false, x: 0, y: 0, left: 0, top: 0 });
  const meta = searchSourceMeta(item.source, settings);
  const hiSrc = item.previewUrl || item.addUrl;

  useEffect(() => {
    const onResize = () => setViewport({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  // 切换图片时重置预览状态。
  useEffect(() => {
    setHiUrl(null);
    setDirectFailed(false);
    setZoom(1);
    setNatural(null);
  }, [item.id, directSrc]);

  useEffect(() => {
    let cancelled = false;
    // 网格已显示原图（直连 URL 或已缓存 dataURL）时，大图直接复用同一张，不再重复下载。
    const canDirect = !!directSrc && !directFailed;
    if (canDirect || initialData || !hiSrc) {
      setHiLoading(false);
      return;
    }
    setHiLoading(true);
    void rb<{ dataUrl: string }>("search.image", { source: item.source, url: hiSrc }, 60000)
      .then((r) => {
        if (!cancelled && r?.dataUrl) setHiUrl(r.dataUrl);
      })
      .catch(() => undefined)
      .finally(() => {
        if (!cancelled) setHiLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [item.source, hiSrc, initialData, directSrc, directFailed]);

  const showDirect = !!directSrc && !directFailed;
  const shown = showDirect ? directSrc : hiUrl || initialData || item.thumbDataUrl || null;
  const dims = natural ?? (item.width > 0 && item.height > 0 ? { w: item.width, h: item.height } : null);
  // 预览框保持固定尺寸比例（不随图片宽高变化）：长图 / 窄图在框内等比居中，两侧留白。
  const maxViewH = Math.min(Math.max(240, viewport.h * 0.68), 820);
  const maxViewW = Math.min(Math.max(300, viewport.w - 72), 920);
  const dialogWidth = maxViewW;
  const fit =
    dims && dims.w > 0 && dims.h > 0
      ? (() => {
          const scale = Math.min(maxViewW / dims.w, maxViewH / dims.h, 1);
          return { w: Math.max(1, Math.round(dims.w * scale)), h: Math.max(1, Math.round(dims.h * scale)) };
        })()
      : { w: maxViewW, h: maxViewH };
  const zoomPct = Math.round(zoom * 100);
  const clampZoom = (z: number) => Math.max(0.5, Math.min(6, Math.round(z * 100) / 100));

  const startPan = (e: React.PointerEvent<HTMLImageElement>) => {
    if (zoom <= 1 || e.button !== 0) return;
    const box = scrollRef.current;
    if (!box) return;
    e.preventDefault();
    panRef.current = { active: true, x: e.clientX, y: e.clientY, left: box.scrollLeft, top: box.scrollTop };
    const onMove = (ev: PointerEvent) => {
      const p = panRef.current;
      if (!p.active) return;
      box.scrollLeft = p.left - (ev.clientX - p.x);
      box.scrollTop = p.top - (ev.clientY - p.y);
    };
    const finishPan = () => {
      panRef.current.active = false;
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", finishPan);
      window.removeEventListener("pointercancel", finishPan);
      window.removeEventListener("blur", finishPan);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", finishPan);
    window.addEventListener("pointercancel", finishPan);
    window.addEventListener("blur", finishPan);
  };

  return (
    <Modal.Backdrop isOpen onOpenChange={(isOpen) => { if (!isOpen) onClose(); }}>
      <Modal.Container>
        <Modal.Dialog
          className="w-full gap-0 overflow-hidden p-0"
          style={{ width: dialogWidth, maxWidth: maxViewW }}
        >
          <Modal.CloseTrigger />
          <Modal.Body className="p-0">
            <div className="relative w-full bg-surface-secondary">
            <div
              ref={scrollRef}
              className="w-full overflow-auto bg-surface-secondary"
              style={{
                height: maxViewH,
                display: "flex",
                alignItems: zoom > 1 ? "flex-start" : "center",
                justifyContent: zoom > 1 ? "flex-start" : "center",
              }}
              onWheel={(e) => {
                if (e.ctrlKey || e.metaKey || e.altKey) {
                  e.preventDefault();
                  setZoom((z) => clampZoom(z * (e.deltaY < 0 ? 1.15 : 0.87)));
                }
              }}
            >
              {shown ? (
                <img
                  src={shown}
                  alt={item.title || item.sourceName}
                  draggable={false}
                  onLoad={(e) => {
                    const el = e.currentTarget;
                    if (el.naturalWidth > 0 && el.naturalHeight > 0) {
                      setNatural((prev) =>
                        prev && prev.w === el.naturalWidth && prev.h === el.naturalHeight
                          ? prev
                          : { w: el.naturalWidth, h: el.naturalHeight },
                      );
                    }
                  }}
                  referrerPolicy="no-referrer"
                  onError={() => {
                    if (showDirect) setDirectFailed(true);
                  }}
                  onDoubleClick={() => setZoom((z) => (z > 1 ? 1 : 2))}
                  onPointerDown={startPan}
                  className={"block shrink-0 select-none " + (zoom > 1 ? "cursor-grab active:cursor-grabbing" : "")}
                  style={{
                    width: Math.max(1, Math.round(fit.w * zoom)),
                    height: Math.max(1, Math.round(fit.h * zoom)),
                    maxWidth: "none",
                    maxHeight: "none",
                    objectFit: "contain",
                  }}
                  title={zoom > 1 ? "按住拖动查看细节" : "双击放大，Ctrl + 滚轮缩放"}
                />
              ) : (
                <div className="flex h-full w-full items-center justify-center text-muted">
                  <Loader2 className="h-6 w-6 animate-spin" />
                </div>
              )}
              {hiLoading && (
                <div className="pointer-events-none sticky bottom-3 ml-auto mr-3 inline-flex w-fit items-center gap-1.5 rounded-full border border-border bg-surface/90 px-2 py-1 text-[11px] text-muted shadow">
                  <Loader2 className="h-3 w-3 animate-spin" /> 正在加载大图…
                </div>
              )}
            </div>
            {shown && (
              <div
                className="absolute left-2 top-2 z-10 rounded-full border border-border bg-surface/90 px-1 py-1 shadow backdrop-blur"
                onPointerDown={(e) => e.stopPropagation()}
              >
                <div className="flex items-center gap-0.5">
                  <button
                    type="button"
                    aria-label="缩小"
                    title="缩小"
                    onClick={() => setZoom((z) => clampZoom(z / 1.25))}
                    className="flex h-6 w-6 items-center justify-center rounded-full text-muted hover:bg-surface-secondary hover:text-foreground"
                  >
                    <ZoomOut className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    title="点击恢复 100% 适应窗口"
                    onClick={() => setZoom(1)}
                    className="h-6 min-w-[42px] rounded-full px-1 text-[11px] font-medium tabular-nums text-foreground hover:bg-surface-secondary"
                  >
                    {zoomPct}%
                  </button>
                  <button
                    type="button"
                    aria-label="放大"
                    title="放大"
                    onClick={() => setZoom((z) => clampZoom(z * 1.25))}
                    className="flex h-6 w-6 items-center justify-center rounded-full text-muted hover:bg-surface-secondary hover:text-foreground"
                  >
                    <ZoomIn className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    aria-label="重置缩放"
                    title="重置为适应窗口"
                    onClick={() => setZoom(1)}
                    className="flex h-6 w-6 items-center justify-center rounded-full text-muted hover:bg-surface-secondary hover:text-foreground"
                  >
                    <RotateCcw className="h-3 w-3" />
                  </button>
                </div>
              </div>
            )}
          </div>
          </Modal.Body>
          <Modal.Footer className="flex-col items-stretch gap-0 border-t border-border px-4 py-3">
            <div className="min-w-0">
              <div className="truncate text-[13.5px] font-semibold" title={item.title}>
                {item.title || "（无标题）"}
              </div>
              <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-[11.5px] text-muted">
                <span className="inline-flex items-center gap-1">
                  <span className="h-2 w-2 rounded-full" style={{ backgroundColor: meta.color }} />
                  {item.sourceName}
                </span>
                <span>
                  作者：
                  {item.authorUrl ? (
                    <button
                      type="button"
                      onClick={() => void openExternal(item.authorUrl).then((ok) => !ok && onNotice("打开作者主页失败"))}
                      className="text-foreground hover:text-accent hover:underline"
                      title="打开作者主页"
                    >
                      {item.author || "未知作者"}
                    </button>
                  ) : (
                    <span className="text-foreground">{item.author || "未知"}</span>
                  )}
                </span>
                {item.width > 0 && item.height > 0 && <span>{item.width} × {item.height}</span>}
                <span>许可：{item.license || "许可未知"}</span>
              </div>
            </div>
            <div className="mt-2.5 flex flex-wrap items-center gap-2">
              <Button
                size="sm"
                variant="primary"
                isPending={adding}
                isDisabled={floating}
                onPress={() => void onAdd(item)}
                className="h-8 gap-1.5 px-3 text-[12.5px]"
              >
                {adding ? null : <Plus className="h-3.5 w-3.5" />}
                加入画布
              </Button>
              <Button
                size="sm"
                variant="secondary"
                isPending={floating}
                isDisabled={adding}
                onPress={() => void onFloat(item)}
                className="h-8 gap-1.5 px-3 text-[12.5px]"
              >
                {floating ? null : <PictureInPicture2 className="h-3.5 w-3.5" />}
                单图浮窗
              </Button>
              <Button
                size="sm"
                variant="secondary"
                isDisabled={!item.pageUrl}
                onPress={() => void openExternal(item.pageUrl).then((ok) => !ok && onNotice("打开作品页面失败"))}
                className="h-8 gap-1.5 px-3 text-[12.5px]"
              >
                <ExternalLink className="h-3.5 w-3.5" />
                原始作品页面
              </Button>
              {item.authorUrl && (
                <Button
                  size="sm"
                  variant="secondary"
                  onPress={() => void openExternal(item.authorUrl).then((ok) => !ok && onNotice("打开作者主页失败"))}
                  className="h-8 gap-1.5 px-3 text-[12.5px]"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  查看作者
                </Button>
              )}
              <div className="flex-1" />
              <Button size="sm" variant="ghost" onPress={onClose} className="h-8 px-2.5 text-[12px] text-muted">
                关闭
              </Button>
            </div>
            <div className="mt-1.5 text-[10.5px] leading-4 text-muted">
              滚轮配合 Ctrl 缩放，或点左上角 − / + 看细节；放大后按住图片拖动查看。双击图片可快速在 100% 与 200% 间切换。
            </div>
          </Modal.Footer>
        </Modal.Dialog>
      </Modal.Container>
    </Modal.Backdrop>
  );
}

/* ------------------------------ 来源设置弹窗 ------------------------------ */

function SourceSettingsDialog({
  settings,
  onClose,
  onSaved,
  onNotice,
}: {
  settings: SearchSettings;
  onClose: () => void;
  onSaved: (saved: SearchSettings) => void;
  onNotice: (text: string) => void;
}) {
  const [enabled, setEnabled] = useState<Record<string, boolean>>(() => ({
    huaban: settings.enabled?.huaban !== false,
    pinterest: settings.enabled?.pinterest !== false,
    pixiv: settings.enabled?.pixiv !== false,
  }));
  const [custom, setCustom] = useState<CustomSource[]>(() => (settings.custom ?? []).map((c) => ({ ...c })));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  const updateCustom = (idx: number, patch: Partial<CustomSource>) => {
    setCustom((prev) => prev.map((c, i) => (i === idx ? { ...c, ...patch } : c)));
  };

  const addCustom = () => {
    if (custom.length >= 8) {
      setError("自定义网站最多 8 个");
      return;
    }
    setError("");
    setCustom((prev) => [...prev, { id: "", name: "", url: "", enabled: true }]);
  };

  const save = async () => {
    if (saving) return;
    for (let i = 0; i < custom.length; i++) {
      const c = custom[i];
      if (!c.name.trim()) {
        setError(`第 ${i + 1} 个自定义网站缺少名称`);
        return;
      }
      if (!/^https?:\/\//i.test(c.url.trim())) {
        setError(`「${c.name.trim()}」的搜索地址必须以 http:// 或 https:// 开头`);
        return;
      }
      if (!c.url.includes("{query}")) {
        setError(`「${c.name.trim()}」的搜索地址必须包含 {query} 占位符（例如 https://example.com/search?q={query}）`);
        return;
      }
    }
    setSaving(true);
    setError("");
    try {
      const saved = await rb<SearchSettings>("search.settings.set", {
        enabled,
        custom: custom.map((c) => ({ id: c.id, name: c.name.trim(), url: c.url.trim(), enabled: c.enabled })),
      });
      if (saved && Array.isArray(saved.sources)) {
        onSaved(saved);
      } else {
        onNotice("保存来源设置失败：返回数据无效");
      }
    } catch (e) {
      setError(errText(e));
    } finally {
      setSaving(false);
    }
  };

  const tryOpen = (tpl: string, label: string) => {
    if (!tpl.includes("{query}")) {
      onNotice("请先在搜索地址里填写 {query} 占位符");
      return;
    }
    void openExternal(fillSearchTemplate(tpl, "角色设计", 1)).then((ok) => !ok && onNotice(`打开「${label}」失败`));
  };

  return (
    <Modal.Backdrop isOpen onOpenChange={(isOpen) => { if (!isOpen) onClose(); }}>
      <Modal.Container>
        <Modal.Dialog className="w-full max-w-[620px] gap-0 overflow-hidden p-0" style={{ maxWidth: 620 }}>
          <Modal.CloseTrigger />
          <Modal.Header className="border-b border-border px-4 py-3">
            <div className="text-[14px] font-semibold">搜索来源设置</div>
            <div className="mt-0.5 text-[11.5px] text-muted">开启或关闭内置来源，并添加你自己常用的搜图网站。</div>
          </Modal.Header>
          <Modal.Body className="max-h-[62vh] overflow-y-auto px-4 py-3">
            <div className="space-y-2.5">
              {BUILTIN_SEARCH_SOURCES.map((s) => {
                const on = enabled[s.id] !== false;
                const set = (v: boolean) => setEnabled((prev) => ({ ...prev, [s.id]: v }));
                const tpl = settings.sources?.find((x) => x.id === s.id)?.externalUrl || s.externalUrl || "";
                return (
                  <div key={s.id} className="rounded-lg border border-border bg-surface px-3 py-2.5">
                    <div className="flex items-center gap-2">
                      <span className="h-2.5 w-2.5 rounded-full" style={{ backgroundColor: s.color }} />
                      <span className="text-[13px] font-medium">{s.label}</span>
                      <div className="flex-1" />
                      <button
                        type="button"
                        onClick={() => tryOpen(tpl, s.label)}
                        className="inline-flex items-center gap-1 text-[11.5px] text-accent hover:underline"
                      >
                        在浏览器打开测试 <ExternalLink className="h-3 w-3" />
                      </button>
                      <Switch checked={on} onChange={set} ariaLabel={`${s.label} 搜索来源开关`} />
                    </div>
                  </div>
                );
              })}
            </div>

            <div className="mt-4 flex items-center gap-2">
              <div className="text-[12.5px] font-semibold">自定义网站</div>
              <span className="text-[11px] text-muted">最多 8 个 · 需要填写含 {"{query}"} 的搜索地址</span>
              <div className="flex-1" />
              <Button size="sm" variant="secondary" onPress={addCustom} className="h-7 gap-1 px-2 text-[11.5px]">
                <Plus className="h-3.5 w-3.5" />
                添加网站
              </Button>
            </div>

            {custom.length === 0 ? (
              <div className="mt-2 rounded-lg border border-dashed border-border px-3 py-3 text-[11.5px] leading-5 text-muted">
                还没有自定义网站。点击「添加网站」，填写名称和搜索地址即可，例如：
                <br />
                <span className="font-mono text-foreground">https://example.com/search?q={"{query}"}</span>
                <br />
                地址里的 {"{query}"} 会替换为搜索关键词，{"{page}"}（可选）会替换为页码。ArtKit 会尝试解析搜索结果页面里的图片；如果网站由脚本动态加载或需要登录，会给出提示并可用「在网页中搜索」外链打开。
              </div>
            ) : (
              <div className="mt-2 space-y-2">
                {custom.map((c, idx) => (
                  <div key={idx} className="rounded-lg border border-border bg-surface px-2.5 py-2">
                    <div className="flex items-center gap-2">
                      <Input
                        aria-label={`自定义网站 ${idx + 1} 名称`}
                        value={c.name}
                        onChange={(e) => updateCustom(idx, { name: e.target.value })}
                        placeholder="名称（如 Kuvshinov）"
                        className="h-8 w-[170px] shrink-0 text-[12px]"
                      />
                      <Input
                        aria-label={`自定义网站 ${idx + 1} 搜索地址`}
                        value={c.url}
                        onChange={(e) => updateCustom(idx, { url: e.target.value })}
                        placeholder="https://example.com/search?q={query}"
                        spellCheck={false}
                        className="h-8 min-w-0 flex-1 font-mono text-[11.5px]"
                      />
                      <button
                        type="button"
                        title="在浏览器打开展示搜索页"
                        onClick={() => tryOpen(c.url, c.name || "自定义网站")}
                        className="flex h-8 w-7 shrink-0 items-center justify-center rounded-md text-muted hover:bg-surface-secondary hover:text-accent"
                      >
                        <Globe className="h-3.5 w-3.5" />
                      </button>
                      <button
                        type="button"
                        title="删除该网站"
                        onClick={() => setCustom((prev) => prev.filter((_, i) => i !== idx))}
                        className="flex h-8 w-7 shrink-0 items-center justify-center rounded-md text-muted hover:bg-danger-soft hover:text-danger"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                    <div className="mt-1.5 flex items-center gap-2 pl-0.5">
                      <Switch checked={c.enabled} onChange={(v) => updateCustom(idx, { enabled: v })} ariaLabel={`${c.name || `自定义网站 ${idx + 1}`} 启用开关`} />
                      <span className="text-[11.5px] text-muted">{c.enabled ? "已启用" : "已关闭"}</span>
                      {c.url.includes("{query}") && (
                        <span className="ml-auto truncate text-[10.5px] text-muted">
                          预览：{fillSearchTemplate(c.url, "角色设计", 1)}
                        </span>
                      )}
                    </div>
                  </div>
                ))}
              </div>
            )}

            {error && (
              <div className="mt-3 rounded-lg border border-danger/40 bg-danger-soft px-3 py-2 text-[12px] text-danger">{error}</div>
            )}
          </Modal.Body>
          <Modal.Footer className="flex items-center justify-end gap-2 border-t border-border px-4 py-2.5">
            <Button size="sm" variant="ghost" onPress={onClose} className="h-8 px-3 text-[12px]">
              取消
            </Button>
            <Button size="sm" variant="primary" isPending={saving} onPress={() => void save()} className="h-8 px-4 text-[12px]">
              {saving ? null : <Check className="h-3.5 w-3.5" />}
              保存设置
            </Button>
          </Modal.Footer>
        </Modal.Dialog>
      </Modal.Container>
    </Modal.Backdrop>
  );
}