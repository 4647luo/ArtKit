// 取色器启动快捷键编辑器（设置页与功能设置弹窗共用同一套逻辑）。

import { useEffect, useState } from "react";
import { RotateCcw } from "lucide-react";
import { Input } from "@heroui/react";
import { api, errText } from "@/lib/api";
import { useApp } from "@/hooks/useApp";
import type { HotkeyBinding } from "@/types";
import { Button } from "@/components/ui";
import { COLOR_PICKER_ID } from "@/plugins/registry";

export function ShortcutEditor({
  action = "picker.start",
  placeholder = "Alt+Shift+C",
  hint,
  pluginId = COLOR_PICKER_ID,
}: {
  /** 功能快捷键 action，例如 picker.start（屏幕取色）/ picker.palette（调色面板）。 */
  action?: string;
  /** 快捷键所属功能，默认取色器。 */
  pluginId?: string;
  placeholder?: string;
  hint?: string;
} = {}) {
  const { toast, reloadPlugins } = useApp();
  const [binding, setBinding] = useState<HotkeyBinding | null>(null);
  const [draft, setDraft] = useState("");
  const [msg, setMsg] = useState<{ tone: "ok" | "err"; text: string } | null>(null);
  const [saving, setSaving] = useState(false);

  const refresh = async () => {
    const list = await api.listShortcuts();
    const b = list.find((x) => x.pluginId === pluginId && x.action === action) ?? null;
    setBinding(b);
    return b;
  };

  useEffect(() => {
    let alive = true;
    void api
      .listShortcuts()
      .then((list) => {
        if (!alive) return;
        const b = list.find((x) => x.pluginId === pluginId && x.action === action) ?? null;
        setBinding(b);
        setDraft(b?.shortcut ?? "");
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [action, pluginId]);

  const save = async (value: string) => {
    if (saving) return;
    setSaving(true);
    setMsg(null);
    try {
      if (value.trim() !== "") {
        const v = await api.validateShortcut(value.trim());
        if (!v.ok) {
          setMsg({ tone: "err", text: v.message || "快捷键无效" });
          return;
        }
        await api.setPluginShortcut(pluginId, action, v.normalized);
        setDraft(v.normalized);
      } else {
        await api.setPluginShortcut(pluginId, action, "");
        setDraft("");
      }
      await refresh();
      setMsg({ tone: "ok", text: "快捷键已保存" });
      toast("success", "快捷键已保存");
      await reloadPlugins();
    } catch (e) {
      const text = errText(e);
      setMsg({ tone: "err", text });
      toast("error", text);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="space-y-2">
      <div className="flex items-center gap-2">
        <Input
          aria-label={hint ?? placeholder}
          variant="secondary"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          placeholder={binding?.default ?? placeholder}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              void save(draft);
            }
          }}
          className="h-9 w-full min-w-0 flex-1 font-mono text-[12.5px]"
        />
        <Button size="sm" variant="primary" loading={saving} onClick={() => void save(draft)}>保存</Button>
        <Button size="sm" variant="secondary" disabled={!binding?.default} onClick={() => void save(binding?.default ?? "")} title="恢复默认快捷键">
          <RotateCcw className="h-3.5 w-3.5" />
        </Button>
      </div>
      <div className="text-[12px] leading-5 text-muted">
        {hint ?? (
          <>
            默认 <span className="font-mono text-foreground">{binding?.default ?? "Alt+Shift+C"}</span>；清空后保存表示停用快捷键。取色时按 G 切换像素网格、滚轮缩放放大镜、右键或 Esc 取消。
          </>
        )}
      </div>
      {binding && binding.active && !binding.registered && (
        <div className="text-[12px] leading-5 text-warning">
          全局注册未生效{binding.error ? `：${binding.error}` : "（该组合键可能被系统或其他软件占用）"}；仍可在功能页面内使用对应入口。
        </div>
      )}
      {msg && <div className={msg.tone === "ok" ? "text-[12px] text-success" : "text-[12px] text-danger"}>{msg.text}</div>}
    </div>
  );
}