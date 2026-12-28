import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { listen } from "@tauri-apps/api/event";
import { toast as heroToast } from "@heroui/react";
import { api, errText } from "@/lib/api";
import { applyTheme } from "@/lib/theme";
import { useLanguageSetting } from "@/i18n";
import type {
  AppSettings,
  Bootstrap,
  PageKey,
  PluginInfo,
  ShortcutInfo,
  Theme,
  ToastKind,
  UpdateState,
} from "@/types";

interface AppContextValue {
  ready: boolean;
  bootError: string | null;
  appVersion: string;
  plugins: PluginInfo[];
  settings: AppSettings;
  shortcut: ShortcutInfo;
  updateState: UpdateState;
  paths: { dataDir: string; logsDir: string; storeDir: string; exeDir: string };
  page: PageKey;
  pageParams: unknown;
  /** 每次功能数据发生变化时递增；功能视图可把它加入依赖来刷新自身数据。 */
  dataVersion: number;
  navigate: (page: PageKey, params?: unknown) => void;
  reload: () => Promise<void>;
  reloadPlugins: () => Promise<void>;
  notifyDataChanged: () => void;
  saveSettings: (next: AppSettings) => Promise<boolean>;
  patchSettings: (mutator: (draft: AppSettings) => void) => Promise<boolean>;
  toast: (kind: ToastKind, message: string) => void;
}

const AppContext = createContext<AppContextValue | null>(null);

const PAGES: PageKey[] = ["home", "plugin-center", "my-plugins", "tool", "shortcuts", "settings", "about"];

export function resolveTheme(theme: Theme): "dark" | "light" {
  if (theme === "dark" || theme === "light") return theme;
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

export function useApp(): AppContextValue {
  const ctx = useContext(AppContext);
  if (!ctx) throw new Error("useApp must be used inside AppProvider");
  return ctx;
}

export function AppProvider({ children }: { children: ReactNode }) {
  const [ready, setReady] = useState(false);
  const [bootError, setBootError] = useState<string | null>(null);
  const [appVersion, setAppVersion] = useState("0.1.0");
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [shortcut, setShortcut] = useState<ShortcutInfo>({ active: null, error: null, action: null });
  const [updateState, setUpdateState] = useState<UpdateState>({ status: "local", message: "", checkedAt: null });
  const [paths, setPaths] = useState({ dataDir: "", logsDir: "", storeDir: "", exeDir: "" });
  const [page, setPage] = useState<PageKey>("home");
  const [pageParams, setPageParams] = useState<unknown>(null);
  const [dataVersion, setDataVersion] = useState(0);
  const settingsRef = useRef<AppSettings | null>(null);
  useLanguageSetting(settings?.general.language);
  // Settings writes are serialized so rapid switches cannot arrive out of order and lose updates.
  const saveQueueRef = useRef<Promise<void>>(Promise.resolve());
  const saveSeqRef = useRef(0);
  const toast = useCallback((kind: ToastKind, message: string) => {
    if (kind === "success") heroToast.success(message, { timeout: 3400 });
    else if (kind === "error") heroToast.danger(message, { timeout: 5600 });
    else heroToast.info(message, { timeout: 3400 });
  }, []);
  const notifyDataChanged = useCallback(() => setDataVersion((v) => v + 1), []);

  const reloadPlugins = useCallback(async () => {
    try {
      const list = await api.listPlugins();
      setPlugins(list);
    } catch (e) {
      toast("error", `读取功能列表失败：${errText(e)}`);
    }
  }, [toast]);

  const applyBootstrap = useCallback((b: Bootstrap) => {
    setAppVersion(b.appVersion);
    setPlugins(b.plugins);
    settingsRef.current = b.settings;
    setSettings(b.settings);
    setShortcut(b.shortcut);
    setUpdateState(b.updateState);
    setPaths({ dataDir: b.dataDir, logsDir: b.logsDir, storeDir: b.storeDir, exeDir: b.exeDir });
  }, []);

  const reload = useCallback(async () => {
    try {
      const b = await api.bootstrap();
      applyBootstrap(b);
      setBootError(null);
    } catch (e) {
      setBootError(errText(e));
    } finally {
      setReady(true);
    }
  }, [applyBootstrap]);

  useEffect(() => {
    void reload();
  }, [reload]);

  // Backend events
  useEffect(() => {
    const unsubs: Array<Promise<() => void>> = [];
    const bind = <T,>(name: string, handler: (payload: T) => void) => {
      unsubs.push(listen<T>(name, (e) => handler(e.payload)));
    };

    bind<{ pluginId: string | null }>("artkit://plugins-changed", () => {
      void reloadPlugins();
      notifyDataChanged();
    });
    bind<AppSettings>("artkit://settings-changed", (s) => {
      settingsRef.current = s;
      setSettings(s);
    });
    bind<ShortcutInfo>("artkit://shortcut-changed", (s) => setShortcut(s));
    bind<UpdateState>("artkit://update-changed", (s) => setUpdateState(s));
    bind<{ page: string; params: unknown }>("artkit://navigate", (p) => {
      if (PAGES.includes(p.page as PageKey)) {
        setPage(p.page as PageKey);
        setPageParams(p.params ?? null);
      }
    });
    bind<{ kind: ToastKind; message: string }>("artkit://toast", (t) => toast(t.kind ?? "info", t.message));

    return () => {
      for (const u of unsubs) void u.then((off) => off());
    };
  }, [reloadPlugins, notifyDataChanged, toast]);

  // Theme handling
  const theme = settings?.general.theme ?? "system";
  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      applyTheme(resolveTheme(theme));
    };
    apply();
    if (theme === "system") {
      mq.addEventListener("change", apply);
      return () => mq.removeEventListener("change", apply);
    }
  }, [theme]);

  // 性能模式：通过根节点属性让宿主与功能窗口统一关闭动画、毛玻璃与阴影。
  const performanceMode = !!settings?.general.performanceMode;
  useEffect(() => {
    const el = document.documentElement;
    if (performanceMode) el.dataset.perf = "on";
    else delete el.dataset.perf;
  }, [performanceMode]);

  const navigate = useCallback((p: PageKey, params?: unknown) => {
    setPage(p);
    setPageParams(params ?? null);
  }, []);

  const saveSettings = useCallback(
    async (next: AppSettings): Promise<boolean> => {
      const seq = ++saveSeqRef.current;
      const prev = settingsRef.current;
      // Optimistic update so switches feel instant.
      setSettings(next);
      settingsRef.current = next;
      const task = saveQueueRef.current.then(async () => {
        try {
          const res = await api.updateSettings(next);
          if (seq === saveSeqRef.current) {
            setSettings(res.settings);
            settingsRef.current = res.settings;
            setShortcut(res.shortcut);
            for (const w of res.warnings) toast("info", w);
            if (res.shortcut.error) toast("error", res.shortcut.error);
          }
          return true;
        } catch (e) {
          toast("error", errText(e));
          if (seq === saveSeqRef.current) {
            if (prev) {
              setSettings(prev);
              settingsRef.current = prev;
            }
            void api.bootstrap().then(applyBootstrap).catch(() => undefined);
          }
          return false;
        }
      });
      saveQueueRef.current = task.then(() => undefined);
      return task;
    },
    [applyBootstrap, toast],
  );

  const patchSettings = useCallback(
    async (mutator: (draft: AppSettings) => void): Promise<boolean> => {
      const current = settingsRef.current;
      if (!current) return false;
      const draft: AppSettings = JSON.parse(JSON.stringify(current));
      mutator(draft);
      return saveSettings(draft);
    },
    [saveSettings],
  );

  const value = useMemo<AppContextValue | null>(() => {
    if (!settings) return null;
    return {
      ready,
      bootError,
      appVersion,
      plugins,
      settings,
      shortcut,
      updateState,
      paths,
      page,
      pageParams,
      dataVersion,
      navigate,
      reload,
      reloadPlugins,
      notifyDataChanged,
      saveSettings,
      patchSettings,
      toast,
    };
  }, [
    ready,
    bootError,
    appVersion,
    plugins,
    settings,
    shortcut,
    updateState,
    paths,
    page,
    pageParams,
    dataVersion,
    navigate,
    reload,
    reloadPlugins,
    notifyDataChanged,
    saveSettings,
    patchSettings,
    toast,
  ]);

  if (!value) {
    return (
      <div className="flex h-full items-center justify-center bg-background text-muted">
        <div className="flex flex-col items-center gap-3">
          <img src="/icon.png" alt="铜锣烧工具箱" className="h-14 w-14 rounded-2xl opacity-90" />
          <div className="text-sm">{bootError ? `启动失败：${bootError}` : "正在加载铜锣烧工具箱…"}</div>
        </div>
      </div>
    );
  }
  return <AppContext.Provider value={value}>{children}</AppContext.Provider>;
}