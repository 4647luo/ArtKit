/**
 * 插件前端统一入口（Plugin SDK）。
 * 插件 UI 只允许从这里引用宿主能力，不再直接依赖 @/lib、@/components、@/hooks 内部文件；
 * 后续宿主内部拆分时保持本文件导出不变即可。
 */
export { api, errText, perfNowMs } from "@/lib/api";
export {
  Badge,
  Button,
  Card,
  ConfirmDialog,
  EmptyState,
  Input,
  Modal,
  PageHeader,
  Segmented,
  Select,
  SettingRow,
  Spinner,
  Switch,
  cx,
} from "@/components/ui";
export { Button as ActionButton, Input as ActionInput } from "@heroui/react";
export { Group, Row } from "@/components/SettingsUI";
export { SettingsSegmented, ShortcutRows } from "@/components/SettingsControls";
export { ShortcutEditor } from "@/components/ShortcutEditor";
export { resolveTheme, useApp } from "@/hooks/useApp";
export { applyTheme } from "@/lib/theme";
export { formatTime, textOn } from "@/lib/format";
export { logError, logWarn } from "@/lib/log";
export { openExternal } from "@/lib/openExternal";
export { BUILTIN_SEARCH_SOURCES, searchSourceMeta } from "@/lib/referenceSources";
export type { ReferenceSourceSettings, SearchSourceMeta } from "@/lib/referenceSources";
export type {
  AppSettings,
  AutoApplyInfo,
  CommEvent,
  HotkeyBinding,
  MagnifierSize,
  MonitorInfo,
  PaletteState,
  PickedPayload,
  PluginWindowInfo,
  ProbeResult,
  SessionPayload,
} from "@/types";