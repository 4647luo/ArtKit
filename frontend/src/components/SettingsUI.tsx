// 设置页与「功能设置」弹窗共用的分组 / 卡片行基础组件。

import type { ReactNode } from "react";
import type { LucideIcon } from "lucide-react";

export function IconBadge({ icon: Icon, color, size = "md" }: { icon: LucideIcon; color: string; size?: "sm" | "md" }) {
  return (
    <span
      className={
        "flex shrink-0 items-center justify-center text-white shadow-sm " +
        (size === "sm" ? "h-7 w-7 rounded-[9px]" : "h-8 w-8 rounded-[10px]")
      }
      style={{ backgroundColor: color }}
    >
      <Icon className={size === "sm" ? "h-[15px] w-[15px]" : "h-4 w-4"} strokeWidth={2.2} />
    </span>
  );
}

export function Group({
  title,
  extra,
  children,
  className = "",
  bodyClassName = "",
}: {
  title: string;
  extra?: ReactNode;
  children: ReactNode;
  className?: string;
  bodyClassName?: string;
}) {
  return (
    <section className={"mb-6 last:mb-1 " + className}>
      <div className="mb-2 flex flex-wrap items-center gap-x-2 gap-y-0.5 px-1">
        <span className="text-[12px] font-medium text-muted">{title}</span>
        {extra}
      </div>
      <div className={"overflow-hidden rounded-[18px] border border-border/60 bg-surface shadow-[0_1px_2px_rgba(16,24,40,0.04)] " + bodyClassName}>
        {children}
      </div>
    </section>
  );
}

export function Row({
  icon,
  color,
  title,
  desc,
  children,
  onClick,
}: {
  icon?: LucideIcon;
  color?: string;
  title: string;
  desc?: string;
  children?: ReactNode;
  onClick?: () => void;
}) {
  return (
    <div
      className={
        "flex min-h-[52px] items-center gap-3 border-b border-border/50 px-4 py-2.5 last:border-b-0 " +
        (onClick ? "cursor-pointer transition-colors hover:bg-surface-secondary/70" : "")
      }
      onClick={onClick}
    >
      {icon && <IconBadge icon={icon} color={color ?? "#64748B"} />}
      <div className="min-w-0 flex-1">
        <div className="text-[13.5px] font-medium leading-5 text-foreground">{title}</div>
        {desc && <div className="mt-0.5 truncate text-[11.5px] leading-4 text-muted" title={desc}>{desc}</div>}
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  );
}