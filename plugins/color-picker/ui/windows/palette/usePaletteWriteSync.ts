// 调色面板写入绘画软件、失败补发、外部改色广播与 60Hz 实时预览同步。
// 从 PaletteWindow 拆出，所有 ref 由调用方持有，行为与原来保持一致。

import { useCallback, useEffect, useRef } from "react";
import type { Dispatch, RefObject, SetStateAction } from "react";
import { api, errText } from "@/plugin-sdk";
import { hexToRgb } from "../../colorMath";
import {
  adapterLabel,
  cp,
  isConnected,
  type AdapterStatus,
  type SoftwareStatuses,
  type WriteResult,
} from "../../cp";
import { writeId } from "./paletteStorage";
import type { ColorSlot } from "./paletteTypes";

export interface PaletteWriteSyncOptions {
  adaptersRef: RefObject<AdapterStatus[]>;
  lastSyncedRef: RefObject<string>;
  hexRef: RefObject<string>;
  activeSlotRef: RefObject<ColorSlot>;
  liveSyncRef: RefObject<boolean>;
  confirmRetryRef: RefObject<{ timer: number | null; attempts: number; key: string }>;
  pendingBroadcastRef: RefObject<{ targetHex: string; slot: ColorSlot; sourceId?: string } | null>;
  broadcastExternalRef: RefObject<(targetHex: string, slot: ColorSlot, sourceId?: string) => void>;
  pushTargetsRef: RefObject<(targetHex: string, slot: ColorSlot, targets: string[]) => void>;
  initialRef: RefObject<boolean>;
  setAdapters: Dispatch<SetStateAction<AdapterStatus[]>>;
  setWriting: Dispatch<SetStateAction<boolean>>;
  setStatus: Dispatch<SetStateAction<string>>;
  hex: string;
  activeSlot: ColorSlot;
  liveSync: boolean;
  connectedLength: number;
}

export function usePaletteWriteSync({
  adaptersRef,
  lastSyncedRef,
  hexRef,
  activeSlotRef,
  liveSyncRef,
  confirmRetryRef,
  pendingBroadcastRef,
  broadcastExternalRef,
  pushTargetsRef,
  initialRef,
  setAdapters,
  setWriting,
  setStatus,
  hex,
  activeSlot,
  liveSync,
  connectedLength,
}: PaletteWriteSyncOptions) {
  const writingRef = useRef(false);
  const pendingWriteRef = useRef<{ hex: string; slot: ColorSlot; onlyTargets?: string[] } | null>(null);
  const writeRef = useRef<(hex: string, slot: ColorSlot, silent?: boolean, onlyTargets?: string[]) => void>(() => undefined);
  const writeToSoftware = useCallback(
    async (targetHex: string, slot: ColorSlot, silent = false, onlyTargets?: string[]) => {
      if (writingRef.current) {
        // 写入进行中：记下最新颜色与槽位，完成后再补写一次，避免连续点击丢失最后一次取色。
        pendingWriteRef.current = { hex: targetHex, slot, onlyTargets: onlyTargets?.length ? onlyTargets.slice() : undefined };
        return;
      }
      let targets = onlyTargets && onlyTargets.length ? onlyTargets.slice() : adaptersRef.current.filter(isConnected).map((a) => a.id);
      if (!targets.length) {
        try {
          const st = await cp<SoftwareStatuses>("software.status", {});
          const list = (st.adapters ?? []).filter((a) => a.id !== "sai1");
          setAdapters(list);
          const connectedIds = list.filter(isConnected).map((a) => a.id);
          targets = onlyTargets && onlyTargets.length ? onlyTargets.filter((id) => connectedIds.includes(id)) : connectedIds;
        } catch {
          /* keep empty */
        }
      }
      if (!targets.length) {
        if (!silent) {
          setStatus("未连接绘画软件");
          try {
            await api.copyText(targetHex);
          } catch {
            /* ignore */
          }
        }
        return;
      }
      const reqKey = `${targetHex}|${slot}`;
      if (!onlyTargets?.length && confirmRetryRef.current.timer !== null && confirmRetryRef.current.key !== reqKey) {
        window.clearTimeout(confirmRetryRef.current.timer);
        confirmRetryRef.current = { timer: null, attempts: 0, key: "" };
      }
      writingRef.current = true;
      setWriting(true);
      const slotName = slot === "bg" ? "背景色" : "前景色";
      try {
        const res = await cp<WriteResult>("software.write", { slot, color: targetHex, targets });
        const labelOf = (id: string) => {
          const a = adaptersRef.current.find((x) => x.id === id);
          return a ? adapterLabel(a) : id;
        };
        previewLastSentRef.current = { hex: targetHex, slot };
        const results = res.results ?? [];
        // CSP 低延迟直写以命令进入 TCP 成功为 ok（status="sent"，verified 由后续回读补全），不应当作失败误报。
        const isAppliedOk = (r: { id?: string; adapterId?: string; ok?: boolean; verified?: boolean }) => !!r.verified || (!!r.ok && (r.id === "csp" || (r as { adapterId?: string }).adapterId === "csp"));
        const verified = results.filter(isAppliedOk);
        const failed = results.filter((r) => !isAppliedOk(r));
        const failedIds = failed.map((r) => writeId(r)).filter((id): id is string => !!id);
        const okNames = verified.map((r) => labelOf(writeId(r))).join("、");
        // 0.1.9 写入竞态保护：写入在途时面板颜色或选中槽位可能已变，旧写入完成后不能把 lastSyncedRef 设为旧色。
        const stillCurrent = activeSlotRef.current === slot && hexRef.current === targetHex;
        // 只有至少有一款软件确认成功才记为已同步；全部失败时保留旧标记，交由下面的有限重试处理。
        if (stillCurrent && verified.length > 0) lastSyncedRef.current = targetHex;
        if (verified.length && !failed.length) {
          if (stillCurrent) {
            setStatus(`已${silent ? "同步" : "写入"}到 ${okNames} ${slotName}`);
          } else if (!silent && !liveSyncRef.current) {
            setStatus(`已写入 ${targetHex} 到 ${okNames} ${slotName}`);
          }
        } else if (verified.length) {
          const reason = failed.map((r) => `${labelOf(writeId(r))}${r.error || r.message ? `：${r.error || r.message}` : "未确认"}`).join("；");
          if (stillCurrent) {
            setStatus(`已同步 ${okNames}；失败：${reason}`);
          } else if (!silent && !liveSyncRef.current) {
            setStatus(`已写入 ${targetHex} 到 ${okNames}；失败：${reason}`);
          }
        } else if (!silent) {
          const reason = failed.map((r) => `${labelOf(writeId(r))}${r.error || r.message ? `：${r.error || r.message}` : "未确认写入成功"}`).join("；");
          setStatus(`写入失败：${reason || "绘画软件未确认写入"}`);
        }
        // 单家软件偶发失败（如画世界 Pro 面板点击被 Qt 吞掉）时，只针对失败适配器补发最多 2 次，
        // 不阻塞其他已成功软件，也不会无限循环；若用户已改色则直接取消。
        if (stillCurrent && failedIds.length > 0) {
          const attemptsNow = confirmRetryRef.current.key === reqKey ? confirmRetryRef.current.attempts : 0;
          if (confirmRetryRef.current.timer !== null) {
            window.clearTimeout(confirmRetryRef.current.timer);
            confirmRetryRef.current.timer = null;
          }
          if (attemptsNow < 2) {
            const nextAttempt = attemptsNow + 1;
            const timer = window.setTimeout(() => {
              confirmRetryRef.current.timer = null;
              if (hexRef.current === targetHex && activeSlotRef.current === slot) {
                writeRef.current(targetHex, slot, silent, failedIds);
              } else {
                confirmRetryRef.current = { timer: null, attempts: 0, key: "" };
              }
            }, 240);
            confirmRetryRef.current = { timer, attempts: nextAttempt, key: reqKey };
          } else {
            confirmRetryRef.current = { timer: null, attempts: 0, key: "" };
          }
        } else if (!failedIds.length) {
          if (confirmRetryRef.current.timer !== null) {
            window.clearTimeout(confirmRetryRef.current.timer);
          }
          confirmRetryRef.current = { timer: null, attempts: 0, key: "" };
        }
      } catch (e) {
        if (!silent) setStatus(`写入失败：${errText(e)}`);
      } finally {
        writingRef.current = false;
        setWriting(false);
        // 实时同步模式优先补写当前选中槽位的最新颜色；手动模式只补写明确请求的目标。
        const current = hexRef.current;
        const curSlot = activeSlotRef.current;
        const requested = pendingWriteRef.current;
        pendingWriteRef.current = null;
        const changedDuring = current !== targetHex || curSlot !== slot;
        const retrying = confirmRetryRef.current.timer !== null;
        let next: { hex: string; slot: ColorSlot; onlyTargets?: string[] } | null = null;
        // 只有写入期间用户改了颜色才兜底补写最新值；同一颜色失败由上面的有限重试处理，
        // 避免“全失败→立即无限重发”循环。
        if (!retrying && liveSyncRef.current && changedDuring && current !== lastSyncedRef.current) {
          next = { hex: current, slot: curSlot };
        } else if (requested && !(requested.hex === targetHex && requested.slot === slot)) {
          next = requested;
        }
        if (next) {
          const target = next;
          window.setTimeout(() => writeRef.current(target.hex, target.slot, silent, target.onlyTargets), 20);
        }
        // 写入期间收到的外部软件改色广播：只在面板仍显示该颜色时补发最新一次。
        const pendingBroadcast = pendingBroadcastRef.current;
        pendingBroadcastRef.current = null;
        if (pendingBroadcast && hexRef.current === pendingBroadcast.targetHex && activeSlotRef.current === pendingBroadcast.slot) {
          window.setTimeout(() => broadcastExternalRef.current(pendingBroadcast.targetHex, pendingBroadcast.slot, pendingBroadcast.sourceId), 0);
        }
      }
    },
    [],
  );
  writeRef.current = writeToSoftware;
  pushTargetsRef.current = (targetHex: string, slot: ColorSlot, targets: string[]) => {
    if (!targets.length) return;
    writeRef.current(targetHex, slot, true, targets);
  };

  // 外部软件改色后：把调色面板的新颜色写入其余已连接的软件，实现“任意软件改色 → 调色面板 → 所有打开软件”。
  // 写入目标排除来源适配器，避免把同一颜色回写触发回声；其余软件由后端回声表/seen 过滤自有写入。
  broadcastExternalRef.current = (targetHex: string, slot: ColorSlot, sourceId?: string) => {
    const others = adaptersRef.current.filter((a) => isConnected(a) && a.id !== sourceId).map((a) => a.id);
    if (!others.length) return;
    if (writingRef.current) {
      // 写入进行中：只保留最新一次外部广播，写入结束后由 finally 统一补发，避免旧色覆盖新色。
      pendingBroadcastRef.current = { targetHex, slot, sourceId };
      return;
    }
    writeRef.current(targetHex, slot, true, others);
  };

  // 实时预览：预览写 (`preview: true`) 走 ColorLane 单槽最新值覆盖通道，完成驱动合并（最多 2 个在途），
  // 拖动色轮/滑块时目标软件实时跟随，不再被 120ms 纯 trailing 防抖压成每次拖拽只更新 1~2 次。
  // 最终确认仍在停顿 160ms 后走 `preview: false` 可靠队列（FIFO 不合并、回读校验、包含 hsjpro）。
  const previewInFlightRef = useRef(0);
  const previewPendingRef = useRef<{ hex: string; slot: ColorSlot } | null>(null);
  const previewLastSentRef = useRef<{ hex: string; slot: ColorSlot } | null>(null);
  const previewPumpRef = useRef<() => void>(() => undefined);
  previewPumpRef.current = () => {
    if (previewInFlightRef.current >= 2) return;
    const next = previewPendingRef.current;
    if (!next) return;
    const last = previewLastSentRef.current;
    if (last && last.hex === next.hex && last.slot === next.slot) {
      previewPendingRef.current = null;
      return;
    }
    previewPendingRef.current = null;
    previewLastSentRef.current = next;
    // 画世界 Pro 已改为 QColor 内存直写，可与其它适配器一起参与 60Hz 实时预览。
    const targets = adaptersRef.current
      .filter((a) => isConnected(a) && a.id !== "sai1")
      .map((a) => a.id);
    if (!targets.length) return;
    previewInFlightRef.current += 1;
    cp("software.write", {
      slot: next.slot,
      color: hexToRgb(next.hex),
      preview: true,
      targets,
    })
      .catch(() => undefined)
      .finally(() => {
        previewInFlightRef.current = Math.max(0, previewInFlightRef.current - 1);
        previewPumpRef.current();
      });
  };

  // 用户主动改色后：立即发实时预览（不阻塞 UI），160ms 无新变化后再发可靠确认；初始挂载颜色不主动写软件。
  useEffect(() => {
    if (initialRef.current || !liveSync || !connectedLength) return;
    if (lastSyncedRef.current === hex) return;
    previewPendingRef.current = { hex, slot: activeSlot };
    previewPumpRef.current();
    const t = window.setTimeout(() => {
      void writeToSoftware(hex, activeSlot, true);
    }, 160);
    return () => window.clearTimeout(t);
  }, [hex, activeSlot, liveSync, connectedLength, writeToSoftware]);


  return { writeToSoftware };
}
