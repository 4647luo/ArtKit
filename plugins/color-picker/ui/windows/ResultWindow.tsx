// 极简取色结果面板（独立小窗，HeroUI Button / Chip）：色块、HEX/RGB、剪贴板结果、自动应用到绘画软件的状态。
// 由宿主在确认取色后显示（320×212，WS_EX_NOACTIVATE 不抢焦点），8 秒后自动收起；鼠标悬停时暂停倒计时。

import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Button, Chip } from "@heroui/react";
import { Check, Copy, Send, X } from "lucide-react";
import { api } from "@/plugin-sdk";
import { applyTheme } from "@/plugin-sdk";
import {
  adapterLabel,
  cp,
  describeApply,
  isConnected,
  rgbText,
  type AdapterStatus,
  type ApplyTone,
  type SoftwareStatuses,
  type WriteResult,
} from "../cp";
import { textOn } from "@/plugin-sdk";
import type { PickedPayload } from "@/plugin-sdk";

const EV_RESULT_SHOW = "artkit://result-show";
const AUTO_HIDE_MS = 8000;

interface OutcomeNote {
  tone: "ok" | "info" | "error";
  text: string;
}

const CHIP_COLOR: Record<ApplyTone, "success" | "warning" | "danger" | "default"> = {
  ok: "success",
  warn: "warning",
  error: "danger",
  muted: "default",
};

export function ResultWindow() {
  const [picked, setPicked] = useState<PickedPayload | null>(null);
  const [adapters, setAdapters] = useState<AdapterStatus[]>([]);
  const [copied, setCopied] = useState<"hex" | "rgb" | null>(null);
  const [sending, setSending] = useState(false);
  const [note, setNote] = useState<OutcomeNote | null>(null);
  const timerRef = useRef<number | null>(null);
  const hoverRef = useRef(false);
  const copiedTimer = useRef<number | null>(null);

  const hide = useCallback(() => {
    if (timerRef.current) window.clearTimeout(timerRef.current);
    void api.resultHide().catch(() => undefined);
  }, []);

  const armTimer = useCallback(() => {
    if (timerRef.current) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => {
      if (hoverRef.current) armTimer();
      else hide();
    }, AUTO_HIDE_MS);
  }, [hide]);

  const loadSoftware = useCallback(async () => {
    try {
      const res = await cp<SoftwareStatuses>("software.status", {});
      setAdapters(res.adapters ?? []);
    } catch {
      setAdapters([]);
    }
  }, []);

  const applyPayload = useCallback((p: PickedPayload) => {
    if (p?.theme) applyTheme(p.theme);
    setPicked(p);
    setCopied(null);
    setNote(null);
    armTimer();
    // 只有自动应用没有成功时才需要知道哪些软件可用作手动重试。
    if (p?.autoApply?.status !== "applied") void loadSoftware();
  }, [armTimer, loadSoftware]);

  useEffect(() => {
    let cancelled = false;
    const off = listen<PickedPayload>(EV_RESULT_SHOW, (e) => {
      applyPayload(e.payload);
    });
    // 结果窗口按需创建：窗口可能晚于 result-show 事件挂载，主动取回最近一次载荷。
    void api.resultPickup().then((p) => {
      if (!cancelled && p) applyPayload(p);
    }).catch(() => undefined);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") hide();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      cancelled = true;
      window.removeEventListener("keydown", onKey);
      void off.then((f) => f());
      if (timerRef.current) window.clearTimeout(timerRef.current);
      if (copiedTimer.current) window.clearTimeout(copiedTimer.current);
    };
  }, [applyPayload, hide]);

  const copy = async (text: string, which: "hex" | "rgb") => {
    try {
      await api.copyText(text);
      setCopied(which);
      if (copiedTimer.current) window.clearTimeout(copiedTimer.current);
      copiedTimer.current = window.setTimeout(() => setCopied(null), 1400);
    } catch {
      /* ignore */
    }
  };

  const connected = adapters.filter(isConnected);
  const labelOf = (id: string) => {
    const a = adapters.find((x) => x.id === id);
    return a ? adapterLabel(a) : id;
  };

  const retryApply = async () => {
    const hex = picked?.hex;
    if (!hex || sending || !connected.length) return;
    setSending(true);
    setNote(null);
    try {
      const res = await cp<WriteResult>("software.write", { slot: "fg", color: hex, targets: connected.map((a) => a.id) });
      const results = res.results ?? [];
      const idOf = (r: { adapter?: string; adapterId?: string; id?: string }) => r.adapter ?? r.adapterId ?? r.id ?? "";
      const verified = results.filter((r) => r.verified);
      const failed = results.filter((r) => !verified.includes(r));
      if (verified.length && !failed.length) {
        setNote({ tone: "ok", text: `已应用到 ${verified.map((r) => labelOf(idOf(r))).join("、")} 前景色` });
      } else if (verified.length) {
        setNote({ tone: "info", text: `已应用到 ${verified.map((r) => labelOf(idOf(r))).join("、")}；其余失败或未确认` });
      } else if (failed.length) {
        setNote({ tone: "error", text: `应用失败：${failed.map((r) => `${labelOf(idOf(r))}${r.error || r.message ? `（${r.error || r.message}）` : ""}`).join("、")}` });
      } else {
        setNote({ tone: "info", text: "没有可写入的绘画软件" });
      }
    } catch (e) {
      setNote({ tone: "error", text: `发送失败：${typeof e === "string" ? e : String(e)}` });
    } finally {
      setSending(false);
    }
  };

  if (!picked) return null;
  const c = picked.color;
  const hex = (picked.hex || c.hex).toUpperCase();
  const rgb = rgbText(c.r, c.g, c.b);
  const fg = textOn(hex);
  const applyView = describeApply(picked.autoApply);
  const showRetry = !!applyView && applyView.tone !== "ok" && connected.length > 0;

  return (
    <div
      className="flex h-screen w-screen flex-col gap-2 overflow-hidden bg-surface p-3.5 text-foreground"
      onMouseEnter={() => {
        hoverRef.current = true;
      }}
      onMouseLeave={() => {
        hoverRef.current = false;
        armTimer();
      }}
    >
      <div className="flex items-center gap-3">
        <div className="flex h-[64px] w-[64px] shrink-0 items-center justify-center rounded-xl border border-border shadow-inner" style={{ background: hex, color: fg }}>
          <span className="font-mono text-[11px] font-semibold opacity-80">HEX</span>
        </div>
        <div className="min-w-0 flex-1">
          <div className="font-mono text-[24px] font-semibold leading-7 tracking-wide">{hex}</div>
          <div className="font-mono text-[12.5px] text-muted">RGB {rgb}</div>
          <div className="mt-0.5 text-[11.5px] text-muted">{picked.copied ? "HEX 已复制到剪贴板" : "未能自动复制 HEX，请点击下方按钮"}</div>
        </div>
        <Button
          isIconOnly
          size="sm"
          variant="ghost"
          aria-label="关闭 (Esc)"
          onPress={hide}
          className="h-7 w-7 min-w-7 self-start text-muted"
        >
          <X className="h-3.5 w-3.5" />
        </Button>
      </div>

      {applyView && (
        <div className="flex items-start gap-2 rounded-lg bg-surface-secondary px-2.5 py-1.5 text-[12px] leading-4">
          <Chip size="sm" variant="soft" color={CHIP_COLOR[applyView.tone]} className="shrink-0 text-[10.5px]">{applyView.badge}</Chip>
          <div className="min-w-0 flex-1">
            <div className="truncate font-medium text-foreground" title={applyView.title}>{applyView.title}</div>
            {applyView.detail && applyView.detail !== applyView.title && (
              <div className="mt-0.5 line-clamp-2 text-[11px] text-muted" title={applyView.detail}>{applyView.detail}</div>
            )}
          </div>
        </div>
      )}

      {note && (
        <div className={"truncate text-[11.5px] leading-4 " + (note.tone === "ok" ? "text-success" : note.tone === "error" ? "text-danger" : "text-muted")} title={note.text}>
          {note.text}
        </div>
      )}

      <div className="mt-auto flex items-center gap-2">
        <Button
          size="sm"
          variant="secondary"
          fullWidth
          className="h-8 min-w-0 gap-1 px-2 text-[12.5px]"
          onPress={() => void copy(hex, "hex")}
        >
          {copied === "hex" ? <Check className="h-3.5 w-3.5 text-success" /> : <Copy className="h-3.5 w-3.5" />}
          复制 HEX
        </Button>
        <Button
          size="sm"
          variant="secondary"
          fullWidth
          className="h-8 min-w-0 gap-1 px-2 text-[12.5px]"
          onPress={() => void copy(`rgb(${rgb})`, "rgb")}
        >
          {copied === "rgb" ? <Check className="h-3.5 w-3.5 text-success" /> : <Copy className="h-3.5 w-3.5" />}
          复制 RGB
        </Button>
        {showRetry && (
          <Button
            size="sm"
            variant="primary"
            fullWidth
            isPending={sending}
            className="h-8 min-w-0 gap-1 px-2 text-[12.5px]"
            onPress={() => void retryApply()}
          >
            {sending ? null : <Send className="h-3.5 w-3.5" />}
            {sending ? "发送中…" : "重试应用"}
          </Button>
        )}
      </div>
    </div>
  );
}