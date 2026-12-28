// 设置页共用的小控件：分段选择与快捷键展示行，经 plugin-sdk 提供给各功能设置面板。

import type { ReactNode } from "react";

export function SettingsSegmented({
  value,
  options,
  onChange,
}: {
  value: string;
  options: Array<{ key: string; label: string }>;
  onChange: (key: string) => void;
}) {
  return (
    <div className="inline-flex rounded-lg border border-border bg-surface-secondary p-0.5">
      {options.map((o) => (
        <button
          key={o.key}
          type="button"
          onClick={() => onChange(o.key)}
          className={
            "rounded-md px-2.5 py-1 text-[11.5px] font-medium transition-all duration-150 active:scale-[0.97] " +
            (value === o.key ? "bg-surface text-foreground shadow-sm" : "text-muted hover:text-foreground")
          }
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

function KeyCap({ children }: { children: ReactNode }) {
  return (
    <kbd className="inline-flex h-6 min-w-6 items-center justify-center rounded-md border border-border bg-surface-secondary px-1.5 font-mono text-[11px] text-foreground">
      {children}
    </kbd>
  );
}

export function ShortcutRows({ rows }: { rows: Array<{ label: string; keys: string[] }> }) {
  return (
    <div className="divide-y divide-border/60">
      {rows.map((row) => (
        <div key={row.label} className="flex items-center justify-between gap-3 px-4 py-2">
          <span className="text-[12.5px] text-foreground">{row.label}</span>
          <span className="flex shrink-0 items-center gap-1">
            {row.keys.map((key) => (
              <KeyCap key={key}>{key}</KeyCap>
            ))}
          </span>
        </div>
      ))}
    </div>
  );
}