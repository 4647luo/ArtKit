// Drawing Assistant plugin — UI entry.
export { DrawingAssistantView } from "./DrawingAssistantView";
export { BoardWindow } from "./BoardWindow";
export { FloatWindow } from "./FloatWindow";
export { GuideWindow } from "./GuideWindow";
export { da, DA_PLUGIN_ID } from "./da";
export { ensureFloatWindow, openPendingFloatWindows, syncGuideWindows, toggleGuidesVisibility } from "./floatHost";
export type { Board, BoardItem, BoardPatch, ItemPatch, StatsOverview, GridMode, FloatItem, FloatPatch, GuidesConfig, GuidesPatch } from "./da";