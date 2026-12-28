/**
 * Plugin UI registry — the only place the host frontend knows which plugin
 * contributes which view. 默认工具功能：取色器、找参考、参考画布、素材库。
 *
 * 宿主仍然保持通用的功能注册机制：新增功能只需在 TOOL_VIEWS /
 * PLUGIN_WINDOW_VIEWS 注册它的视图（后端与安装管理不受影响）。
 */
import type { ComponentType } from "react";
import { OverlayWindow, ResultWindow, PaletteWindow, PaletteLibraryWindow, PaletteModuleWindow, ColorPickerSettingsPanel } from "@plugin/color-picker";
import {
  ReferenceFinderSettings,
  ReferenceFinderView,
  SearchPopupWindow,
  openSearchPopup,
} from "@plugin/reference-finder";
import {
  ReferenceBoardView,
  ReferenceBoardSettings,
  RefBoardWindow,
  SingleImageWindow,
} from "@plugin/reference-board";
import { AssetLibrarySettings, AssetLibraryView } from "@plugin/asset-library";
import { AutoSaveSettings, AutoSaveView } from "@plugin/auto-save";
import { BrushBoostSettingsPanel, BrushBoostView } from "@plugin/brush-boost";
import {
  BoardWindow as DrawingBoardWindow,
  DrawingAssistantView,
  FloatWindow as DrawingFloatWindow,
  GuideWindow as DrawingGuideWindow,
  openPendingFloatWindows,
  toggleGuidesVisibility,
} from "@plugin/drawing-assistant";
import type { CommEvent } from "@/types";

export const COLOR_PICKER_ID = "com.artkit.color-picker";
export const REFERENCE_FINDER_ID = "com.artkit.reference-finder";
export const REFERENCE_BOARD_ID = "com.artkit.reference-board";
export const ASSET_LIBRARY_ID = "com.artkit.asset-library";
export const AUTO_SAVE_ID = "com.artkit.auto-save";
export const BRUSH_BOOST_ID = "com.artkit.brush-boost";
/** 旧版随装功能：不再进入默认安装组合，但已安装用户恢复完整入口与窗口，不强行禁用。 */
export const DRAWING_ASSISTANT_ID = "com.artkit.drawing-assistant";

/** 默认展示的主要工具功能顺序。 */
export const DEFAULT_TOOL_IDS: string[] = [
  COLOR_PICKER_ID,
  REFERENCE_FINDER_ID,
  REFERENCE_BOARD_ID,
  ASSET_LIBRARY_ID,
  AUTO_SAVE_ID,
  BRUSH_BOOST_ID,
];

/** 首页 / 安装向导里的一行简介（比 manifest 描述更短，避免大段文字）。 */
export const FEATURE_SUMMARIES: Record<string, string> = {
  [COLOR_PICKER_ID]: "屏幕取色、调色面板与绘画软件实时同步，设置统一在「设置 → 功能 → 取色器」。",
  [REFERENCE_FINDER_ID]: "多来源搜图，支持减少 AI 图与中英日关键词翻译。",
  [REFERENCE_BOARD_ID]: "多画布整理参考图，支持单图 / 多图浮窗。",
  [ASSET_LIBRARY_ID]: "整理、收藏本地绘画参考素材。",
  [AUTO_SAVE_ID]: "识别六款绘画软件与自定义程序，定时模拟 Ctrl+S 保存。",
  [BRUSH_BOOST_ID]: "适配 CSP 和优动漫的笔刷优化，当前为测试阶段，有概率出现 bug，不建议安装。",
  [DRAWING_ASSISTANT_ID]: "参考覆层、辅助线与单图悬浮窗（旧版随装功能）。",
};

export interface ToolViewEntry {
  pluginId: string;
  /** Fallback label when the plugin isn't loaded yet. */
  label: string;
  Component: ComponentType;
  /** Render the tool view edge-to-edge (full height, no max-width / padding wrapper). */
  fullBleed?: boolean;
}

/** Main-window tool views contributed by plugins (shown on home and as the "tool" page). */
export const TOOL_VIEWS: Record<string, ToolViewEntry> = {
  // 取色器不再提供独立主页：入口与绘画软件状态统一在「设置 → 功能 → 取色器」。
  [REFERENCE_FINDER_ID]: { pluginId: REFERENCE_FINDER_ID, label: "找参考", Component: ReferenceFinderView, fullBleed: true },
  [REFERENCE_BOARD_ID]: { pluginId: REFERENCE_BOARD_ID, label: "参考画布", Component: ReferenceBoardView, fullBleed: true },
  [ASSET_LIBRARY_ID]: { pluginId: ASSET_LIBRARY_ID, label: "素材库", Component: AssetLibraryView, fullBleed: true },
  [AUTO_SAVE_ID]: { pluginId: AUTO_SAVE_ID, label: "自动保存", Component: AutoSaveView, fullBleed: true },
  [BRUSH_BOOST_ID]: { pluginId: BRUSH_BOOST_ID, label: "性能优化", Component: BrushBoostView, fullBleed: true },
  [DRAWING_ASSISTANT_ID]: {
    pluginId: DRAWING_ASSISTANT_ID,
    label: "绘画辅助",
    Component: DrawingAssistantView,
    fullBleed: true,
  },
};

/** Built-in host windows owned by a plugin (color picker overlay / result panel). */
export const WINDOW_VIEWS: Record<string, { pluginId: string; Component: ComponentType }> = {
  result: { pluginId: COLOR_PICKER_ID, Component: ResultWindow },
  overlay: { pluginId: COLOR_PICKER_ID, Component: OverlayWindow },
  palette: { pluginId: COLOR_PICKER_ID, Component: PaletteWindow },
  "palette-module": { pluginId: COLOR_PICKER_ID, Component: PaletteModuleWindow },
};

/** Floating plugin windows opened via plugin_window_open: key = "<pluginId>:<view>". */
export const PLUGIN_WINDOW_VIEWS: Record<string, ComponentType> = {
  [`${COLOR_PICKER_ID}:module-library`]: PaletteLibraryWindow,
  [`${REFERENCE_BOARD_ID}:board`]: RefBoardWindow,
  [`${REFERENCE_BOARD_ID}:single`]: SingleImageWindow,
  [`${REFERENCE_FINDER_ID}:search`]: SearchPopupWindow,
  [`${DRAWING_ASSISTANT_ID}:board`]: DrawingBoardWindow,
  [`${DRAWING_ASSISTANT_ID}:float`]: DrawingFloatWindow,
  [`${DRAWING_ASSISTANT_ID}:guides`]: DrawingGuideWindow,
};

/** Feature settings panels contributed by plugins; host only routes by plugin id. */
export interface FeatureSettingsPanelProps {
  onOpenTool?: () => void;
}

export const SETTINGS_PANELS: Record<string, ComponentType<FeatureSettingsPanelProps>> = {
  [COLOR_PICKER_ID]: ColorPickerSettingsPanel,
  [REFERENCE_FINDER_ID]: ReferenceFinderSettings,
  [REFERENCE_BOARD_ID]: ReferenceBoardSettings,
  [ASSET_LIBRARY_ID]: AssetLibrarySettings,
  [AUTO_SAVE_ID]: AutoSaveSettings,
  [BRUSH_BOOST_ID]: BrushBoostSettingsPanel,
};

/** Reaction to plugin-bus messages received by the main window. */
export const COMM_HANDLERS: Record<string, (msg: CommEvent) => void | Promise<void>> = {
  [DRAWING_ASSISTANT_ID]: async (msg) => {
    const action = (msg as { action?: string }).action;
    const mode = (msg.payload as { mode?: string } | undefined)?.mode;
    if (mode === "float" || action === "reference.image.send") {
      await openPendingFloatWindows(1200);
    }
  },
};

/** Reactions to global plugin shortcuts（取色快捷键由宿主 hotkeys.rs 直接处理）。 */
export const PLUGIN_ACTION_HANDLERS: Record<string, (action: string) => void | Promise<void>> = {
  [REFERENCE_FINDER_ID]: async (action) => {
    if (action === "search.popup") await openSearchPopup();
  },
  [DRAWING_ASSISTANT_ID]: async (action) => {
    if (action === "guides.toggle") await toggleGuidesVisibility();
  },
};