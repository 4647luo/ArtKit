// 自动保存：识别六款绘画软件 + 自定义程序，按间隔模拟保存快捷键（默认 Ctrl+S）。
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, CheckCircle2, Clock, Play, Plus, RefreshCw, Save, Trash2 } from "lucide-react";
import { api } from "@/plugin-sdk";

const PLUGIN_ID = "com.artkit.auto-save";

type SaveTarget = {
  id: string;
  name: string;
  exe: string;
  enabled: boolean;
  shortcut: string;
  builtin: boolean;
};
type AutoSaveSettings = {
  enabled: boolean;
  intervalMinutes: number;
  remindBeforeSave: boolean;
  remindMinutes: number;
  targets: SaveTarget[];
};
type RunningApp = {
  pid: number;
  targetId: string;
  targetName: string;
  exeName: string;
  exePath: string;
  isForeground: boolean;
  windowTitle: string;
};
type LastSave = {
  time: string;
  targetName: string;
  shortcut: string;
  windowTitle: string;
  ok: boolean;
  message: string;
};
type AutoSaveState = {
  ok?: boolean;
  settings?: AutoSaveSettings;
  running?: RunningApp[];
  lastSave?: LastSave | null;
  lastError?: string;
  hint?: string;
};

function formatEpoch(raw?: string): string {
  if (!raw) return "—";
  const n = Number(raw);
  if (!Number.isFinite(n) || n <= 0) return "—";
  return new Date(n * 1000).toLocaleString("zh-CN", { hour12: false });
}

function Toggle({ checked, onChange, label }: { checked: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
      className={
        "relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors " +
        (checked ? "bg-accent" : "bg-border")
      }
    >
      <span
        className={
          "block h-4.5 w-4.5 rounded-full bg-white shadow-sm transition-transform " +
          (checked ? "translate-x-[22px]" : "translate-x-[3px]")
        }
        style={{ width: 18, height: 18 }}
      />
    </button>
  );
}

export function AutoSaveView() {
  const [state, setState] = useState<AutoSaveState | null>(null);
  const [draft, setDraft] = useState<AutoSaveSettings | null>(null);
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState(false);
  const [savingNow, setSavingNow] = useState(false);
  const [message, setMessage] = useState<{ kind: "ok" | "err"; text: string } | null>(null);
  const [newName, setNewName] = useState("");
  const [newExe, setNewExe] = useState("");
  const [newShortcut, setNewShortcut] = useState("Ctrl+S");
  const aliveRef = useRef(true);

  const load = useCallback(async (keepDraft = false) => {
    try {
      const s = await api.pluginInvoke<AutoSaveState>(PLUGIN_ID, "autosave.state", {});
      if (!aliveRef.current) return;
      setState(s ?? null);
      if (!keepDraft) {
        setDraft(s?.settings ? JSON.parse(JSON.stringify(s.settings)) : null);
        setDirty(false);
      }
    } catch (e) {
      if (aliveRef.current) setMessage({ kind: "err", text: e instanceof Error ? e.message : "读取自动保存状态失败" });
    }
  }, []);

  useEffect(() => {
    aliveRef.current = true;
    void load();
    const timer = window.setInterval(() => void load(true), 2500);
    return () => {
      aliveRef.current = false;
      window.clearInterval(timer);
    };
  }, [load]);

  const runningByTarget = useMemo(() => {
    const map = new Map<string, RunningApp[]>();
    for (const r of state?.running ?? []) {
      const list = map.get(r.targetId) ?? [];
      list.push(r);
      map.set(r.targetId, list);
    }
    return map;
  }, [state?.running]);

  const patchDraft = (updater: (d: AutoSaveSettings) => void) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const next = JSON.parse(JSON.stringify(prev)) as AutoSaveSettings;
      updater(next);
      return next;
    });
    setDirty(true);
    setMessage(null);
  };

  const saveSettings = async () => {
    if (!draft || busy) return;
    setBusy(true);
    setMessage(null);
    try {
      const s = await api.pluginInvoke<AutoSaveState>(PLUGIN_ID, "autosave.settings.set", draft);
      if (s?.settings) setDraft(JSON.parse(JSON.stringify(s.settings)));
      setState((prev) => ({ ...(prev ?? {}), ...s }));
      setDirty(false);
      setMessage({ kind: "ok", text: "设置已保存，自动保存计时已重新开始。" });
    } catch (e) {
      setMessage({ kind: "err", text: e instanceof Error ? e.message : "保存设置失败" });
    } finally {
      setBusy(false);
    }
  };

  const saveNow = async () => {
    if (savingNow) return;
    setSavingNow(true);
    setMessage(null);
    try {
      if (dirty) await saveSettings();
      const r = await api.pluginInvoke<{ state?: AutoSaveState; save?: LastSave }>(PLUGIN_ID, "autosave.saveNow", {});
      if (r?.state) setState(r.state);
      setMessage({
        kind: r?.save?.ok ? "ok" : "err",
        text: r?.save?.message ?? "已发送保存快捷键",
      });
    } catch (e) {
      setMessage({ kind: "err", text: e instanceof Error ? e.message : "立即保存失败" });
    } finally {
      setSavingNow(false);
    }
  };

  const addCustom = () => {
    const name = newName.trim();
    const exe = newExe.trim();
    const shortcut = newShortcut.trim() || "Ctrl+S";
    if (!name || !exe) {
      setMessage({ kind: "err", text: "请填写自定义软件的名称和程序名（例如 MyPaint.exe）或完整 exe 路径。" });
      return;
    }
    patchDraft((d) => {
      d.targets.push({
        id: `custom-${Date.now()}`,
        name,
        exe,
        enabled: true,
        shortcut,
        builtin: false,
      });
    });
    setNewName("");
    setNewExe("");
    setNewShortcut("Ctrl+S");
  };

  if (!draft) {
    return (
      <div className="flex h-full items-center justify-center text-[13px] text-muted">
        <RefreshCw className="mr-2 h-4 w-4 animate-spin" />
        正在读取自动保存设置…
      </div>
    );
  }

  const targets = draft.targets;
  const customTargets = targets.filter((t) => !t.builtin);
  const lastSave = state?.lastSave;
  const runningCount = state?.running?.length ?? 0;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-center gap-3 border-b border-border/60 px-6 py-4">
        <div className="grid h-10 w-10 place-items-center rounded-xl bg-accent/15 text-accent">
          <Save className="h-5 w-5" />
        </div>
        <div className="min-w-0 flex-1">
          <div className="text-[16px] font-semibold text-foreground">自动保存</div>
          <div className="truncate text-[12px] text-muted">
            自动识别六款绘画软件和自定义程序，按间隔模拟按下保存快捷键（默认 Ctrl+S）。
          </div>
        </div>
        <button
          type="button"
          onClick={() => void saveNow()}
          disabled={savingNow}
          className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-border bg-surface px-3 text-[12.5px] text-foreground transition-colors hover:border-accent/60 disabled:opacity-50"
        >
          <Play className="h-3.5 w-3.5" />
          {savingNow ? "发送中…" : "立即保存一次"}
        </button>
        <button
          type="button"
          onClick={() => void load()}
          className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-border bg-surface px-3 text-[12.5px] text-foreground transition-colors hover:border-accent/60"
        >
          <RefreshCw className="h-3.5 w-3.5" />
          刷新
        </button>
      </div>

      <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-6 py-5">
        <section className="rounded-2xl border border-border bg-surface p-4">
          <div className="flex flex-wrap items-center gap-4">
            <div className="flex items-center gap-3">
              <Toggle
                checked={draft.enabled}
                onChange={(v) => patchDraft((d) => { d.enabled = v; })}
                label="自动保存开关"
              />
              <div>
                <div className="text-[14px] font-medium text-foreground">启用自动保存</div>
                <div className="text-[12px] text-muted">
                  {draft.enabled ? "已开启：到达间隔且目标软件位于前台并打开文档时，自动模拟保存快捷键。" : "已关闭：不会发送任何按键。"}
                </div>
              </div>
            </div>
            <div className="flex items-center gap-2">
              <Clock className="h-4 w-4 text-muted" />
              <span className="text-[12.5px] text-foreground">每隔</span>
              <input
                type="number"
                min={1}
                max={240}
                value={draft.intervalMinutes}
                onChange={(e) => patchDraft((d) => { d.intervalMinutes = Math.max(1, Math.min(240, Number(e.target.value) || 1)); })}
                className="h-8 w-[68px] rounded-lg border border-border bg-surface-secondary px-2 text-center text-[12.5px] text-foreground outline-none focus:border-accent/60"
              />
              <span className="text-[12.5px] text-foreground">分钟保存一次</span>
            </div>
            <div className="flex items-center gap-2">
              <Toggle
                checked={draft.remindBeforeSave !== false}
                onChange={(v) => patchDraft((d) => { d.remindBeforeSave = v; if (d.remindMinutes == null) d.remindMinutes = 2; })}
                label="保存前提醒"
              />
              <span className="text-[12.5px] text-foreground">提前</span>
              <input
                type="number"
                min={1}
                max={60}
                disabled={draft.remindBeforeSave === false}
                value={draft.remindMinutes ?? 2}
                onChange={(e) => patchDraft((d) => { d.remindMinutes = Math.max(1, Math.min(60, Number(e.target.value) || 1)); })}
                className="h-8 w-[60px] rounded-lg border border-border bg-surface-secondary px-2 text-center text-[12.5px] text-foreground outline-none focus:border-accent/60 disabled:opacity-50"
              />
              <span className="text-[12.5px] text-foreground">分钟右下角提醒</span>
            </div>
            <div className="ml-auto flex items-center gap-2 text-[12px] text-muted">
              <span className={"inline-flex items-center gap-1.5 " + (runningCount > 0 ? "text-emerald-600 dark:text-emerald-400" : "")}>
                <span className={"h-2 w-2 rounded-full " + (runningCount > 0 ? "bg-emerald-500" : "bg-muted/40")} />
                {runningCount > 0 ? `已检测到 ${runningCount} 个目标软件在运行` : "当前没有目标软件在运行"}
              </span>
            </div>
          </div>
          <div className="mt-3 rounded-xl border border-border/60 bg-surface-secondary px-3 py-2 text-[12px] leading-relaxed text-muted">
            {state?.hint ?? "自动保存会向目标软件窗口发送其保存快捷键（默认 Ctrl+S，等同于用户手动按下）；只在目标软件位于前台且打开了文档时触发，不会抢焦点。"}
          </div>
        </section>

        <section className="rounded-2xl border border-border bg-surface">
          <div className="flex items-center justify-between border-b border-border/60 px-4 py-3">
            <div>
              <div className="text-[14px] font-medium text-foreground">识别的绘画软件</div>
              <div className="text-[12px] text-muted">六款软件自动识别；可单独启用/停用，并为每个软件指定保存快捷键。</div>
            </div>
          </div>
          <div className="divide-y divide-border/60">
            {targets.filter((t) => t.builtin).map((t) => {
              const running = runningByTarget.get(t.id) ?? [];
              const fg = running.some((r) => r.isForeground);
              return (
                <div key={t.id} className="flex flex-wrap items-center gap-3 px-4 py-3">
                  <Toggle
                    checked={t.enabled}
                    onChange={(v) => patchDraft((d) => { const x = d.targets.find((it) => it.id === t.id); if (x) x.enabled = v; })}
                    label={`${t.name} 自动保存开关`}
                  />
                  <div className="min-w-[140px] flex-1">
                    <div className="text-[13px] font-medium text-foreground">{t.name}</div>
                    <div className="font-mono text-[11px] text-muted">{t.exe.replace(/\|/g, " / ")}</div>
                  </div>
                  <div className="flex items-center gap-2">
                    {running.length > 0 ? (
                      <span className={"rounded-full px-2 py-0.5 text-[11px] " + (fg ? "bg-emerald-500/15 text-emerald-600 dark:text-emerald-400" : "bg-surface-secondary text-muted")}>
                        {fg ? "正在前台运行" : "运行中"}
                      </span>
                    ) : (
                      <span className="rounded-full bg-surface-secondary px-2 py-0.5 text-[11px] text-muted">未运行</span>
                    )}
                    <span className="text-[12px] text-muted">保存快捷键</span>
                    <input
                      value={t.shortcut}
                      onChange={(e) => patchDraft((d) => { const x = d.targets.find((it) => it.id === t.id); if (x) x.shortcut = e.target.value; })}
                      placeholder="Ctrl+S"
                      className="h-8 w-[104px] rounded-lg border border-border bg-surface-secondary px-2 text-center font-mono text-[12px] text-foreground outline-none focus:border-accent/60"
                    />
                  </div>
                </div>
              );
            })}
          </div>
        </section>

        <section className="rounded-2xl border border-border bg-surface">
          <div className="border-b border-border/60 px-4 py-3">
            <div className="text-[14px] font-medium text-foreground">自定义软件</div>
            <div className="text-[12px] text-muted">
              可添加其他绘画/设计软件：填写程序名（如 MyPaint.exe）或完整 exe 路径，以及该软件的保存快捷键（默认 Ctrl+S）。
            </div>
          </div>
          <div className="space-y-2 px-4 py-3">
            {customTargets.map((t) => (
              <div key={t.id} className="flex flex-wrap items-center gap-2 rounded-xl border border-border/60 bg-surface-secondary px-3 py-2">
                <Toggle
                  checked={t.enabled}
                  onChange={(v) => patchDraft((d) => { const x = d.targets.find((it) => it.id === t.id); if (x) x.enabled = v; })}
                  label={`${t.name} 自动保存开关`}
                />
                <input
                  value={t.name}
                  onChange={(e) => patchDraft((d) => { const x = d.targets.find((it) => it.id === t.id); if (x) x.name = e.target.value; })}
                  placeholder="软件名称"
                  className="h-8 w-[130px] rounded-lg border border-border bg-surface px-2 text-[12px] text-foreground outline-none focus:border-accent/60"
                />
                <input
                  value={t.exe}
                  onChange={(e) => patchDraft((d) => { const x = d.targets.find((it) => it.id === t.id); if (x) x.exe = e.target.value; })}
                  placeholder="程序名或完整路径"
                  className="h-8 min-w-[180px] flex-1 rounded-lg border border-border bg-surface px-2 font-mono text-[12px] text-foreground outline-none focus:border-accent/60"
                />
                <input
                  value={t.shortcut}
                  onChange={(e) => patchDraft((d) => { const x = d.targets.find((it) => it.id === t.id); if (x) x.shortcut = e.target.value; })}
                  placeholder="Ctrl+S"
                  className="h-8 w-[100px] rounded-lg border border-border bg-surface px-2 text-center font-mono text-[12px] text-foreground outline-none focus:border-accent/60"
                />
                <button
                  type="button"
                  aria-label={`删除自定义软件 ${t.name}`}
                  onClick={() => patchDraft((d) => { d.targets = d.targets.filter((it) => it.id !== t.id); })}
                  className="grid h-8 w-8 place-items-center rounded-lg border border-border text-muted transition-colors hover:border-danger/50 hover:text-danger"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </button>
              </div>
            ))}
            <div className="flex flex-wrap items-center gap-2 pt-1">
              <input
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                placeholder="软件名称（如 MyPaint）"
                className="h-8 w-[150px] rounded-lg border border-border bg-surface px-2 text-[12px] text-foreground outline-none focus:border-accent/60"
              />
              <input
                value={newExe}
                onChange={(e) => setNewExe(e.target.value)}
                placeholder="MyPaint.exe 或 C:\\Apps\\MyPaint.exe"
                className="h-8 min-w-[190px] flex-1 rounded-lg border border-border bg-surface px-2 font-mono text-[12px] text-foreground outline-none focus:border-accent/60"
              />
              <input
                value={newShortcut}
                onChange={(e) => setNewShortcut(e.target.value)}
                placeholder="Ctrl+S"
                className="h-8 w-[100px] rounded-lg border border-border bg-surface px-2 text-center font-mono text-[12px] text-foreground outline-none focus:border-accent/60"
              />
              <button
                type="button"
                onClick={addCustom}
                className="inline-flex h-8 items-center gap-1 rounded-lg border border-border bg-surface px-3 text-[12px] text-foreground transition-colors hover:border-accent/60"
              >
                <Plus className="h-3.5 w-3.5" />
                添加自定义软件
              </button>
            </div>
          </div>
        </section>

        <section className="rounded-2xl border border-border bg-surface px-4 py-3">
          <div className="text-[14px] font-medium text-foreground">运行状态</div>
          <div className="mt-1 space-y-1 text-[12px] text-muted">
            <div>
              上次自动保存：
              {lastSave ? (
                <span className={lastSave.ok ? "text-emerald-600 dark:text-emerald-400" : "text-danger"}>
                  {lastSave.ok ? <CheckCircle2 className="mr-1 inline h-3.5 w-3.5" /> : <AlertTriangle className="mr-1 inline h-3.5 w-3.5" />}
                  {lastSave.targetName} · {lastSave.shortcut} · {lastSave.message}
                </span>
              ) : (
                "尚未触发"
              )}
            </div>
            {state?.lastError && (
              <div className="text-amber-700 dark:text-amber-300">
                <AlertTriangle className="mr-1 inline h-3.5 w-3.5" />
                {state.lastError}
              </div>
            )}
            {lastSave?.time && <div className="text-[11px] opacity-80">记录时间：{formatEpoch(lastSave.time)}</div>}
          </div>
        </section>

        {message && (
          <div
            className={
              "flex items-start gap-2 rounded-xl px-3 py-2 text-[12.5px] " +
              (message.kind === "ok"
                ? "border border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                : "border border-danger/30 bg-danger/10 text-danger")
            }
          >
            {message.kind === "ok" ? <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0" /> : <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />}
            <span>{message.text}</span>
          </div>
        )}
      </div>

      <div className="flex items-center justify-between gap-3 border-t border-border/60 px-6 py-3">
        <div className="text-[12px] text-muted">
          {dirty ? "有未保存的修改" : "设置已同步"}
        </div>
        <button
          type="button"
          onClick={() => void saveSettings()}
          disabled={!dirty || busy}
          className="inline-flex h-9 items-center gap-1.5 rounded-lg bg-accent px-4 text-[12.5px] font-medium text-white transition-opacity hover:opacity-90 disabled:opacity-40"
        >
          {busy ? "保存中…" : "保存设置"}
        </button>
      </div>
    </div>
  );
}