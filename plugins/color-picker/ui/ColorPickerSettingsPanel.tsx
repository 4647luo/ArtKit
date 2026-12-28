// 取色器设置面板：绘画软件连接、调色面板外观与行为、屏幕取色、预设、快捷键与崩溃保护。

import { useCallback, useEffect, useRef, useState } from "react";
import {
  ActionButton,
  api,
  Group,
  type MagnifierSize,
  type PaletteState,
  Row,
  SettingsSegmented,
  ShortcutEditor,
  useApp,
} from "@/plugin-sdk";
import { PickerHomeView } from "./PickerHomeView";

type SafetyAdapter = {
  id: string;
  name: string;
  protected: boolean;
  remainingMs: number;
  consecutiveFailures: number;
  trips: number;
  lastError?: string;
};
type SafetyStatus = { ok?: boolean; adapters?: SafetyAdapter[] };

function PickerAdvancedSettings() {
  const [safety, setSafety] = useState<SafetyStatus | null>(null);
  const [resetting, setResetting] = useState(false);

  const loadSafety = useCallback(async () => {
    try {
      const s = await api.pluginInvoke<SafetyStatus>("com.artkit.color-picker", "software.safety.status", {});
      setSafety(s ?? null);
    } catch {
      setSafety(null);
    }
  }, []);

  useEffect(() => {
    void loadSafety();
  }, [loadSafety]);

  const resetSafety = async () => {
    if (resetting) return;
    setResetting(true);
    try {
      const s = await api.pluginInvoke<SafetyStatus>("com.artkit.color-picker", "software.safety.reset", {});
      setSafety(s ?? null);
    } catch {
      /* ignore */
    } finally {
      setResetting(false);
    }
  };

  const adapters = safety?.adapters ?? [];
  const protectedList = adapters.filter((a) => a.protected);

  return (
    <>
      <Group title="崩溃保护">
        <div className="space-y-2 px-4 py-3 text-[12px] leading-relaxed text-muted">
          <div className="text-foreground">
            连续失败会自动暂停写入并退避重试，避免拖慢或拖垮绘画软件；软件假死时也会自动暂停，恢复正常后再重试。
          </div>
          {protectedList.length > 0 ? (
            <div className="space-y-1 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-amber-700 dark:text-amber-300">
              {protectedList.map((a) => (
                <div key={a.id}>
                  {a.name}：已暂停写入（约 {Math.max(0, Math.ceil(a.remainingMs / 1000))} 秒后自动重试）
                  {a.lastError ? <span className="block text-[11px] opacity-80">最近错误：{a.lastError}</span> : null}
                </div>
              ))}
            </div>
          ) : (
            <div>
              {safety ? "当前没有软件处于崩溃保护状态。" : "暂未读取到保护状态（取色器后端可能尚未启动）。"}
            </div>
          )}
          <div className="flex items-center gap-2">
            <ActionButton size="sm" variant="secondary" onPress={() => void loadSafety()}>
              刷新状态
            </ActionButton>
            <ActionButton size="sm" variant="ghost" isDisabled={resetting || protectedList.length === 0} onPress={() => void resetSafety()}>
              重置保护
            </ActionButton>
          </div>
        </div>
      </Group>
    </>
  );
}

export function ColorPickerSettingsPanel() {
  const { settings, patchSettings } = useApp();
  const [state, setState] = useState<PaletteState | null>(null);
  const [presetName, setPresetName] = useState("");
  const [busy, setBusy] = useState(false);
  const aliveRef = useRef(true);

  const refresh = useCallback(async () => {
    try {
      const st = await api.paletteGetState();
      if (aliveRef.current) setState(st);
    } catch {
      /* ignore */
    }
  }, []);

  useEffect(() => {
    aliveRef.current = true;
    void refresh();
    return () => {
      aliveRef.current = false;
    };
  }, [refresh]);

  const apply = useCallback(async (fn: () => Promise<PaletteState>) => {
    setBusy(true);
    try {
      const st = await fn();
      if (aliveRef.current) setState(st);
    } catch {
      /* ignore */
    } finally {
      if (aliveRef.current) setBusy(false);
    }
  }, []);

  const st = state;
  const bg = st?.background ?? "blur";
  const theme = st?.theme ?? "system";
  const liveSync = st?.liveSync ?? true;
  const presets = st?.presets ?? [];
  const mode = st?.mode ?? "long";
  const autoShow = st?.autoShowOnDrawing ?? true;
  const drawingOnly = st?.drawingOnly ?? false;
  const magnifierZoom = settings.picker.magnifierZoom ?? 8;
  const magnifierSize = settings.picker.magnifierSize ?? "standard";

  return (
    <div className="space-y-3">
      <Group title="取色与绘画软件">
        <div className="px-4 py-4">
          <PickerHomeView embedded />
        </div>
      </Group>

      <Group title="调色面板">
        <Row title="主题">
          <SettingsSegmented
            value={theme}
            options={[
              { key: "system", label: "跟随系统" },
              { key: "dark", label: "深色" },
              { key: "light", label: "浅色" },
            ]}
            onChange={(k) => void apply(() => api.paletteSetAppearance({ theme: k as "system" | "dark" | "light" }))}
          />
        </Row>
        <Row title="背景">
          <SettingsSegmented
            value={bg}
            options={[
              { key: "blur", label: "模糊" },
              { key: "transparent", label: "透明" },
              { key: "solid", label: "纯色" },
            ]}
            onChange={(k) => void apply(() => api.paletteSetAppearance({ background: k as "transparent" | "blur" | "solid" }))}
          />
        </Row>
        <Row title="呼出方式" desc="常驻：按一次显示/隐藏；跟随：按住显示、松开隐藏。">
          <SettingsSegmented
            value={mode}
            options={[
              { key: "long", label: "常驻" },
              { key: "hold", label: "跟随" },
            ]}
            onChange={(k) => void apply(() => api.paletteSetPin(k === "long" ? "long" : "hold"))}
          />
        </Row>
        <Row title="打开位置" desc="上次位置：打开时回到上次摆放的位置；鼠标旁边：每次跟随光标弹出。">
          <SettingsSegmented
            value={st?.openPosition ?? "last"}
            options={[
              { key: "last", label: "上次位置" },
              { key: "cursor", label: "鼠标旁边" },
            ]}
            onChange={(k) =>
              void apply(() => api.paletteSetAppearance({ openPosition: k as "last" | "cursor" }))
            }
          />
        </Row>
        <Row title="实时同步">
          <SettingsSegmented
            value={liveSync ? "on" : "off"}
            options={[
              { key: "on", label: "开启" },
              { key: "off", label: "关闭" },
            ]}
            onChange={(k) => void apply(() => api.paletteSetLiveSync(k === "on"))}
          />
        </Row>
        <Row title="打开绘画软件自动弹出调色面板" desc="开启后打开受支持的绘画软件时自动弹出调色面板，全部退出后自动收起；关闭后可用快捷键手动呼出。">
          <SettingsSegmented
            value={autoShow ? "on" : "off"}
            options={[
              { key: "on", label: "开启" },
              { key: "off", label: "关闭" },
            ]}
            onChange={(k) => void apply(() => api.paletteSetAutoShowOnDrawing(k === "on"))}
          />
        </Row>
        <Row title="仅绘画软件运行时呼出" desc="没有检测到受支持的绘画软件时忽略调色面板快捷键。">
          <SettingsSegmented
            value={drawingOnly ? "on" : "off"}
            options={[
              { key: "on", label: "开启" },
              { key: "off", label: "关闭" },
            ]}
            onChange={(k) => void apply(() => api.paletteSetDrawingOnly(k === "on"))}
          />
        </Row>
      </Group>

      <Group title="屏幕取色">
        <Row title="放大镜倍率" desc="也可在取色时用鼠标滚轮临时缩放。">
          <SettingsSegmented
            value={String(magnifierZoom)}
            options={[
              { key: "5", label: "5×" },
              { key: "8", label: "8×" },
              { key: "12", label: "12×" },
              { key: "16", label: "16×" },
            ]}
            onChange={(k) => void patchSettings((d) => { d.picker.magnifierZoom = Number(k); })}
          />
        </Row>
        <Row title="放大镜尺寸" desc="控制放大镜预览画面的整体大小。">
          <SettingsSegmented
            value={magnifierSize}
            options={[
              { key: "compact", label: "紧凑" },
              { key: "standard", label: "标准" },
              { key: "large", label: "大号" },
            ]}
            onChange={(k) => void patchSettings((d) => { d.picker.magnifierSize = k as MagnifierSize; })}
          />
        </Row>
      </Group>

      <Group title="面板预设">
        <div className="flex items-center gap-2 px-4 py-3">
          <input
            value={presetName}
            onChange={(e) => setPresetName(e.target.value)}
            placeholder="输入预设名称"
            maxLength={16}
            className="h-8 min-w-0 flex-1 rounded-lg border border-border bg-surface px-2.5 text-[12px] text-foreground outline-none transition-colors focus:border-accent/60"
          />
          <ActionButton
            size="sm"
            variant="secondary"
            isDisabled={busy || !presetName.trim()}
            onPress={() =>
              void apply(() => api.paletteSavePreset(presetName.trim())).then(() => setPresetName(""))
            }
          >
            保存当前布局
          </ActionButton>
        </div>
        {presets.length > 0 && (
          <div className="flex flex-wrap gap-1.5 border-t border-border/50 px-4 py-2.5">
            {presets.map((p) => (
              <div
                key={p.id}
                className="group inline-flex items-center gap-1 rounded-full border border-border bg-surface py-0.5 pl-2.5 pr-1 text-[11.5px] transition-colors hover:border-accent/60"
              >
                <button
                  type="button"
                  onClick={() => void apply(() => api.paletteApplyPreset(p.id))}
                  className="max-w-[120px] truncate text-foreground hover:text-accent"
                  title="应用预设"
                >
                  {p.name}
                </button>
                <button
                  type="button"
                  aria-label={`删除预设 ${p.name}`}
                  onClick={() => void apply(() => api.paletteDeletePreset(p.id))}
                  className="grid h-4 w-4 place-items-center rounded-full text-muted transition-colors hover:bg-danger/10 hover:text-danger"
                >
                  ×
                </button>
              </div>
            ))}
          </div>
        )}
      </Group>

      <Group title="快捷键">
        <div className="space-y-1 px-4 py-3">
          <div className="text-[13px] font-medium text-foreground">屏幕取色</div>
          <ShortcutEditor
            action="picker.start"
            placeholder="Alt+Shift+C"
            hint="默认 Alt+Shift+C；清空后保存表示停用快捷键。取色时按 G 切换像素网格、滚轮缩放放大镜、右键或 Esc 取消。"
          />
        </div>
        <div className="space-y-1 border-t border-border/50 px-4 py-3">
          <div className="text-[13px] font-medium text-foreground">调色面板</div>
          <ShortcutEditor
            action="picker.palette"
            placeholder="Alt+Q"
            hint="默认 Alt+Q；常驻模式下按一次显示/隐藏，跟随模式下按住显示、松开隐藏；清空后保存表示停用。"
          />
        </div>
      </Group>

      <PickerAdvancedSettings />
    </div>
  );
}