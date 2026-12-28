import { createRoot } from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./styles/index.css";
import App from "./App";

const rootEl = document.getElementById("root");
if (!rootEl) throw new Error("#root not found");

let label = "main";
try {
  label = getCurrentWindow().label;
} catch {
  // Running outside Tauri (plain browser preview): fall back to the main window.
}

// 透明窗口（取色遮罩、调色面板）必须在 React 首次渲染前就把页面底色设为透明，
// 否则窗口 show() 的瞬间会先闪一帧白色 WebView 背景。
const queryWin = new URLSearchParams(window.location.search).get("win");
if (label.startsWith("overlay-") || label === "palette" || label === "palette-module" || queryWin === "overlay" || queryWin === "palette" || queryWin === "palette-module") {
  document.documentElement.classList.add("ak-transparent");
  document.body.classList.add("ak-transparent");
}

createRoot(rootEl).render(<App windowLabel={label} />);