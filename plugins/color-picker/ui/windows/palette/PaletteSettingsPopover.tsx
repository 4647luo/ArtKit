// 调色面板设置浮层：快捷键、仅绘画软件可用、自动显示与主题/背景外观设置。

import { ActionButton, ActionInput, type HotkeyBinding, Switch } from "@/plugin-sdk";
import { RotateCcw } from "lucide-react";

export interface PaletteSettingsPopoverProps {
  shortcut: string;
  shortcutDraft: string;
  onShortcutDraftChange: (value: string) => void;
  shortcutBinding: HotkeyBinding | null;
  shortcutSaving: boolean;
  shortcutMsg: { tone: "ok" | "err"; text: string } | null;
  onSaveShortcut: (value: string) => void | Promise<void>;
  drawingOnly: boolean;
  onToggleDrawingOnly: (enabled: boolean) => void | Promise<void>;
  autoShowOnDrawing: boolean;
  onToggleAutoShowOnDrawing: (enabled: boolean) => void | Promise<void>;
  paletteThemePref: "system" | "dark" | "light";
  bgMode: string;
  onUpdateAppearance: (opts: {
    theme?: "system" | "dark" | "light";
    customLayout?: boolean;
    background?: "solid" | "blur" | "glass" | "transparent";
  }) => void | Promise<void>;
}

export function PaletteSettingsPopover({
  shortcut,
  shortcutDraft,
  onShortcutDraftChange,
  shortcutBinding,
  shortcutSaving,
  shortcutMsg,
  onSaveShortcut,
  drawingOnly,
  onToggleDrawingOnly,
  autoShowOnDrawing,
  onToggleAutoShowOnDrawing,
  paletteThemePref,
  bgMode,
  onUpdateAppearance,
}: PaletteSettingsPopoverProps) {
  return (
    <div
      className="absolute right-2 top-[42px] z-50 max-h-[calc(100vh-54px)] w-[252px] overflow-y-auto rounded-xl border border-border bg-[var(--pal-pop-bg)] p-3 shadow-2xl"
      data-popover="settings"
      data-no-drag
      onPointerDown={(e) => e.stopPropagation()}
    >
      <div className="flex items-center justify-between gap-2">
        <span className="text-[11.5px] font-semibold">快捷键</span>
        <span className="font-mono text-[10.5px] text-muted">{shortcut || "未启用"}</span>
      </div>
      <div className="mt-1.5 flex items-center gap-1.5">
        <ActionInput
          aria-label="调色面板快捷键"
          variant="secondary"
          value={shortcutDraft}
          onChange={(e) => onShortcutDraftChange(e.target.value)}
          placeholder={shortcutBinding?.default ?? "Alt+Q"}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              void onSaveShortcut(shortcutDraft);
            }
          }}
          spellCheck={false}
          className="h-8 w-full min-w-0 flex-1 font-mono text-[12px]"
        />
        <ActionButton
          size="sm"
          variant="primary"
          isPending={shortcutSaving}
          onPress={() => void onSaveShortcut(shortcutDraft)}
          className="h-8 shrink-0 px-2.5 text-[11.5px]"
        >
          保存
        </ActionButton>
        <button
          type="button"
          aria-label="恢复默认快捷键"
          title="恢复默认快捷键"
          onClick={() => void onSaveShortcut(shortcutBinding?.default ?? "")}
          className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-border bg-surface-secondary text-muted transition-colors hover:text-foreground"
        >
          <RotateCcw className="h-3.5 w-3.5" />
        </button>
      </div>
      {shortcutBinding && shortcutBinding.active && !shortcutBinding.registered && (
        <div className="mt-1 truncate text-[10.5px] text-danger" title={shortcutBinding.error || ""}>
          未生效{shortcutBinding.error ? `：${shortcutBinding.error}` : ""}
        </div>
      )}
      {shortcutMsg && (
        <div className={shortcutMsg.tone === "ok" ? "mt-1 text-[11px] text-success" : "mt-1 text-[11px] text-danger"}>
          {shortcutMsg.text}
        </div>
      )}
      <div className="mt-2.5 flex items-center justify-between gap-2 border-t border-border pt-2.5">
        <span className="text-[11.5px] font-medium">仅绘画软件时可用</span>
        <div className="shrink-0">
          <Switch
            ariaLabel="仅绘画软件打开时允许快捷键呼出调色面板"
            checked={drawingOnly}
            onChange={(v) => void onToggleDrawingOnly(v)}
          />
        </div>
      </div>

      <div className="mt-2.5 border-t border-border pt-2.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11.5px] font-medium">打开绘画软件自动弹出调色面板</span>
          <div className="shrink-0">
            <Switch
              ariaLabel="打开绘画软件自动弹出调色面板"
              checked={autoShowOnDrawing}
              onChange={(v) => void onToggleAutoShowOnDrawing(v)}
            />
          </div>
        </div>
        <p className="mt-1 text-[10px] leading-relaxed text-muted">
          开启后，打开 PS、CSP、优动漫、SAI2、画世界 Pro、Krita 时自动弹出调色面板，全部退出后自动收起（隐藏后释放窗口，下次再自动创建）；关闭后不再随绘画软件自动弹出，仍可用快捷键或手动打开。
        </p>
      </div>

      {/* 外观设置：主题 / 背景效果 */}
      <div className="mt-2.5 space-y-2.5 border-t border-border pt-2.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11.5px] font-medium">主题</span>
          <div className="flex shrink-0 gap-1" role="group" aria-label="调色面板主题">
            {([
              ["system", "跟随系统"],
              ["light", "浅色"],
              ["dark", "深色"],
            ] as const).map(([value, label]) => {
              const active = paletteThemePref === value;
              return (
                <button
                  key={value}
                  type="button"
                  aria-pressed={active}
                  data-theme-option={value}
                  onClick={() => void onUpdateAppearance({ theme: value })}
                  className={
                    "h-6 rounded-md border px-2 text-[10.5px] font-medium transition-colors " +
                    (active
                      ? "border-accent/70 bg-accent-soft text-accent"
                      : "border-border bg-surface-secondary text-muted hover:text-foreground")
                  }
                >
                  {label}
                </button>
              );
            })}
          </div>
        </div>

        <div className="flex items-center justify-between gap-2">
          <span className="text-[11.5px] font-medium">背景</span>
          <div className="flex shrink-0 gap-1" role="group" aria-label="调色面板背景效果">
            {([
              ["transparent", "透明"],
              ["solid", "纯色"],
              ["blur", "模糊"],
            ] as const).map(([value, label]) => {
              const active = bgMode === value;
              return (
                <button
                  key={value}
                  type="button"
                  aria-pressed={active}
                  data-bg-option={value}
                  onClick={() => void onUpdateAppearance({ background: value })}
                  className={
                    "h-6 rounded-md border px-2 text-[10.5px] font-medium transition-colors " +
                    (active
                      ? "border-accent/70 bg-accent-soft text-accent"
                      : "border-border bg-surface-secondary text-muted hover:text-foreground")
                  }
                >
                  {label}
                </button>
              );
            })}
          </div>
        </div>
      </div>
    </div>
  );
}