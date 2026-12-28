import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { CircleAlert, CircleCheck, Keyboard, RotateCcw, Square, Ban } from "lucide-react";
import { useApp } from "@/hooks/useApp";
import { api, errText } from "@/lib/api";
import { Badge, Button, Card, Kbd, PageHeader, cx } from "@/components/ui";
import type { HotkeyBinding } from "@/types";

const MODIFIER_KEYS = new Set(["Control", "Alt", "Shift", "Meta", "AltGraph", "CapsLock"]);
const PUNCT_MAP: Record<string, string> = {
  " ": "Space",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  Backquote: "`",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
  Enter: "Enter",
  Tab: "Tab",
  Insert: "Insert",
  Delete: "Delete",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  Backspace: "Backspace",
};

/** Converts a keyboard event into ArtKit shortcut notation, or null for a bare modifier. */
function eventToCombo(e: KeyboardEvent): string | null {
  const k = e.key;
  if (MODIFIER_KEYS.has(k)) return null;
  let main: string | null = null;
  if (/^F([1-9]|1[0-2])$/.test(k)) main = k;
  else if (k.length === 1 && /[a-zA-Z0-9]/.test(k)) main = k.toUpperCase();
  else if (PUNCT_MAP[k]) main = PUNCT_MAP[k];
  else if (e.code === "Space") main = "Space";
  else if (/^Key[A-Z]$/.test(e.code)) main = e.code.slice(3);
  else if (/^Digit[0-9]$/.test(e.code)) main = e.code.slice(5);
  else if (/^F([1-9]|1[0-2])$/.test(e.code)) main = e.code;
  if (!main) return null;
  const mods: string[] = [];
  if (e.ctrlKey) mods.push("Ctrl");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  // Shift + letter/digit changes the character; use the physical key instead.
  if (e.shiftKey && e.code.startsWith("Key")) main = e.code.slice(3);
  if (e.shiftKey && e.code.startsWith("Digit")) main = e.code.slice(5);
  return [...mods, main].join("+");
}

function Keys({ combo, tone = "default" }: { combo: string; tone?: "default" | "muted" }) {
  const parts = combo.split("+").map((p) => p.trim()).filter(Boolean);
  return (
    <span className="inline-flex flex-wrap items-center gap-1.5">
      {parts.map((p, i) => (
        <span key={i} className="inline-flex items-center gap-1.5">
          {i > 0 && <span className="text-[11px] text-muted">+</span>}
          <Kbd className={cx("h-7 min-w-7 px-2 text-[12.5px]", tone === "muted" && "text-muted")}>{p}</Kbd>
        </span>
      ))}
    </span>
  );
}

export function ShortcutsPage({ embedded = false, pluginId }: { embedded?: boolean; pluginId?: string } = {}) {
  const { toast } = useApp();
  const [bindings, setBindings] = useState<HotkeyBinding[]>([]);
  const [loading, setLoading] = useState(true);
  const [recordingKey, setRecordingKey] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [savingKey, setSavingKey] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [lastSaved, setLastSaved] = useState<string | null>(null);

  const reload = useCallback(async () => {
    try {
      setBindings(await api.listShortcuts());
    } catch (e) {
      toast("error", `读取快捷键失败：${errText(e)}`);
    } finally {
      setLoading(false);
    }
  }, [toast]);

  useEffect(() => {
    void reload();
    let off: (() => void) | undefined;
    void listen("artkit://shortcuts-changed", () => void reload()).then((fn) => (off = fn));
    return () => off?.();
  }, [reload]);

  useEffect(() => {
    if (!recordingKey) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.repeat) return;
      if (e.key === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
        setRecordingKey(null);
        return;
      }
      const combo = eventToCombo(e);
      if (!combo) return;
      setRecordingKey(null);
      setError(null);
      setLastSaved(null);
      setDrafts((d) => ({ ...d, [recordingKey]: combo }));
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [recordingKey]);

  const apply = async (b: HotkeyBinding, shortcut: string) => {
    setSavingKey(b.key);
    setError(null);
    try {
      const next = await api.setPluginShortcut(b.pluginId, b.action, shortcut);
      setBindings(next);
      setDrafts((d) => {
        const { [b.key]: _drop, ...rest } = d;
        return rest;
      });
      const now = next.find((x) => x.key === b.key);
      setLastSaved(
        shortcut === ""
          ? `已停用「${b.label}」的全局快捷键`
          : `「${b.label}」已更新为 ${now?.shortcut || shortcut}${now?.registered ? " 并已生效" : ""}`,
      );
      toast("success", shortcut === "" ? `已停用「${b.label}」` : `快捷键已更新为 ${now?.shortcut ?? shortcut}`);
      if (now?.error) setError(now.error);
    } catch (e) {
      const msg = errText(e);
      setError(msg);
      toast("error", msg);
    } finally {
      setSavingKey(null);
    }
  };

  const visibleBindings = pluginId ? bindings.filter((b) => b.pluginId === pluginId) : bindings;
  const total = visibleBindings.length;
  const activeCount = visibleBindings.filter((b) => b.active).length;

  return (
    <div className={embedded ? "" : "ak-fade-in"}>
      {!embedded && (
        <PageHeader
          title="快捷键"
          subtitle="统一管理各功能声明的全局快捷键。快捷键清单来自各功能的 Manifest，由铜锣烧工具箱宿主统一注册、检测冲突并分发到对应功能；功能被禁用时会自动注销其快捷键。"
        />
      )}

      <div className="mb-4 flex items-center gap-3 text-[12.5px] text-muted">
        <Badge tone={activeCount > 0 ? "ok" : "muted"} dot>
          {activeCount} / {total} 个快捷键已生效
        </Badge>
        <span>快捷键在任意软件前台时都可以直接按下使用；录制时至少包含 Ctrl / Alt / Shift 中的一个修饰键加一个主按键，按 Esc 取消录制。</span>
      </div>

      {lastSaved && (
        <div className="mb-4 flex items-center gap-2 rounded-xl border border-ok/30 bg-ok/10 px-4 py-2.5 text-[12.5px] text-ok">
          <CircleCheck className="h-4 w-4 shrink-0" />
          {lastSaved}
        </div>
      )}
      {error && (
        <div className="mb-4 flex items-center gap-2 rounded-xl border border-danger/30 bg-danger/10 px-4 py-2.5 text-[12.5px] text-danger">
          <CircleAlert className="h-4 w-4 shrink-0" />
          {error}
        </div>
      )}

      {loading ? (
        <Card>
          <div className="py-8 text-center text-[13px] text-muted">正在读取快捷键清单…</div>
        </Card>
      ) : visibleBindings.length === 0 ? (
        <Card>
          <div className="py-8 text-center text-[13px] text-muted">
            {pluginId ? "该功能暂未声明全局快捷键。" : "当前没有已安装并启用的功能声明全局快捷键（例如安装并启用「屏幕取色器」功能后会出现在这里）。"}
          </div>
        </Card>
      ) : (
        <div className="space-y-3">
          {visibleBindings.map((b) => {
            const recording = recordingKey === b.key;
            const draft = drafts[b.key];
            const candidate = draft ?? b.shortcut;
            const saving = savingKey === b.key;
            const shown = b.shortcut || b.default;
            return (
              <Card key={b.key} className={cx(recording && "border-accent/50")}>
                <div className="flex flex-wrap items-start justify-between gap-4">
                  <div className="flex min-w-0 items-start gap-3">
                    <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-accent/12 text-accent">
                      <Keyboard className="h-5 w-5" />
                    </div>
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-[14.5px] font-semibold text-fg">{b.label}</span>
                        <Badge tone="muted">{b.pluginName}</Badge>
                        {b.global && <Badge tone="accent">全局</Badge>}
                        {b.active ? (
                          <Badge tone="ok" dot>
                            已生效
                          </Badge>
                        ) : b.error ? (
                          <Badge tone="danger" dot>
                            注册失败
                          </Badge>
                        ) : b.shortcut === "" ? (
                          <Badge tone="warn" dot>
                            已停用
                          </Badge>
                        ) : (
                          <Badge tone="muted" dot>
                            未生效
                          </Badge>
                        )}
                      </div>
                      <div className="mt-0.5 truncate font-mono text-[11px] text-muted">
                        {b.pluginId} · {b.action} · 默认 {b.default}
                      </div>
                      {b.error && <div className="mt-1.5 text-[12px] text-danger">{b.error}</div>}
                    </div>
                  </div>

                  <div className="flex min-w-[320px] flex-1 flex-col items-end gap-2">
                    <div
                      className={cx(
                        "flex h-[54px] w-full flex-col items-center justify-center rounded-xl border-2 border-dashed px-3 transition-colors",
                        recording ? "border-accent bg-accent/8" : "border-borderstrong bg-surface2/50",
                      )}
                    >
                      {recording ? (
                        <div className="text-center">
                          <div className="text-[13px] font-medium text-accent">请按下新的组合键…</div>
                          <div className="text-[11.5px] text-muted">按 Esc 取消录制</div>
                        </div>
                      ) : b.shortcut === "" && !draft ? (
                        <div className="flex items-center gap-2 text-[12.5px] text-muted">
                          <Ban className="h-3.5 w-3.5" /> 已停用（默认 {b.default}）
                        </div>
                      ) : (
                        <>
                          <Keys combo={candidate} tone={draft ? "default" : b.active ? "default" : "muted"} />
                          {draft && <div className="mt-0.5 text-[11px] text-accent">已录制新快捷键，点击「保存」后生效</div>}
                        </>
                      )}
                    </div>
                    <div className="flex flex-wrap items-center justify-end gap-1.5">
                      {recording ? (
                        <Button variant="secondary" size="sm" icon={<Square className="h-3 w-3" />} onClick={() => setRecordingKey(null)}>
                          停止录制
                        </Button>
                      ) : (
                        <Button
                          variant="primary"
                          size="sm"
                          icon={<Keyboard className="h-3.5 w-3.5" />}
                          onClick={() => {
                            setRecordingKey(b.key);
                            setError(null);
                            setDrafts((d) => {
                              const { [b.key]: _drop, ...rest } = d;
                              return rest;
                            });
                          }}
                        >
                          录制
                        </Button>
                      )}
                      {draft && (
                        <>
                          <Button variant="primary" size="sm" loading={saving} onClick={() => void apply(b, draft)}>
                            保存
                          </Button>
                          <Button
                            variant="ghost"
                            size="sm"
                            disabled={saving}
                            onClick={() =>
                              setDrafts((d) => {
                                const { [b.key]: _drop, ...rest } = d;
                                return rest;
                              })
                            }
                          >
                            放弃
                          </Button>
                        </>
                      )}
                      <Button
                        variant="ghost"
                        size="sm"
                        icon={<RotateCcw className="h-3 w-3" />}
                        disabled={saving || (shown === b.default && b.shortcut !== "")}
                        onClick={() => void apply(b, b.default)}
                      >
                        恢复默认 {b.default}
                      </Button>
                      {b.shortcut !== "" && b.action !== "picker.start" && (
                        <Button variant="ghost" size="sm" icon={<Ban className="h-3 w-3" />} disabled={saving} onClick={() => void apply(b, "")}>
                          停用
                        </Button>
                      )}
                    </div>
                  </div>
                </div>
              </Card>
            );
          })}
        </div>
      )}

      <Card className="mt-4">
        <div className="text-[14px] font-semibold text-fg">说明</div>
        <ul className="mt-2 space-y-1.5 text-[12.5px] leading-5 text-muted">
          <li>· 保存时会先规范化快捷键并在全部功能范围内检查冲突；若组合键已被系统或其他程序占用，将提示冲突并保留原快捷键。</li>
          <li>· 修改立即生效，写入铜锣烧工具箱全局设置（hotkeys），无需重启。</li>
          <li>· 取色器的全局快捷键动作：启动取色、复制 HEX、复制 RGB、注入当前目标软件、打开颜色历史、收藏当前颜色、退出取色模式；未打开取色器主界面时，取色类动作由宿主处理（启动/取消取色），其余动作会广播给取色器功能。</li>
          <li>· 只有当对应功能已安装并启用时，它的快捷键才会被注册。</li>
        </ul>
      </Card>
    </div>
  );
}