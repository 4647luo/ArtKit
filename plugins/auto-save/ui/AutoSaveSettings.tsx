// 自动保存功能设置面板：启停、保存间隔、保存前提醒与保存快捷键展示。

import { useEffect, useState } from "react";
import { ActionButton, api, Group, Row, SettingsSegmented, ShortcutRows } from "@/plugin-sdk";

type AutoSaveSettingsShape = {
  enabled: boolean;
  intervalMinutes: number;
  remindBeforeSave: boolean;
  remindMinutes: number;
  targets: Array<{ id: string; name: string; enabled: boolean; shortcut: string; builtin: boolean }>;
};

export function AutoSaveSettings({ onOpenTool }: { onOpenTool?: () => void }) {
  const [draft, setDraft] = useState<AutoSaveSettingsShape | null>(null);
  const [saved, setSaved] = useState<AutoSaveSettingsShape | null>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState("");

  useEffect(() => {
    let alive = true;
    void api
      .pluginInvoke<{ settings?: AutoSaveSettingsShape }>("com.artkit.auto-save", "autosave.state", {})
      .then((r) => {
        if (!alive || !r?.settings) return;
        const s = JSON.parse(JSON.stringify(r.settings)) as AutoSaveSettingsShape;
        setDraft(s);
        setSaved(JSON.parse(JSON.stringify(s)) as AutoSaveSettingsShape);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, []);

  const dirty = !!draft && JSON.stringify(draft) !== JSON.stringify(saved);
  const update = (fn: (d: AutoSaveSettingsShape) => void) => {
    setMsg("");
    setDraft((prev) => {
      if (!prev) return prev;
      const next = JSON.parse(JSON.stringify(prev)) as AutoSaveSettingsShape;
      fn(next);
      return next;
    });
  };

  const save = async () => {
    if (!draft || busy) return;
    setBusy(true);
    setMsg("");
    try {
      const r = await api.pluginInvoke<{ settings?: AutoSaveSettingsShape }>("com.artkit.auto-save", "autosave.settings.set", draft);
      const next = r?.settings ?? draft;
      setDraft(JSON.parse(JSON.stringify(next)) as AutoSaveSettingsShape);
      setSaved(JSON.parse(JSON.stringify(next)) as AutoSaveSettingsShape);
      setMsg("已保存。");
    } catch (e) {
      setMsg(`保存失败：${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-3">
      <Group title="自动保存">
        <Row title="启用自动保存" desc="在目标软件位于前台且打开文档时，按间隔模拟一次保存快捷键。">
          <SettingsSegmented
            value={draft ? (draft.enabled ? "on" : "off") : "on"}
            options={[
              { key: "on", label: "开启" },
              { key: "off", label: "关闭" },
            ]}
            onChange={(k) => update((d) => { d.enabled = k === "on"; })}
          />
        </Row>
        <Row title="保存间隔" desc="每隔多少分钟自动保存一次（1–240 分钟）。">
          <div className="flex items-center gap-2 text-[12px] text-foreground">
            <input
              type="number"
              min={1}
              max={240}
              disabled={!draft}
              value={draft?.intervalMinutes ?? 10}
              onChange={(e) => update((d) => { d.intervalMinutes = Math.max(1, Math.min(240, Number(e.target.value) || 1)); })}
              className="h-8 w-[68px] rounded-lg border border-border bg-surface-secondary px-2 text-center text-[12px] text-foreground outline-none focus:border-accent/60"
            />
            分钟
          </div>
        </Row>
        <Row title="保存前提醒" desc="保存前在屏幕右下角弹出提示。">
          <div className="flex items-center gap-2">
            <SettingsSegmented
              value={draft && draft.remindBeforeSave !== false ? "on" : "off"}
              options={[
                { key: "on", label: "开启" },
                { key: "off", label: "关闭" },
              ]}
              onChange={(k) => update((d) => { d.remindBeforeSave = k === "on"; })}
            />
            <input
              type="number"
              min={1}
              max={60}
              disabled={!draft || draft.remindBeforeSave === false}
              value={draft?.remindMinutes ?? 2}
              onChange={(e) => update((d) => { d.remindMinutes = Math.max(1, Math.min(60, Number(e.target.value) || 2)); })}
              className="h-8 w-[58px] rounded-lg border border-border bg-surface-secondary px-2 text-center text-[12px] text-foreground outline-none focus:border-accent/60 disabled:opacity-50"
            />
            <span className="text-[12px] text-muted">分钟</span>
          </div>
        </Row>
      </Group>

      <Group title="保存快捷键">
        <div className="px-4 pt-2 text-[11.5px] text-muted">默认 Ctrl+S，可在自动保存功能页为每款软件单独修改。</div>
        <ShortcutRows
          rows={(draft?.targets ?? []).filter((t) => t.builtin).map((t) => ({
            label: `${t.name}${t.enabled === false ? "（已停用）" : ""}`,
            keys: (t.shortcut || "Ctrl+S").split("+"),
          }))}
        />
      </Group>

      <Group title="操作">
        <Row title="保存设置" desc={msg || (dirty ? "有未保存的修改。" : "设置已同步。")}>
          <div className="flex items-center gap-2">
            <ActionButton size="sm" variant="secondary" isDisabled={busy || !dirty} onPress={() => void save()}>
              {busy ? "保存中…" : "保存"}
            </ActionButton>
            {onOpenTool && (
              <ActionButton size="sm" variant="ghost" onPress={onOpenTool}>
                打开功能
              </ActionButton>
            )}
          </div>
        </Row>
      </Group>
    </div>
  );
}