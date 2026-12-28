// 找参考功能 UI 入口（浏览器式在线搜图）：
// - ReferenceFinderView：ArtKit 主窗口「找参考」页
// - SearchPopupWindow：全局快捷键呼出的快捷搜索弹窗
// 参考画布相关视图已迁移到独立功能目录 `plugins/reference-board/ui`。

import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, applyTheme, resolveTheme } from "@/plugin-sdk";
import type { AppSettings } from "@/plugin-sdk";
import { openBoardWindow } from "@plugin/reference-board";
import { SearchBrowser } from "./SearchPanel";

export { openSearchPopup } from "./searchApi";

/* ------------------------------ 主窗口找参考页 ------------------------------ */

export function ReferenceFinderView() {
  return (
    <div className="flex h-full min-h-0 w-full flex-col bg-background text-foreground">
      <div className="min-h-0 flex-1">
        <SearchBrowser variant="main" />
      </div>
    </div>
  );
}

/* ------------------------------ 快捷搜索弹窗 ------------------------------ */

export function SearchPopupWindow() {
  useEffect(() => {
    const root = document.documentElement;
    const body = document.body;
    const prevRoot = root.style.background;
    const prevBody = body.style.background;
    root.style.background = "transparent";
    body.style.background = "transparent";
    let off: (() => void) | undefined;
    void api
      .bootstrap()
      .then((b) => applyTheme(resolveTheme(b.settings.general.theme)))
      .catch(() => undefined);
    void listen<AppSettings>("artkit://settings-changed", (e) => applyTheme(resolveTheme(e.payload.general.theme))).then((f) => (off = f));
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void getCurrentWindow().close().catch(() => undefined);
    };
    window.addEventListener("keydown", onKey);
    return () => {
      off?.();
      window.removeEventListener("keydown", onKey);
      root.style.background = prevRoot;
      body.style.background = prevBody;
    };
  }, []);

  const openBoard = async () => {
    try {
      await openBoardWindow(true);
    } catch {
      /* 主窗口会提示具体原因；这里保持静默，避免弹窗被错误框遮挡 */
    }
  };

  return (
    <div className="h-full min-h-0 w-full bg-transparent">
      <SearchBrowser variant="popup" onOpenBoard={() => void openBoard()} />
    </div>
  );
}

export { ReferenceFinderSettings } from "./ReferenceFinderSettings";