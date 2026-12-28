import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { api } from "./api";
import { applySystemLocale, hasSavedInstallerLang } from "./i18n";
import "./styles.css";

async function boot() {
  if (!hasSavedInstallerLang()) {
    try {
      const locale = await api.systemLocale();
      applySystemLocale(locale);
    } catch {
      /* WebView locale fallback is already applied by loadInstallerLang() */
    }
  }
  ReactDOM.createRoot(document.getElementById("root")!).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}

void boot();