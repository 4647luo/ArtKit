// 参考画布功能 UI 入口：主窗口画布页、多图画布浮窗、单图浮窗、设置面板，
// 以及供「找参考」通过公共入口调用的加入画布 / 打开单图浮窗动作。

import { RefBoard } from "./RefBoard";
import { SingleImageWindow } from "./SingleImageWindow";

export function ReferenceBoardView() {
  return (
    <div className="flex h-full min-h-0 w-full flex-col bg-background text-foreground">
      <RefBoard mode="main" />
    </div>
  );
}

export function RefBoardWindow() {
  return <RefBoard mode="float" />;
}

export { SingleImageWindow } from "./SingleImageWindow";
export { ReferenceBoardSettings } from "./ReferenceBoardSettings";
export { addSearchItemToBoard, openSingleImageWindow, openSingleBoardItemWindow, openBoardWindow, boardRpc } from "./boardApi";
export type { BoardItem, RemoteBoardImageInput } from "./boardApi";