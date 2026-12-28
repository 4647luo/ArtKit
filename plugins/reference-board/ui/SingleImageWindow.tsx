// 单张图片悬浮窗：仅读取当前图片原图，可置顶 / 打开来源页 / 关闭。

import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Button } from "@heroui/react";
import { Pin, PinOff, X } from "lucide-react";
import { api, applyTheme, resolveTheme, searchSourceMeta } from "@/plugin-sdk";
import type { AppSettings } from "@/plugin-sdk";
import {
  boardRpc,
  fetchBoardImage,
  singleWindowKey,
  type BoardItem,
  type BoardMetaSnapshot,
} from "./boardApi";

export function SingleImageWindow() {
  const [item, setItem] = useState<BoardItem | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [missing, setMissing] = useState(false);
  const [alwaysOnTop, setAlwaysOnTop] = useState(true);

  const injected = (window as unknown as { __ARTKIT_PLUGIN_WINDOW__?: { key?: string | null } })
    .__ARTKIT_PLUGIN_WINDOW__;
  const key = injected?.key || new URLSearchParams(window.location.search).get("key") || "";

  const load = useCallback(async () => {
    try {
      // 单图浮窗只需要当前这一张原图：先取不含 base64 的元数据定位 id，再单独读取这一张图片，
      // 不再把整个画布所有原图都走一遍 IPC。
      const meta = await boardRpc<BoardMetaSnapshot>("board.getMeta");
      const found = (meta.items ?? []).find((it) => singleWindowKey(it.id) === key) ?? null;
      if (!found) {
        setItem(null);
        setMissing(true);
        return;
      }
      const dataUrl = await fetchBoardImage(found.id);
      setItem({ ...found, dataUrl });
      setMissing(false);
    } catch (e) {
      setItem(null);
      setMissing(true);
      void e;
    } finally {
      setLoaded(true);
    }
  }, [key]);

  useEffect(() => {
    let off: (() => void) | undefined;
    void api
      .bootstrap()
      .then((b) => applyTheme(resolveTheme(b.settings.general.theme)))
      .catch(() => undefined);
    void listen<AppSettings>("artkit://settings-changed", (e) => applyTheme(resolveTheme(e.payload.general.theme))).then((f) => (off = f));
    void load();
    const onFocus = () => void load();
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
      off?.();
    };
  }, [load]);

  const togglePin = async () => {
    const next = !alwaysOnTop;
    setAlwaysOnTop(next);
    try {
      await api.pluginWindowCmd(getCurrentWindow().label, "setAlwaysOnTop", { enabled: next });
    } catch {
      setAlwaysOnTop(!next);
    }
  };

  const close = () => {
    void getCurrentWindow().close().catch(() => undefined);
  };

  const openPage = async () => {
    if (!item?.pageUrl) return;
    try {
      await api.openUrl(item.pageUrl);
    } catch {
      /* ignore */
    }
  };

  return (
    <div className="flex h-full min-h-0 w-full flex-col bg-background text-foreground">
      <div className="flex min-h-0 flex-1 items-center justify-center overflow-hidden bg-surface-secondary">
        {item ? (
          <img
            src={item.dataUrl}
            alt={item.name}
            draggable={false}
            className="block max-h-full max-w-full select-none object-contain"
          />
        ) : loaded ? (
          <div className="flex flex-col items-center gap-2 px-6 text-center text-[12.5px] text-muted">
            <X className="h-6 w-6" />
            <div>{missing ? "这张图片已从参考画布中移除" : "正在读取图片…"}</div>
          </div>
        ) : (
          <div className="text-[12px] text-muted">正在读取图片…</div>
        )}
      </div>
      <div className="flex h-[34px] shrink-0 items-center gap-2 border-t border-border bg-surface px-2.5 text-[11.5px] text-muted">
        <span className="min-w-0 flex-1 truncate text-foreground" title={item?.name || ""}>
          {item?.name || "单图浮窗"}
        </span>
        {item?.source && <span className="shrink-0">{searchSourceMeta(item.source).label}</span>}
        {item?.pageUrl && (
          <button type="button" onClick={() => void openPage()} className="shrink-0 text-accent hover:underline">
            来源页
          </button>
        )}
        <Button
          size="sm"
          variant="secondary"
          onPress={() => void togglePin()}
          className="h-6 shrink-0 gap-1 px-2 text-[11px]"
          aria-label={alwaysOnTop ? "取消置顶" : "窗口置顶"}
        >
          {alwaysOnTop ? <Pin className="h-3 w-3" /> : <PinOff className="h-3 w-3" />}
          {alwaysOnTop ? "已置顶" : "置顶"}
        </Button>
        <Button size="sm" variant="ghost" onPress={close} className="h-6 shrink-0 px-2 text-[11px] text-muted">
          关闭
        </Button>
      </div>
    </div>
  );
}