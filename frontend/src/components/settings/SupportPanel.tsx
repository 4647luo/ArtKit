import { useCallback, useEffect, useRef, useState } from "react";
import { Heart } from "lucide-react";
import { api, errText } from "@/lib/api";
import { Group } from "@/components/SettingsUI";
import {
  emptyBoards,
  formatSupporterMonth,
  loadSupporterCache,
  loadSupporterUrl,
  parseSupporterBoards,
  saveSupporterCache,
  saveSupporterUrl,
  supporterUrlCandidates,
  type SupporterBoards,
} from "@/lib/supporters";

/**
 * 赞赏页：左侧赞赏码 + 右侧本月榜/全部榜。
 * 数据由表格维护后导出 CSV/TSV 或 JSON 上传到公开仓库；进入页面或点击页面任意位置时同步一次，
 * 成功结果缓存在本地，失败时继续显示上次缓存。列表按表格原始顺序展示，不显示排名和金额。
 */
export function SupportPanel({ active }: { active: boolean }) {
  const [supportersUrl] = useState<string>(() => loadSupporterUrl());
  const [supporterBoards, setSupporterBoards] = useState<SupporterBoards>(
    () => loadSupporterCache(loadSupporterUrl())?.boards ?? emptyBoards(),
  );
  const [supporterTab, setSupporterTab] = useState<"monthly" | "total">("total");
  const [, setSupportersUpdatedAt] = useState<number>(
    () => loadSupporterCache(loadSupporterUrl())?.updatedAt ?? 0,
  );
  const [supportersBusy, setSupportersBusy] = useState(false);
  const [supportersError, setSupportersError] = useState("");
  const supportersLoadedUrlRef = useRef("");
  const supportersReqRef = useRef(0);
  const supportersBusyRef = useRef(false);

  const refreshSupporters = useCallback(async (urlOverride?: string) => {
    const target = (urlOverride ?? supportersUrl).trim();
    if (!target) {
      setSupportersError("还没有配置名单链接；当前显示本地缓存名单。");
      return;
    }
    const reqId = ++supportersReqRef.current;
    supportersBusyRef.current = true;
    setSupportersBusy(true);
    setSupportersError("");
    try {
      const candidates = supporterUrlCandidates(target);
      let lastError: unknown = null;
      let boards: SupporterBoards | null = null;
      for (const candidate of candidates) {
        if (reqId !== supportersReqRef.current) return;
        try {
          const raw = await api.fetchPublicText(candidate);
          if (reqId !== supportersReqRef.current) return;
          const parsed = parseSupporterBoards(raw);
          if (parsed.monthly.length === 0 && parsed.total.length === 0) {
            lastError = new Error("链接里没有解析到名单，请检查表格格式（昵称/金额/日期，或 榜单/排名/昵称/金额/月份）");
            continue;
          }
          boards = parsed;
          break;
        } catch (e) {
          lastError = e;
        }
      }
      if (reqId !== supportersReqRef.current) return;
      if (!boards) {
        throw lastError instanceof Error ? lastError : new Error(String(lastError ?? "获取远程名单失败"));
      }
      const updatedAt = Date.now();
      const names: string[] = [];
      const seen = new Set<string>();
      for (const e of [...boards.total, ...boards.monthly]) {
        const key = e.name.toLocaleLowerCase();
        if (!e.name || seen.has(key)) continue;
        seen.add(key);
        names.push(e.name);
      }
      setSupporterBoards(boards);
      setSupportersUpdatedAt(updatedAt);
      saveSupporterCache({ url: target, names, boards, updatedAt });
      saveSupporterUrl(target);
    } catch (e) {
      if (reqId !== supportersReqRef.current) return;
      const msg = errText(e);
      if (/404|not\s*found/i.test(msg)) {
        setSupportersError("仓库里还没有 supporters.csv 名单文件，上传表格后点击本页即可同步。");
      } else {
        setSupportersError(`刷新失败，继续显示上次名单：${msg}`);
      }
    } finally {
      if (reqId === supportersReqRef.current) {
        supportersBusyRef.current = false;
        setSupportersBusy(false);
      }
    }
  }, [supportersUrl]);

  // 每次进入「赞赏」页刷新一次；离开后重置，保证下次点开再看会重新拉取，不做后台轮询。
  useEffect(() => {
    if (!active) {
      supportersLoadedUrlRef.current = "";
      return;
    }
    const target = supportersUrl.trim();
    if (!target || supportersLoadedUrlRef.current === target) return;
    supportersLoadedUrlRef.current = target;
    void refreshSupporters(target);
  }, [active, supportersUrl, refreshSupporters]);

  const supporterEntries = supporterTab === "monthly" ? supporterBoards.monthly : supporterBoards.total;
  const supporterMonthLabel = formatSupporterMonth(supporterBoards.latestMonth);

  const triggerRefresh = () => {
    if (supportersBusy || supportersBusyRef.current || !supportersUrl.trim()) return;
    void refreshSupporters();
  };

  return (
    <div className="mx-auto flex h-full min-h-0 max-w-[760px]" onClick={triggerRefresh}>
      <div className="grid h-full min-h-0 w-full grid-cols-[280px_minmax(0,1fr)] gap-5">
        <div className="flex h-full min-h-0 flex-col items-center justify-center rounded-[22px] border border-border/60 bg-surface px-5 py-6 text-center shadow-[0_1px_2px_rgba(16,24,40,0.04)]">
          <img
            src="/support-qr.jpg"
            alt="铜锣烧的赞赏码"
            className="h-[240px] w-[240px] rounded-2xl border border-border/60 bg-white object-contain shadow-sm"
            draggable={false}
          />
          <div className="mt-4 flex items-center gap-2 text-[16px] font-semibold text-foreground">
            <Heart className="h-4.5 w-4.5 fill-current text-pink-500" /> 铜锣烧的赞赏码
          </div>
          <div className="mt-1 max-w-[240px] text-[12px] leading-5 text-muted">
            如果铜锣烧工具箱帮到了你，欢迎扫码赞赏，支持后续持续维护与更新。感谢每一份支持。<span className="mt-1.5 block font-medium text-pink-500">各位友友记得备注一下，赞赏的看不到任何信息，感谢支持！</span>
          </div>
        </div>

        <Group
          title="赞赏榜单"
          className="mb-0 flex h-full min-h-0 flex-col"
          bodyClassName="flex min-h-0 flex-1 flex-col overflow-hidden"
        >
          <div className="flex items-center gap-1.5 border-b border-border/60 px-4 py-2.5">
            {(["monthly", "total"] as const).map((tab) => {
              const activeTab = supporterTab === tab;
              const count = tab === "monthly" ? supporterBoards.monthly.length : supporterBoards.total.length;
              return (
                <button
                  key={tab}
                  type="button"
                  onClick={() => setSupporterTab(tab)}
                  className={
                    "inline-flex h-7 items-center gap-1.5 rounded-lg px-3 text-[12px] font-medium transition-colors " +
                    (activeTab ? "bg-accent-soft text-accent" : "text-muted hover:bg-surface-secondary hover:text-foreground")
                  }
                >
                  {tab === "monthly" ? "本月" : "全部"}
                  <span className={"rounded-full px-1.5 py-0.5 text-[10px] " + (activeTab ? "bg-accent/15" : "bg-surface-secondary")}>
                    {count}
                  </span>
                </button>
              );
            })}
            {supporterTab === "monthly" && supporterMonthLabel && (
              <span className="ml-auto text-[11px] text-muted">{supporterMonthLabel}</span>
            )}
          </div>

          <div className="flex items-center gap-2.5 border-b border-border/60 px-7 py-2 text-[11px] text-muted">
            <span className="min-w-0 flex-1">赞赏人员</span>
          </div>

          {supporterEntries.length === 0 ? (
            <div className="flex flex-1 items-center justify-center px-4 py-10 text-center text-[12.5px] leading-6 text-muted">
              <div>
                {supporterTab === "monthly"
                  ? supporterBoards.latestMonth
                    ? `${supporterMonthLabel}还没有赞赏记录，感谢每一份支持。`
                    : "暂无本月赞赏记录，表格里带上「日期」或「月份」后会自动生成。"
                  : "暂无赞赏名单记录，感谢每一份支持。"}
              </div>
            </div>
          ) : (
            <div className="min-h-0 flex-1 space-y-1.5 overflow-y-auto px-4 py-3">
              {supporterEntries.map((entry, index) => {
                return (
                  <div
                    key={`${entry.name}-${index}`}
                    className="flex items-center gap-2.5 rounded-xl border border-border bg-surface-secondary/50 px-3 py-2 text-[12.5px] text-foreground"
                  >
                    <Heart className="h-3.5 w-3.5 shrink-0 text-pink-500" />
                    <span className="min-w-0 flex-1 truncate" title={entry.name}>{entry.name}</span>
                  </div>
                );
              })}
            </div>
          )}

          {supportersError && (
            <div className={"border-t border-border/60 px-4 py-2.5 text-[11.5px] " + (supportersError.includes("还没有 supporters") ? "text-muted" : "text-danger")}>
              {supportersError}
            </div>
          )}
        </Group>
      </div>
    </div>
  );
}