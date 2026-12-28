// ArtKit 共享 UI 包装层 —— 全部基于 HeroUI v3 组件（@heroui/react）。
// 宿主与功能只从这里（或直接 import "@heroui/react"）取组件，避免重复实现按钮/弹窗/状态标签。
// 对外保留原有最小 API，便于逐页迁移；具体视觉与交互由 HeroUI 设计系统统一。

import type { ChangeEvent, KeyboardEvent, ReactNode } from "react";
import {
  Button as HButton,
  Card as HCard,
  Chip,
  Input as HInput,
  Kbd as HKbd,
  Modal as HModal,
  Spinner as HSpinner,
  Switch as HSwitch,
  Tabs as HTabs,
  Toast,
} from "@heroui/react";
import { AlertTriangle } from "lucide-react";

export function cx(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(" ");
}

/* ---------------------------------- Button --------------------------------- */

type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "danger-soft" | "outline" | "tertiary";
type ButtonSize = "sm" | "md" | "lg";

export function Button({
  variant = "secondary",
  size = "md",
  loading = false,
  icon,
  children,
  className,
  disabled,
  onClick,
  onPress,
  type,
  title,
  fullWidth,
  isIconOnly,
  "aria-label": ariaLabel,
}: {
  variant?: ButtonVariant;
  size?: ButtonSize;
  loading?: boolean;
  icon?: ReactNode;
  children?: ReactNode;
  className?: string;
  disabled?: boolean;
  onClick?: (e: unknown) => void;
  onPress?: () => void;
  type?: "button" | "submit" | "reset";
  title?: string;
  fullWidth?: boolean;
  isIconOnly?: boolean;
  "aria-label"?: string;
}) {
  return (
    <HButton
      variant={variant}
      size={size}
      isPending={loading}
      isDisabled={disabled}
      fullWidth={fullWidth}
      isIconOnly={isIconOnly}
      type={type}
      aria-label={ariaLabel}
      className={className}
      onPress={onClick || onPress ? (e) => { onPress?.(); onClick?.(e); } : undefined}
    >
      {loading ? <HSpinner color="current" size="sm" /> : icon}
      {children}
    </HButton>
  );
}

/* ---------------------------------- Card ----------------------------------- */

export function Card({
  children,
  className,
  padded = true,
}: {
  children: ReactNode;
  className?: string;
  padded?: boolean;
}) {
  return <HCard className={cx(padded ? "p-5" : "p-0", className)}>{children}</HCard>;
}

/* ---------------------------------- Badge ---------------------------------- */

type BadgeTone = "ok" | "muted" | "warn" | "danger" | "accent";

const BADGE_COLOR: Record<BadgeTone, "success" | "default" | "warning" | "danger" | "accent"> = {
  ok: "success",
  muted: "default",
  warn: "warning",
  danger: "danger",
  accent: "accent",
};

/** 状态文字标签：使用 HeroUI Chip（HeroUI 的 Badge 用于锚定在图标/头像上的角标）。 */
export function Badge({
  tone = "muted",
  children,
  dot = false,
  className,
}: {
  tone?: BadgeTone;
  children: ReactNode;
  dot?: boolean;
  className?: string;
}) {
  return (
    <Chip color={BADGE_COLOR[tone]} variant="soft" size="sm" className={className}>
      <span className="inline-flex items-center gap-1.5">
        {dot && <span className="h-1.5 w-1.5 rounded-full bg-current" />}
        {children}
      </span>
    </Chip>
  );
}

/* ---------------------------------- Switch --------------------------------- */

export function Switch({
  checked,
  onChange,
  disabled,
  ariaLabel,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  disabled?: boolean;
  ariaLabel?: string;
}) {
  return (
    <HSwitch isSelected={checked} onChange={onChange} isDisabled={disabled} aria-label={ariaLabel}>
      <HSwitch.Content>
        <HSwitch.Control>
          <HSwitch.Thumb />
        </HSwitch.Control>
      </HSwitch.Content>
    </HSwitch>
  );
}

/* -------------------------------- SettingRow ------------------------------- */

export function SettingRow({
  title,
  desc,
  children,
  className,
}: {
  title: ReactNode;
  desc?: ReactNode;
  children?: ReactNode;
  className?: string;
}) {
  return (
    <div className={cx("flex items-center justify-between gap-6 py-3.5", className)}>
      <div className="min-w-0">
        <div className="text-[14px] font-medium text-foreground">{title}</div>
        {desc && <div className="mt-0.5 text-[12.5px] leading-5 text-muted">{desc}</div>}
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  );
}

/* ---------------------------------- Kbd ------------------------------------ */

export function Kbd({ children, className }: { children: ReactNode; className?: string }) {
  return <HKbd className={className}>{children}</HKbd>;
}

/* --------------------------------- Modal ----------------------------------- */

export function Modal({
  open,
  title,
  onClose,
  children,
  footer,
  width = 520,
}: {
  open: boolean;
  title: ReactNode;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  width?: number;
}) {
  return (
    <HModal.Backdrop isOpen={open} onOpenChange={(isOpen) => { if (!isOpen) onClose(); }}>
        <HModal.Container>
          <HModal.Dialog className="flex max-h-[88vh] w-full flex-col overflow-hidden" data-ui-modal="1" style={{ maxWidth: width }}>
            <HModal.CloseTrigger />
            <HModal.Header className="shrink-0">
              <HModal.Heading>{title}</HModal.Heading>
            </HModal.Header>
            <HModal.Body className="min-h-0 flex-1 overflow-y-auto overscroll-contain">{children}</HModal.Body>
            {footer && <HModal.Footer className="shrink-0">{footer}</HModal.Footer>}
          </HModal.Dialog>
        </HModal.Container>
    </HModal.Backdrop>
  );
}

export function ConfirmDialog({
  open,
  title,
  message,
  confirmLabel = "确认",
  danger = false,
  loading = false,
  onConfirm,
  onCancel,
}: {
  open: boolean;
  title: string;
  message: ReactNode;
  confirmLabel?: string;
  danger?: boolean;
  loading?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  return (
    <Modal
      open={open}
      title={title}
      onClose={onCancel}
      width={440}
      footer={
        <>
          <Button variant="ghost" disabled={loading} onClick={onCancel}>
            取消
          </Button>
          <Button variant={danger ? "danger" : "primary"} loading={loading} onClick={onConfirm}>
            {confirmLabel}
          </Button>
        </>
      }
    >
      <div className="flex gap-3">
        <div className={cx("mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-full", danger ? "bg-danger-soft text-danger" : "bg-accent-soft text-accent")}>
          <AlertTriangle className="h-4.5 w-4.5" />
        </div>
        <div className="text-[13.5px] leading-6 text-muted">{message}</div>
      </div>
    </Modal>
  );
}

/* -------------------------------- EmptyState ------------------------------- */

export function EmptyState({
  icon,
  title,
  desc,
  action,
}: {
  icon: ReactNode;
  title: string;
  desc?: ReactNode;
  action?: ReactNode;
}) {
  return (
    <div className="flex flex-col items-center justify-center rounded-[14px] border border-dashed border-border bg-surface-secondary/50 px-6 py-12 text-center">
      <div className="mb-3 flex h-12 w-12 items-center justify-center rounded-xl bg-surface-tertiary text-muted">{icon}</div>
      <div className="text-[15px] font-semibold text-foreground">{title}</div>
      {desc && <div className="mt-1 max-w-md text-[13px] leading-5 text-muted">{desc}</div>}
      {action && <div className="mt-4">{action}</div>}
    </div>
  );
}

/* --------------------------------- Toaster --------------------------------- */

/** HeroUI 全局 Toast 区域：配合 useApp().toast / HeroUI toast() 命令式 API 使用。 */
export function Toaster() {
  return <Toast.Provider placement="bottom end" gap={10} maxVisibleToasts={4} width={360} />;
}

/* --------------------------------- Spinner --------------------------------- */

export function Spinner({ className }: { className?: string }) {
  return <HSpinner className={className} />;
}

export function PageHeader({
  title,
  subtitle,
  actions,
}: {
  title: string;
  subtitle?: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <div className="mb-6 flex items-end justify-between gap-4">
      <div className="min-w-0">
        <h1 className="text-[22px] font-semibold tracking-tight text-foreground">{title}</h1>
        {subtitle && <div className="mt-1 text-[13.5px] text-muted">{subtitle}</div>}
      </div>
      {actions && <div className="flex shrink-0 items-center gap-2">{actions}</div>}
    </div>
  );
}
/* ------------------------- 兼容旧功能的轻量包装（HeroUI 风格） -------------------------
   绘画辅助功能（默认工作区之外）仍在使用旧 API；这里统一用 HeroUI 控件/Token 实现，避免退回自研组件。 */

export function Input({
  value,
  onChange,
  onKeyDown,
  placeholder,
  className,
  autoFocus,
  type = "text",
  disabled,
}: {
  value: string;
  onChange: (e: ChangeEvent<HTMLInputElement>) => void;
  onKeyDown?: (e: KeyboardEvent<HTMLInputElement>) => void;
  placeholder?: string;
  className?: string;
  autoFocus?: boolean;
  type?: string;
  disabled?: boolean;
}) {
  return (
    <HInput
      type={type}
      value={value}
      onChange={onChange}
      onKeyDown={onKeyDown}
      placeholder={placeholder}
      disabled={disabled}
      autoFocus={autoFocus}
      variant="secondary"
      className={cx("h-9 text-[13px]", className)}
    />
  );
}

export function Select({
  value,
  onChange,
  disabled,
  className,
  children,
}: {
  value: string;
  onChange: (e: { target: { value: string } }) => void;
  disabled?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <select
      value={value}
      disabled={disabled}
      onChange={(e) => onChange({ target: { value: e.target.value } })}
      className={cx(
        "h-9 rounded-[10px] border border-border bg-field px-2.5 text-[13px] text-foreground outline-none transition-colors focus:border-accent/40 focus:ring-2 focus:ring-accent/10 disabled:opacity-50",
        className,
      )}
    >
      {children}
    </select>
  );
}

export function Segmented<T extends string>({
  value,
  onChange,
  options,
  disabled,
}: {
  value: T;
  onChange: (v: T) => void;
  options: Array<{ value: T; label: string }>;
  disabled?: boolean;
}) {
  return (
    <HTabs
      selectedKey={value}
      onSelectionChange={(key) => onChange(String(key) as T)}
      isDisabled={disabled}
      className="w-full"
    >
      <HTabs.ListContainer>
        <HTabs.List aria-label="选项">
          {options.map((o) => (
            <HTabs.Tab key={o.value} id={o.value}>
              {o.label}
              <HTabs.Indicator />
            </HTabs.Tab>
          ))}
        </HTabs.List>
      </HTabs.ListContainer>
    </HTabs>
  );
}