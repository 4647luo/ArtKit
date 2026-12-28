// Color Picker 极简主界面（HeroUI v3）：
// 屏幕取色按钮 → 当前颜色预览 + HEX / RGB → 复制 HEX（主）/ 复制 RGB（辅助）/ 写入绘画软件
// → 最近 10 条取色记录（点击即选用并写入已连接绘画软件，未连接时仅复制 HEX）
// + 绘画软件连接状态与最近一次写入结果（Alert）。
// 不提供调色盘 / 渐变 / 色彩空间等编辑功能；底层 RPC 与绘画软件适配保持不变。

import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Alert, Button, Card, Chip, Input, Kbd } from "@heroui/react";
import { Check, Copy, Palette, Pipette, Send } from "lucide-react";
import { api, errText } from "@/plugin-sdk";
import { useApp } from "@/plugin-sdk";
import { Modal } from "@/plugin-sdk";
import type { AutoApplyInfo, CommEvent, HotkeyBinding, PickedPayload } from "@/plugin-sdk";
import {
  adapterLabel,
  adapterSetupHint,
  adapterStateText,
  bridgeButtonLabel,
  canInstallBridge,
  changeToColor,
  cp,
  describeApply,
  installBridgeMethod,
  isConnected,
  rgbText,
  type AdapterStatus,
  type ApplyTone,
  type HistoryEntry,
  type HistoryListResult,
  type LinkColorChange,
  type SoftwarePollResult,
  type SoftwareStatuses,
  type WriteOutcome,
  type WriteResult,
} from "./cp";

const EV_COLOR_PICKED = "artkit://color-picked";
const EV_PLUGIN_EVENT = "artkit://plugin-event";
const RECENT_LIMIT = 10;

interface CurrentColor {
  r: number;
  g: number;
  b: number;
  hex: string;
}

function fromEntry(e: HistoryEntry): CurrentColor {
  return { r: e.r, g: e.g, b: e.b, hex: e.hex.toUpperCase() };
}

const ALERT_STATUS: Record<ApplyTone, "success" | "warning" | "danger" | "default"> = {
  ok: "success",
  warn: "warning",
  error: "danger",
  muted: "default",
};

const GUIDE_ROWS: Array<{ name: string; install: string; write: string }> = [
  {
    name: "Adobe Photoshop（PS）",
    install: "启动 Photoshop 后 ArtKit 通过 CEP 桥接自动连接（桥接在后台静默加载，不会显示浮动面板，也无需手动打开）。PS 2020/21.x 若遇到主页「新建」按钮无反应或无法新建文件，请到「编辑 → 首选项 → 常规」勾选「使用旧版新建文档界面」并取消「自动显示主屏幕」，重启 Photoshop 即可。",
    write: "支持前景色写入 + 回读校验；请保持 Photoshop 与 ArtKit 权限一致（同为普通或同为管理员）。",
  },
  {
    name: "Clip Studio Paint（CSP）",
    install: "无需安装扩展；在 CSP 命令栏点「连接智能手机」显示二维码，再点「配对」扫码或粘贴配对链接。",
    write: "通过内置 Companion 模式写入前景色并回读校验（需 CSP 5.1 及以上）。",
  },
  {
    name: "优动漫 PAINT",
    install: "无需安装；启动软件并打开画布后自动连接（通过进程内存定位颜色槽，需要普通权限一致）。",
    write: "支持前景色写入 + 回读校验；开启色轮同步后同步原生色轮，关闭则只同步前景色；版本不兼容时自动降级为复制 HEX。",
  },
  {
    name: "Krita",
    install: "ArtKit 会在后台自动写入并启用 Color Bridge 用户级插件，无需手动点击；写入后完全退出并重新打开 Krita 即可。",
    write: "通过 Krita 官方 Python 插件接口读取/写入前景色与背景色（每 150ms 同步，写入后回读校验）；支持 Krita 5.2 及以上。",
  },
  {
    name: "PaintTool SAI 2",
    install: "无需安装；启动软件并打开画布后自动连接。请勿以管理员身份单独启动 SAI 2（否则需以管理员身份运行 ArtKit）。",
    write: "支持前景色内存写入 + 回读校验；开启色轮同步后会请求 SAI 色轮面板重绘。",
  },
  {
    name: "画世界 Pro",
    install: "无需安装；启动画世界 Pro 并打开画布后自动连接。",
    write: "支持前景色写入 + 回读校验；开启色轮同步后同步原生色轮，关闭则只同步前景色。",
  },
];

function writeId(r: WriteOutcome): string {
  return r.adapterId ?? r.id ?? r.adapter ?? "";
}

function describeWrite(hex: string, res: WriteResult, labelOf: (id: string) => string): AutoApplyInfo {
  const results = res.results ?? [];
  const verified = results.filter((r) => !!r.verified);
  const failed = results.filter((r) => !r.verified);
  const okIds = verified.map((r) => labelOf(writeId(r)));
  const failIds = failed.map((r) => {
    const name = labelOf(writeId(r));
    const reason = (r.error || r.message || "").trim();
    return reason ? `${name}：${reason}` : `${name} 未确认写入成功`;
  });
  if (verified.length && !failed.length) {
    const names = okIds.join("、");
    return {
      status: "applied",
      applied: true,
      partial: false,
      verified: true,
      clipboard: true,
      hex,
      message: `已写入 ${names} 前景色`,
      targetName: okIds[0],
      targetAdapter: verified[0] ? writeId(verified[0]) : undefined,
      targets: verified.map((r) => writeId(r)),
      results,
    };
  }
  const names = okIds.join("、");
  return {
    status: "failed",
    applied: verified.length > 0,
    partial: verified.length > 0,
    verified: false,
    clipboard: true,
    hex,
    message: failed.length ? failIds.join("；") : "没有可写入的绘画软件",
    targetName: names || undefined,
    targetAdapter: (failed[0] && writeId(failed[0])) || undefined,
    targets: results.map((r) => writeId(r)),
    results,
  };
}

export function PickerHomeView({ embedded = false }: { embedded?: boolean } = {}) {
  const { toast } = useApp();
  const [current, setCurrent] = useState<CurrentColor | null>(null);
  const [recent, setRecent] = useState<HistoryEntry[]>([]);
  const [adapters, setAdapters] = useState<AdapterStatus[]>([]);
  const [shortcut, setShortcut] = useState<string>("");
  const [paletteShortcut, setPaletteShortcut] = useState<string>("");
  const [picking, setPicking] = useState(false);
  const [writing, setWriting] = useState(false);
  const [copied, setCopied] = useState<"hex" | "rgb" | null>(null);
  const [lastApply, setLastApply] = useState<AutoApplyInfo | null>(null);
  const [installing, setInstalling] = useState<string | null>(null);

  const [guideOpen, setGuideOpen] = useState(false);
  const [cspOpen, setCspOpen] = useState(false);
  const [cspUrl, setCspUrl] = useState("");
  const [cspBusy, setCspBusy] = useState<"scan" | "url" | "unpair" | "reconnect" | null>(null);
  const [cspError, setCspError] = useState("");
  const [udmWheelSync, setUdmWheelSync] = useState(true);
  const [udmWheelBusy, setUdmWheelBusy] = useState(false);
  const [hsjWheelSync, setHsjWheelSync] = useState(true);
  const [hsjWheelBusy, setHsjWheelBusy] = useState(false);
  const [saiWheelSync, setSaiWheelSync] = useState(true);
  const [saiWheelBusy, setSaiWheelBusy] = useState(false);

  const copiedTimer = useRef<number | null>(null);
  const currentRef = useRef<CurrentColor | null>(null);
  currentRef.current = current;
  const writingRef = useRef(false);

  const loadRecent = useCallback(async (selectLatestIfEmpty: boolean) => {
    try {
      const res = await cp<HistoryListResult>("history.list", { limit: RECENT_LIMIT });
      const entries = (res.entries ?? []).slice(0, RECENT_LIMIT);
      setRecent(entries);
      if (selectLatestIfEmpty && !currentRef.current && entries.length) setCurrent(fromEntry(entries[0]));
    } catch {
      /* 功能尚未就绪时忽略，下次取色或重新进入会刷新 */
    }
  }, []);

  const loadSoftware = useCallback(async () => {
    try {
      const res = await cp<SoftwareStatuses>("software.status", {});
      // PaintTool SAI 1 不支持直接写入，界面仅保留可联动的四款软件。
      setAdapters((res.adapters ?? []).filter((a) => a.id !== "sai1"));
      try {
        const st = await cp<{ udmWheelSync?: boolean; hsjWheelSync?: boolean; saiWheelSync?: boolean }>("software.settings", {});
        if (typeof st?.udmWheelSync === "boolean") setUdmWheelSync(st.udmWheelSync);
        if (typeof st?.hsjWheelSync === "boolean") setHsjWheelSync(st.hsjWheelSync);
        if (typeof st?.saiWheelSync === "boolean") setSaiWheelSync(st.saiWheelSync);
      } catch {
        /* 旧后端无该设置时保持默认开启 */
      }
    } catch {
      setAdapters([]);
    }
  }, []);

  const toggleUdmWheelSync = async () => {
    if (udmWheelBusy) return;
    setUdmWheelBusy(true);
    const next = !udmWheelSync;
    try {
      const st = await cp<{ udmWheelSync?: boolean }>("software.settings.set", { patch: { udmWheelSync: next } });
      setUdmWheelSync(st?.udmWheelSync ?? next);
      toast("success", next ? "已开启优动漫色轮同步（会模拟点击色轮，可能增加卡顿）" : "已关闭优动漫色轮同步：只同步颜色，不再动色轮");
    } catch (e) {
      toast("error", `切换优动漫色轮同步失败：${errText(e)}`);
    } finally {
      setUdmWheelBusy(false);
    }
  };

  const toggleHsjWheelSync = async () => {
    if (hsjWheelBusy) return;
    setHsjWheelBusy(true);
    const next = !hsjWheelSync;
    try {
      const st = await cp<{ hsjWheelSync?: boolean }>("software.settings.set", { patch: { hsjWheelSync: next } });
      setHsjWheelSync(st?.hsjWheelSync ?? next);
      toast(
        "success",
        next
          ? "已开启画世界 Pro 色轮同步：在软件内停稳后同步色轮"
          : "已关闭画世界 Pro 色轮同步：只同步颜色，不再动色轮"
      );
    } catch (e) {
      toast("error", `切换画世界 Pro 色轮同步失败：${errText(e)}`);
    } finally {
      setHsjWheelBusy(false);
    }
  };

  const toggleSaiWheelSync = async () => {
    if (saiWheelBusy) return;
    setSaiWheelBusy(true);
    const next = !saiWheelSync;
    try {
      const st = await cp<{ saiWheelSync?: boolean }>("software.settings.set", { patch: { saiWheelSync: next } });
      setSaiWheelSync(st?.saiWheelSync ?? next);
      toast("success", next ? "已开启 SAI 2 色轮同步" : "已关闭 SAI 2 色轮同步：只同步颜色，不再刷新色轮");
    } catch (e) {
      toast("error", `切换 SAI 2 色轮同步失败：${errText(e)}`);
    } finally {
      setSaiWheelBusy(false);
    }
  };

  const loadShortcut = useCallback(async () => {
    try {
      const list: HotkeyBinding[] = await api.listShortcuts();
      const row = list.find((s) => s.pluginId === "com.artkit.color-picker" && s.action === "picker.start");
      setShortcut(row?.shortcut ?? "");
      const pal = list.find((s) => s.pluginId === "com.artkit.color-picker" && s.action === "picker.palette");
      setPaletteShortcut(pal?.shortcut ?? "");
    } catch {
      /* ignore */
    }
  }, []);

  // 绘画软件里改前景色 → 同步回取色器当前颜色（双向互通的「软件 → 取色器」方向）。
  const applyExternalChange = useCallback(
    (ch: LinkColorChange | null | undefined) => {
      const c = changeToColor(ch);
      if (!c) return;
      const cur = currentRef.current;
      if (cur && cur.hex.toUpperCase() === c.hex) return;
      // 静默跟随绘画软件前景色：不弹同步颜色提示（拖动软件色轮时高频变化会连续堆叠提示）。
      setCurrent({ r: c.r, g: c.g, b: c.b, hex: c.hex });
    },
    [],
  );

  const pollBusyRef = useRef(false);
  const pollSoftware = useCallback(async () => {
    if (pollBusyRef.current) return;
    pollBusyRef.current = true;
    try {
      const res = await cp<SoftwarePollResult>("software.poll", {});
      if (Array.isArray(res.adapters)) setAdapters(res.adapters.filter((a) => a.id !== "sai1"));
      // 外部颜色变更统一由 link.color 事件处理，避免同一次变化被 poll 返回值与事件各执行一遍。
    } catch {
      await loadSoftware();
    } finally {
      pollBusyRef.current = false;
    }
  }, [loadSoftware, applyExternalChange]);

  useEffect(() => {
    void loadRecent(true);
    void loadSoftware();
    void loadShortcut();
    const off = listen<PickedPayload>(EV_COLOR_PICKED, (e) => {
      const c = e.payload?.color;
      if (!c) return;
      const hex = (e.payload.hex || c.hex || "").toUpperCase();
      setCurrent({ r: c.r, g: c.g, b: c.b, hex });
      setLastApply(e.payload.autoApply ?? null);
      void loadRecent(false);
      // 取色完成事件不再额外触发重型 software.status（内含进程/COM 全量探测），连接列表由 400ms 轻量 poll 自动维护。
    });
    // 后端 software.poll 检测到外部绘画软件改色时广播 link.color。
    const offLink = listen<{ pluginId?: string; event?: string; data?: LinkColorChange }>(EV_PLUGIN_EVENT, (e) => {
      const p = e.payload;
      if (!p || p.pluginId !== "com.artkit.color-picker" || p.event !== "link.color") return;
      applyExternalChange(p.data);
    });
    // 从外部绘画软件切回 ArtKit 时刷新连接状态与最近记录，并立即轮询一次颜色变化。
    const onFocus = () => {
      void pollSoftware();
      void loadRecent(false);
      void loadShortcut();
    };
    // 素材库等其它功能通过消息总线发来的颜色（COLOR_PICKED）会进入最近记录，这里刷新显示。
    const offComm = listen<CommEvent>("artkit://comm-message", (e) => {
      const p = e.payload;
      if (!p || p.targetPluginId !== "com.artkit.color-picker") return;
      if (p.action === "COLOR_PICKED" || p.action === "COLOR_UPDATED") {
        void loadRecent(false);
        const c = (p.payload as { color?: { hex?: string } } | null)?.color;
        if (c?.hex) toast("success", `已收到颜色 ${c.hex.toUpperCase()}`);
      }
    });
    const offShortcuts = listen("artkit://shortcuts-changed", () => void loadShortcut());
    window.addEventListener("focus", onFocus);
    // 颜色反向同步由后端快速监听线程实时推送 link.color；这里低频刷新连接状态。
    const poll = window.setInterval(() => {
      if (document.visibilityState === "visible") void pollSoftware();
    }, 1200);
    return () => {
      window.clearInterval(poll);
      window.removeEventListener("focus", onFocus);
      void off.then((f) => f());
      void offLink.then((f) => f());
      void offComm.then((f) => f());
      void offShortcuts.then((f) => f());
      if (copiedTimer.current) window.clearTimeout(copiedTimer.current);
    };
  }, [loadRecent, loadSoftware, loadShortcut, pollSoftware, applyExternalChange, toast]);

  const openPalette = async () => {
    try {
      await api.paletteOpen();
    } catch (e) {
      toast("error", `打开调色面板失败：${errText(e)}`);
    }
  };

  const connected = adapters.filter(isConnected);
  const labelOf = (id: string) => {
    const a = adapters.find((x) => x.id === id);
    return a ? adapterLabel(a) : id;
  };

  const startPick = async () => {
    if (picking) return;
    setPicking(true);
    try {
      await api.pickerBegin();
    } catch (e) {
      toast("error", `无法开始屏幕取色：${errText(e)}`);
    } finally {
      setPicking(false);
    }
  };

  const copyText = async (text: string, which: "hex" | "rgb") => {
    try {
      await api.copyText(text);
      setCopied(which);
      if (copiedTimer.current) window.clearTimeout(copiedTimer.current);
      copiedTimer.current = window.setTimeout(() => setCopied(null), 1400);
      toast("success", `已复制 ${text}`);
    } catch (e) {
      toast("error", `复制失败：${errText(e)}`);
    }
  };

  /** 把指定颜色复制为兜底，并在有已连接绘画软件时写入其前景色（回读通过才显示已应用）。 */
  const applyColor = async (hex: string) => {
    const hexUp = hex.toUpperCase();
    try {
      await api.copyText(hexUp);
    } catch {
      /* 剪贴板失败不影响写入尝试；结果文案会如实说明 */
    }
    let targets = connected.map((a) => a.id);
    if (!targets.length) {
      // 刚启动的绘画软件可能还没刷新到状态里：立即重新探测一次再决定是否只复制。
      try {
        const st = await cp<SoftwareStatuses>("software.status", {});
        const list = (st.adapters ?? []).filter((a) => a.id !== "sai1");
        setAdapters(list);
        targets = list.filter(isConnected).map((a) => a.id);
      } catch {
        /* keep empty */
      }
    }
    if (!targets.length) {
      toast("success", `已复制 ${hexUp}（未连接绘画软件；请先启动并打开画布）`);
      return;
    }
    if (writingRef.current) return;
    writingRef.current = true;
    setWriting(true);
    try {
      const res = await cp<WriteResult>("software.write", { slot: "fg", color: hexUp, targets });
      const info = describeWrite(hexUp, res, labelOf);
      setLastApply(info);
      if (info.status === "applied") toast("success", info.message || "已写入绘画软件前景色");
      else toast("error", `写入失败：${info.message || "请手动粘贴已复制的 HEX"}`);
      void loadSoftware();
    } catch (e) {
      const msg = `写入失败：${errText(e)}`;
      setLastApply({
        status: "failed",
        applied: false,
        verified: false,
        clipboard: true,
        hex: hexUp,
        message: `${msg}。HEX 已复制到剪贴板。`,
      });
      toast("error", msg);
    } finally {
      writingRef.current = false;
      setWriting(false);
    }
  };

  const selectRecent = (e: HistoryEntry) => {
    setCurrent(fromEntry(e));
    void applyColor(e.hex);
  };

  const installBridge = async (a: AdapterStatus) => {
    if (installing) return;
    setInstalling(a.id);
    try {
      const res = await cp<{ message?: string; note?: string; restartRequired?: boolean }>(installBridgeMethod(a.id), {});
      toast(
        "success",
        a.id === "krita"
          ? res?.message || "ArtKit 桥接已写入 Krita；请完全退出并重新打开 Krita"
          : res?.restartRequired || a.state === "waiting_panel"
            ? `${adapterLabel(a)} 桥接已更新；请完全退出并重启 Photoshop，桥接会在后台自动加载，无需手动打开面板`
            : res?.message || res?.note || `已完成 ${adapterLabel(a)} 桥接操作`,
      );
    } catch (e) {
      toast("error", `安装桥接失败：${errText(e)}`);
    } finally {
      setInstalling(null);
      void loadSoftware();
    }
  };

  const openCspModal = () => {
    setCspError("");
    setCspUrl("");
    setCspOpen(true);
    void loadSoftware();
  };

  const cspScan = async () => {
    if (cspBusy) return;
    setCspBusy("scan");
    setCspError("");
    try {
      await cp("software.connect", { adapter: "csp", scan: true });
      toast("success", "CSP 配对成功，已连接 Companion Mode");
      setCspOpen(false);
      void loadSoftware();
    } catch (e) {
      setCspError(errText(e).replace(/^功能返回错误[:：]\s*/, ""));
      void loadSoftware();
    } finally {
      setCspBusy(null);
    }
  };

  const cspPairUrl = async () => {
    if (cspBusy) return;
    const url = cspUrl.trim();
    if (!url) {
      setCspError("请先粘贴 CSP 配对弹窗里显示的配对链接。");
      return;
    }
    setCspBusy("url");
    setCspError("");
    try {
      await cp("software.connect", { adapter: "csp", url });
      toast("success", "CSP 配对成功，已连接 Companion Mode");
      setCspOpen(false);
      void loadSoftware();
    } catch (e) {
      setCspError(errText(e).replace(/^功能返回错误[:：]\s*/, ""));
      void loadSoftware();
    } finally {
      setCspBusy(null);
    }
  };

  const cspUnpair = async () => {
    if (cspBusy) return;
    setCspBusy("unpair");
    setCspError("");
    try {
      await cp("software.csp.unpair", {});
      toast("success", "已解除 CSP 配对");
      setCspOpen(false);
      void loadSoftware();
    } catch (e) {
      setCspError(errText(e));
    } finally {
      setCspBusy(null);
    }
  };

  const cspReconnect = async () => {
    if (cspBusy) return;
    setCspBusy("reconnect");
    setCspError("");
    try {
      await cp("software.connect", { adapter: "csp" });
      toast("success", "已用保存的配对重新连接 CSP");
      setCspOpen(false);
      void loadSoftware();
    } catch (e) {
      setCspError(
        `${errText(e).replace(/^功能返回错误[:：]\s*/, "")}。如果重新打开 CSP 后一直连不上，请在 CSP 里再次打开「连接智能手机」的二维码并重新扫描配对。`,
      );
    } finally {
      setCspBusy(null);
    }
  };

  const applyView = describeApply(lastApply);
  const hex = current?.hex ?? "#000000";
  const rgb = current ? rgbText(current.r, current.g, current.b) : "0, 0, 0";
  const csp = adapters.find((a) => a.id === "csp");

  return (
    <div
      className={
        embedded
          ? "flex w-full flex-col gap-3"
          : "mx-auto flex h-full w-full max-w-[580px] flex-col gap-4 overflow-y-auto px-5 py-4"
      }
    >
      {/* 主操作：屏幕取色 / 调色面板（仅保留快捷键提示，随设置实时更新） */}
      <div className="space-y-2">
        <Button
          variant="primary"
          fullWidth
          size="lg"
          isPending={picking}
          onPress={() => void startPick()}
          className={(embedded ? "h-12" : "h-14") + " gap-3 rounded-[13px] text-[15px] font-semibold"}
        >
          {picking ? null : <Pipette className="h-5 w-5" strokeWidth={2.2} />}
          {picking ? "正在进入取色模式…" : "屏幕取色"}
          {shortcut && !picking && (
            <Kbd className="ml-1 bg-white/20 font-mono text-[12px] text-accent-foreground">{shortcut}</Kbd>
          )}
        </Button>
        <Button
          variant="secondary"
          fullWidth
          size="lg"
          onPress={() => void openPalette()}
          className={(embedded ? "h-11" : "h-12") + " gap-2.5 rounded-[13px] text-[14.5px] font-semibold"}
        >
          <Palette className="h-[18px] w-[18px]" />
          调色面板
          {paletteShortcut && <Kbd className="ml-1 font-mono text-[12px]">{paletteShortcut}</Kbd>}
        </Button>
      </div>

      {/* 绘画软件：连接状态 + 最近一次写入状态 */}
      <Card className="gap-0 px-4 py-2.5">
        <div className="mb-2 flex items-center justify-between gap-3">
          <span className="text-[12.5px] font-medium text-foreground">绘画软件</span>
          <div className="flex min-w-0 items-center gap-2">
            <span className="truncate text-[11.5px] text-muted">
              {connected.length > 0 ? `已连接：${connected.map(adapterLabel).join("、")}` : "未连接任何绘画软件"}
            </span>
            <Button
              size="sm"
              variant="ghost"
              onPress={() => setGuideOpen(true)}
              className="h-6 shrink-0 px-1.5 text-[11.5px] text-accent"
            >
              怎么连接
            </Button>
          </div>
        </div>
        {adapters.length === 0 ? (
          <div className="py-1 text-[12px] text-muted">正在读取连接状态…</div>
        ) : (
          <ul className="divide-y divide-border">
            {adapters.map((a) => {
              const st = adapterStateText(a);
              const hint = adapterSetupHint(a);
              return (
                <li key={a.id} className="py-1">
                  <div className="flex items-center gap-2">
                    <span className="min-w-0 shrink-0 truncate text-[12.5px] text-foreground">{adapterLabel(a)}</span>
                    {a.version && (
                      <span
                        className="shrink-0 rounded-md border border-border bg-surface-secondary px-1.5 py-0.5 font-mono text-[10.5px] text-muted"
                        title={`${adapterLabel(a)} ${a.version}`}
                      >
                        v{a.version}
                      </span>
                    )}
                    <span
                      className={
                        "min-w-0 flex-1 truncate text-[12px] " +
                        (st.tone === "ok" ? "text-success" : st.tone === "warn" ? "text-warning" : "text-muted")
                      }
                    >
                      {st.text}
                    </span>

                    {a.id === "csp" && !isConnected(a) && (
                      <Button
                        size="sm"
                        variant="secondary"
                        onPress={openCspModal}
                        className="h-7 shrink-0 px-2 text-[11.5px]"
                      >
                        配对
                      </Button>
                    )}
                    {a.id === "udm" && (
                      <Button
                        size="sm"
                        variant="secondary"
                        isDisabled={udmWheelBusy}
                        onPress={() => void toggleUdmWheelSync()}
                        className="h-7 shrink-0 px-2 text-[11.5px]"
                      >
                        色轮同步：{udmWheelSync ? "开" : "关"}
                      </Button>
                    )}
                    {a.id === "sai2" && (
                      <Button
                        size="sm"
                        variant="secondary"
                        isDisabled={saiWheelBusy}
                        onPress={() => void toggleSaiWheelSync()}
                        className="h-7 shrink-0 px-2 text-[11.5px]"
                      >
                        色轮同步：{saiWheelSync ? "开" : "关"}
                      </Button>
                    )}
                    {a.id === "hsjpro" && (
                      <Button
                        size="sm"
                        variant="secondary"
                        isDisabled={hsjWheelBusy}
                        onPress={() => void toggleHsjWheelSync()}
                        className="h-7 shrink-0 px-2 text-[11.5px]"
                      >
                        色轮同步：{hsjWheelSync ? "开" : "关"}
                      </Button>
                    )}
                  </div>
                  {hint && <div className="mt-0.5 text-[11px] leading-4 text-muted">{hint}</div>}
                  {a.id === "udm" && (
                    <div className="mt-0.5 text-[11px] leading-4 text-muted">
                      若出现鼠标跳动、卡住或误触界面，建议关闭色轮同步，只同步颜色。
                    </div>
                  )}
                  {a.id === "sai2" && (
                    <div className="mt-0.5 text-[11px] leading-4 text-muted">
                      若出现色轮不刷新或界面卡顿，建议关闭色轮同步，只同步颜色。
                    </div>
                  )}
                  {a.id === "hsjpro" && (
                    <div className="mt-0.5 text-[11px] leading-4 text-muted">
                      若出现色轮抽搐或误点，建议关闭色轮同步，只同步颜色。
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </Card>

      {/* 连接说明 */}
      <Modal
        open={guideOpen}
        onClose={() => setGuideOpen(false)}
        title="绘画软件连接说明"
        width={560}
        footer={
          <Button variant="secondary" onClick={() => setGuideOpen(false)}>
            知道了
          </Button>
        }
      >
        <div className="space-y-3">
          {GUIDE_ROWS.map((row) => (
            <div key={row.name} className="rounded-lg border border-border bg-surface-secondary px-3 py-2.5">
              <div className="text-[12.5px] font-semibold text-foreground">{row.name}</div>
              <div className="mt-1 text-[12px] leading-5 text-muted">{row.install}</div>
              <div className="mt-0.5 text-[12px] leading-5 text-foreground/80">{row.write}</div>
            </div>
          ))}
          <p className="text-[11.5px] leading-5 text-muted">
            取色器始终会把 HEX 复制到剪贴板作为兜底；只有回读校验一致才会显示「已应用」。
          </p>
        </div>
      </Modal>

      {/* CSP Companion 配对 */}
      <Modal
        open={cspOpen}
        onClose={() => {
          if (!cspBusy) setCspOpen(false);
        }}
        title="连接 Clip Studio Paint"
        width={520}
        footer={
          <div className="flex w-full items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              {(csp?.paired || csp?.state === "paired_idle" || csp?.state === "authentication_failed" || csp?.state === "disconnected") && (
                <>
                  <Button
                    size="sm"
                    variant="secondary"
                    isPending={cspBusy === "reconnect"}
                    isDisabled={!!cspBusy}
                    onPress={() => void cspReconnect()}
                  >
                    {cspBusy === "reconnect" ? "正在重连…" : "重新连接"}
                  </Button>
                  <Button
                    size="sm"
                    variant="danger"
                    isPending={cspBusy === "unpair"}
                    isDisabled={!!cspBusy}
                    onPress={() => void cspUnpair()}
                  >
                    {cspBusy === "unpair" ? null : "解除配对"}
                  </Button>
                </>
              )}
            </div>
            <Button variant="secondary" isDisabled={!!cspBusy} onClick={() => setCspOpen(false)}>
              关闭
            </Button>
          </div>
        }
      >
        <div className="space-y-4 text-[12.5px] leading-5">
          <ol className="list-decimal space-y-1 pl-5 text-muted">
            <li>在 CSP 顶部命令栏点击「连接智能手机」，让二维码弹窗保持显示在屏幕上。</li>
            <li>点击下面「扫描屏幕二维码并连接」，ArtKit 会捕获屏幕并完成局域网配对。</li>
            <li>若扫码受遮挡或多屏影响，把 CSP 的配对链接粘贴到下方输入框，再点「用链接连接」。</li>
            <li>配对成功后关闭 CSP 的二维码弹窗，新建或打开一张画布即可取色回写。</li>
          </ol>

          <Button
            variant="primary"
            fullWidth
            isPending={cspBusy === "scan"}
            isDisabled={!!cspBusy}
            onPress={() => void cspScan()}
          >
            {cspBusy === "scan" ? "正在扫描屏幕二维码…" : "扫描屏幕二维码并连接"}
          </Button>

          <div className="space-y-2">
            <div className="text-[12px] font-medium text-foreground">无法扫码时：粘贴配对链接</div>
            <Input
              aria-label="CSP 配对链接"
              variant="secondary"
              value={cspUrl}
              onChange={(e) => setCspUrl(e.target.value)}
              placeholder="https://companion.clip-studio.com/...?s=..."
              className="w-full font-mono text-[12px]"
            />
            <Button
              variant="secondary"
              isPending={cspBusy === "url"}
              isDisabled={!!cspBusy}
              onPress={() => void cspPairUrl()}
            >
              {cspBusy === "url" ? "正在连接…" : "用链接连接"}
            </Button>
          </div>

          {cspError && (
            <Alert status="danger">
              <Alert.Indicator />
              <Alert.Content>
                <Alert.Description>{cspError}</Alert.Description>
              </Alert.Content>
            </Alert>
          )}

          <div className="rounded-lg bg-surface-secondary px-3 py-2 text-[11.5px] leading-5 text-muted">
            当前状态：{csp ? adapterStateText(csp).text : "未读取"}。
            CSP 5.1 及以上没有可用的内存同步，必须使用 Companion（连接智能手机）配对。
          </div>
        </div>
      </Modal>
    </div>
  );
}
