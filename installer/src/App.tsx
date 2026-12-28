import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import {
  ArrowLeft,
  ArrowRight,
  ArrowUpCircle,
  Camera,
  ChartPie,
  Check,
  CircleAlert,
  Download,
  FolderOpen,
  HardDrive,
  ImageDown,
  Images,
  Info,
  LibraryBig,
  LayoutGrid,
  LoaderCircle,
  Lock,
  Minus,
  Palette,
  Pipette,
  Repeat,
  Rocket,
  Ruler,
  Scan,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  api,
  formatBytes,
    onProgress,
  PERMISSION_LABELS,
  type DirStatus,
  type InitInfo,
  type InstallResult,
  type PluginOption,
  type Progress,
  type UninstallResult,
} from "./api";
import { INSTALLER_LANGS, normalizeLang, useInstallerI18n } from "./i18n";

type InstallStep = "welcome" | "plugins" | "location" | "installing" | "done";
type UninstallStep = "confirm" | "removing" | "removed";

const PLUGIN_ICONS: Record<string, typeof Pipette> = {
  "color-picker": Pipette,
  "reference-finder": Images,
  "asset-library": LibraryBig,
  "drawing-assistant": LayoutGrid,
  "palette-manager": Palette,
  "color-converter": Repeat,
  "color-analyzer": ChartPie,
  "screen-ruler": Ruler,
  screenshot: Camera,
  "image-converter": Images,
  "pixel-measure": Scan,
  "image-color-extractor": ImageDown,
  "reference-board": LayoutGrid,
};

function PluginGlyph({ folder, className }: { folder: string; className?: string }) {
  const Icon = PLUGIN_ICONS[folder] ?? Sparkles;
  return <Icon className={className} />;
}

function Button({
  children,
  onClick,
  variant = "ghost",
  disabled,
  busy,
  className = "",
}: {
  children: ReactNode;
  onClick?: () => void;
  variant?: "primary" | "ghost" | "danger" | "soft";
  disabled?: boolean;
  busy?: boolean;
  className?: string;
}) {
  const base =
    "inline-flex shrink-0 items-center justify-center gap-2 whitespace-nowrap rounded-lg px-4 py-2 text-[13px] font-medium transition-colors duration-150 disabled:cursor-not-allowed disabled:opacity-45 focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60";
  const styles: Record<string, string> = {
    primary:
      "bg-gradient-to-r from-accent to-accent-2 text-white shadow-[0_6px_20px_-6px_rgba(124,108,255,0.65)] hover:brightness-110 active:brightness-95",
    ghost: "border border-line bg-panel-2/60 text-slate-200 hover:bg-panel-2 hover:border-slate-600",
    soft: "bg-panel-2/60 text-slate-300 hover:bg-panel-2",
    danger: "bg-danger/90 text-white hover:bg-danger",
  };
  return (
    <button type="button" className={`${base} ${styles[variant]} ${className}`} onClick={onClick} disabled={disabled || busy}>
      {busy && <LoaderCircle className="h-4 w-4 ak-spin" />}
      {children}
    </button>
  );
}

function ErrorBox({ message, onDismiss }: { message: string; onDismiss?: () => void }) {
  if (!message) return null;
  return (
    <div className="ak-fade flex items-start gap-2.5 rounded-lg border border-danger/35 bg-danger/10 px-3.5 py-2.5 text-[12.5px] leading-relaxed text-red-200">
      <CircleAlert className="mt-0.5 h-4 w-4 shrink-0 text-danger" />
      <div className="min-w-0 flex-1 break-words">{message}</div>
      {onDismiss && (
        <button type="button" onClick={onDismiss} className="rounded p-0.5 text-red-300/80 hover:bg-danger/20 hover:text-white">
          <X className="h-3.5 w-3.5" />
        </button>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- step bar

const INSTALL_STEPS: { key: InstallStep; label: string }[] = [
  { key: "welcome", label: "欢迎" },
  { key: "plugins", label: "选择功能" },
  { key: "location", label: "安装位置" },
  { key: "done", label: "完成" },
];

function StepBar({ current }: { current: InstallStep }) {
  const { t } = useInstallerI18n();
  const indexOf = (key: InstallStep) => {
    if (key === "installing") return 3;
    return INSTALL_STEPS.findIndex((s) => s.key === key);
  };
  const currentIdx = indexOf(current);
  return (
    <div className="flex items-center justify-center gap-1.5 border-b border-line/70 bg-ink px-7 py-3">
      {INSTALL_STEPS.map((s, i) => {
        const done = i < currentIdx;
        const active = i === currentIdx;
        return (
          <div key={s.key} className="flex items-center gap-1.5">
            <div className="flex items-center gap-2">
              <span
                className={`flex h-5 w-5 items-center justify-center rounded-full text-[10.5px] font-semibold transition-colors ${
                  done
                    ? "bg-accent/25 text-accent-2"
                    : active
                      ? "bg-gradient-to-br from-accent to-accent-2 text-white"
                      : "bg-panel-2 text-muted"
                }`}
              >
                {done ? <Check className="h-3 w-3" /> : i + 1}
              </span>
              <span className={`text-[12.5px] ${active ? "font-medium text-white" : done ? "text-slate-300" : "text-muted"}`}>{t(`step.${s.key}`)}</span>
            </div>
            {i < INSTALL_STEPS.length - 1 && (
              <div className={`mx-2 h-px w-14 ${i < currentIdx ? "bg-accent/50" : "bg-line"}`} />
            )}
          </div>
        );
      })}
    </div>
  );
}

function TitleBar() {
  const { t, lang, setLang } = useInstallerI18n();
  return (
    <div className="flex h-9 shrink-0 items-center border-b border-line/50 bg-ink px-2">
      <div data-tauri-drag-region className="h-full min-w-0 flex-1" />
      <select
        aria-label="Language"
        value={lang}
        onChange={(e) => setLang(normalizeLang(e.target.value))}
        className="mr-1 h-6 cursor-pointer rounded-md border border-line bg-panel px-1.5 text-[11px] text-slate-200 outline-none hover:border-slate-500"
      >
        {INSTALLER_LANGS.map((item) => (
          <option key={item.id} value={item.id} className="bg-panel text-slate-100">
            {item.label}
          </option>
        ))}
      </select>
      <button
        type="button"
        aria-label={t("common.minimize")}
        title={t("common.minimize")}
        onClick={() => void getCurrentWindow().minimize().catch(() => undefined)}
        className="flex h-7 w-8 items-center justify-center rounded-md text-muted transition-colors hover:bg-panel-2 hover:text-slate-100"
      >
        <Minus className="h-3.5 w-3.5" />
      </button>
      <button
        type="button"
        aria-label={t("common.close")}
        title={t("common.close")}
        onClick={() => void getCurrentWindow().close().catch(() => undefined)}
        className="flex h-7 w-8 items-center justify-center rounded-md text-muted transition-colors hover:bg-danger/80 hover:text-white"
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}

// ---------------------------------------------------------------- main

export default function App() {
  const { t } = useInstallerI18n();
  const [info, setInfo] = useState<InitInfo | null>(null);
  const [bootError, setBootError] = useState("");

  useEffect(() => {
    api
      .init()
      .then(setInfo)
      .catch((e) => setBootError(String(e)));
  }, []);

  if (bootError) {
    return (
      <div className="flex h-full flex-col bg-ink">
        <TitleBar />
        <div className="flex flex-1 flex-col items-center justify-center gap-4 p-8 text-center">
          <CircleAlert className="h-10 w-10 text-danger" />
          <div className="text-base font-semibold">{t("boot.failed")}</div>
          <div className="max-w-md text-[13px] text-muted">{bootError}</div>
          <Button onClick={() => api.close()}>{t("common.close")}</Button>
        </div>
      </div>
    );
  }
  if (!info) {
    return (
      <div className="flex h-full flex-col bg-ink">
        <TitleBar />
        <div className="flex flex-1 items-center justify-center gap-3 text-[13px] text-muted">
          <LoaderCircle className="h-4 w-4 ak-spin" /> {t("boot.init")}
        </div>
      </div>
    );
  }
  return info.uninstallMode ? <UninstallWizard info={info} /> : <InstallWizard info={info} />;
}

// ---------------------------------------------------------------- install wizard

function pluginText(t: (key: string, vars?: Record<string, string | number>) => string, p: PluginOption, field: "name" | "desc"): string {
  const key = `plugin.${p.id.replace(/^com\.artkit\./, "")}.${field === "name" ? "name" : "desc"}`;
  const value = t(key);
  return value === key ? (field === "name" ? p.name : p.description) : value;
}

function InstallWizard({ info }: { info: InitInfo }) {
  const { t, lang } = useInstallerI18n();
  const [step, setStep] = useState<InstallStep>("welcome");
  const [selected, setSelected] = useState<Set<string>>(() => new Set(info.plugins.filter((p) => p.installed || p.defaultSelected).map((p) => p.id)));
  const [installDir, setInstallDir] = useState(info.defaultDir);
  const [dirStatus, setDirStatus] = useState<DirStatus | null>(null);
  const [checkingDir, setCheckingDir] = useState(false);
  const [desktopShortcut, setDesktopShortcut] = useState(true);
  const [launchAfter, setLaunchAfter] = useState(true);
  const [error, setError] = useState("");
  const [progress, setProgress] = useState<Progress>({ percent: 0, stage: "idle", message: "" });
  const [result, setResult] = useState<InstallResult | null>(null);
  const [requiredBytes, setRequiredBytes] = useState(info.coreBytes);
  const checkSeq = useRef(0);

  const selectedIds = useMemo(() => info.plugins.filter((p) => p.stage === "stable" && selected.has(p.id)).map((p) => p.id), [info.plugins, selected]);
  const stablePlugins = useMemo(() => info.plugins.filter((p) => p.stage === "stable"), [info.plugins]);
  const installedAvailable = useMemo(() => info.plugins.filter((p) => p.stage === "stable" && p.installed), [info.plugins]);
  const updatablePlugins = useMemo(() => installedAvailable.filter((p) => p.updateAvailable), [installedAvailable]);
  const newerInstalledPlugins = useMemo(() => installedAvailable.filter((p) => p.installedNewer), [installedAvailable]);
  const selectedInstalledCount = selectedIds.filter((id) => info.plugins.find((p) => p.id === id)?.installed).length;
  const selectedUpgradeCount = selectedIds.filter((id) => info.plugins.find((p) => p.id === id)?.updateAvailable).length;

  // Live: required bytes = core + selected features (dependencies are resolved
  // and included by the installer backend before copying).
  useEffect(() => {
    setRequiredBytes(info.coreBytes + info.plugins.filter((p) => p.stage === "stable" && selected.has(p.id)).reduce((a, p) => a + p.sizeBytes, 0));
  }, [info, selected]);

  const checkDir = useCallback(async (value: string) => {
    const seq = ++checkSeq.current;
    setCheckingDir(true);
    try {
      const st = await api.checkDir(value);
      if (seq === checkSeq.current) setDirStatus(st);
    } catch (e) {
      if (seq === checkSeq.current) setDirStatus({ path: value, valid: false, exists: false, isNonEmpty: false, freeBytes: 0, message: String(e) });
    } finally {
      if (seq === checkSeq.current) setCheckingDir(false);
    }
  }, []);

  // Validate the directory whenever we reach the location page or the path changes.
  useEffect(() => {
    if (step !== "location") return;
    const t = setTimeout(() => void checkDir(installDir), 180);
    return () => clearTimeout(t);
  }, [step, installDir, checkDir]);

  const toggle = (p: PluginOption) => {
    if (p.stage !== "stable" || p.installed) return;
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(p.id)) next.delete(p.id);
      else next.add(p.id);
      return next;
    });
  };

  const browse = async () => {
    try {
      const picked = await api.pickFolder(installDir, t("location.title"));
      if (picked) setInstallDir(picked);
    } catch (e) {
      setError(String(e));
    }
  };

  const spaceOk = dirStatus && dirStatus.valid && dirStatus.freeBytes >= requiredBytes + 32 * 1024 * 1024;

  const startInstall = async () => {
    setError("");
    setProgress({ percent: 0, stage: "start", message: t("common.pleaseWait") });
    setStep("installing");
    const unlisten = await onProgress((p) => setProgress(p));
    try {
      const res = await api.run({
        dir: installDir,
        plugins: selectedIds,
        desktopShortcut,
        createShortcuts: true,
        launchAfter,
        language: lang,
      });
      setResult(res);
      setStep("done");
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
      setStep("location");
    } finally {
      unlisten();
    }
  };

  const finish = () => void api.close();

  return (
    <div className="flex h-full flex-col bg-ink text-slate-100">
      <TitleBar />
      <StepBar current={step} />

      {/* 注意：内容可能因更新提示/错误提示变高；用 min-h-full + 纵向内边距，避免 h-full + justify-center 把顶部内容裁到滚动区外 */}
      <div className="relative min-h-0 flex-1 overflow-y-auto">
        {step === "welcome" && (
          <div className="ak-fade flex min-h-full w-full flex-col items-center justify-center gap-0 px-10 py-5 text-center">
            <div className="relative mb-4 shrink-0">
              <div className="absolute inset-0 rounded-[26px] bg-accent/40 blur-2xl" />
              <img src="/icon.png" alt={t("app.name")} className="relative h-20 w-20 rounded-[22px] shadow-2xl" draggable={false} />
            </div>
            <h1 className="shrink-0 text-[26px] font-semibold tracking-tight">{t("app.name")}</h1>
            <div className="mt-1 shrink-0 bg-gradient-to-r from-accent-2 to-accent bg-clip-text text-[13.5px] font-medium text-transparent">{t("app.tagline")}</div>
            <p className="mt-2 max-w-md shrink-0 text-[13px] leading-relaxed text-muted">{t("app.desc")}</p>

            {info.coreUpdateAvailable && info.existingVersion && (
              <div className="mt-3 flex w-full max-w-[600px] shrink-0 items-start gap-2 rounded-lg border border-amber-400/35 bg-amber-400/10 px-3 py-2 text-left text-[12px] leading-relaxed text-amber-100">
                <ArrowUpCircle className="mt-0.5 h-4 w-4 shrink-0 text-amber-300" />
                <span>
                  {t("welcome.update", { name: t("app.name"), old: info.existingVersion, new: info.payloadVersion ?? info.appVersion })}
                </span>
              </div>
            )}

            <div className="mt-3 flex w-full max-w-[600px] shrink-0 items-start gap-2 rounded-lg border border-line bg-panel/60 px-3 py-2 text-left text-[11.5px] leading-relaxed text-muted">
              <Info className="mt-0.5 h-3.5 w-3.5 shrink-0 text-slate-400" />
              <span>{t("welcome.av")}</span>
            </div>

            {!info.payloadReady && (
              <div className="mt-3 w-full max-w-[600px] shrink-0">
                <ErrorBox message={t("welcome.noPayload")} />
              </div>
            )}
            {error && (
              <div className="mt-3 w-full max-w-[600px] shrink-0">
                <ErrorBox message={error} onDismiss={() => setError("")} />
              </div>
            )}
          </div>
        )}

        {step === "plugins" && (
          <div className="ak-fade flex h-full flex-col px-7 py-5">
            <h2 className="text-[19px] font-semibold">{t("plugins.title")}</h2>
            <p className="mt-1 text-[12.5px] leading-relaxed text-muted">{t("plugins.desc")}</p>
            {installedAvailable.length > 0 && (
              <div className="mt-3 flex items-start gap-2 rounded-lg border border-accent/30 bg-accent/10 px-3 py-2 text-left text-[12px] leading-relaxed text-indigo-200">
                <Info className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <span>
                  {t("plugins.detected", {
                    count: installedAvailable.length,
                    names: installedAvailable.map((p) => pluginText(t, p, "name")).join(t("listSeparator")),
                  })}
                  {updatablePlugins.length > 0
                    ? ` ${t("plugins.updatable", {
                        count: updatablePlugins.length,
                        names: updatablePlugins
                          .map((p) => `${pluginText(t, p, "name")} v${p.installedVersion} → v${p.version}`)
                          .join(t("listSeparator")),
                      })}`
                    : ` ${t("plugins.latest")}`}
                  {newerInstalledPlugins.length > 0 && (
                    <> {t("plugins.newer", {
                      names: newerInstalledPlugins
                        .map((p) => `${pluginText(t, p, "name")} v${p.installedVersion}`)
                        .join(t("listSeparator")),
                    })}</>
                  )}
                </span>
              </div>
            )}

            <div className="mt-4 flex-1 space-y-2.5 overflow-y-auto pr-1">
              {stablePlugins.map((p) => (
                <PluginRow key={p.id} p={p} checked={selected.has(p.id)} onToggle={() => toggle(p)} />
              ))}
            </div>
          </div>
        )}

        {step === "location" && (
          <div className="ak-fade flex h-full flex-col px-7 py-5">
            <h2 className="text-[19px] font-semibold">{t("location.title")}</h2>

            <label className="mt-5 block text-[12px] font-medium text-slate-300">{t("location.dir")}</label>
            <div className="mt-1.5 flex gap-2">
              <div className="relative flex-1">
                <FolderOpen className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted" />
                <input
                  value={installDir}
                  onChange={(e) => setInstallDir(e.target.value)}
                  spellCheck={false}
                  className={`h-10 w-full rounded-lg border bg-panel px-3 pl-9 text-[13px] text-slate-100 outline-none transition-colors placeholder:text-muted focus:border-accent/70 ${
                    dirStatus && !dirStatus.valid ? "border-danger/60" : "border-line"
                  }`}
                  placeholder={t("location.placeholder")}
                />
              </div>
              <Button variant="ghost" onClick={browse} className="h-10">
                <FolderOpen className="h-4 w-4" /> {t("common.browse")}
              </Button>
            </div>

            {(checkingDir && !dirStatus) || (dirStatus && (!dirStatus.valid || !spaceOk)) ? (
              <div className="mt-3">
                {checkingDir && !dirStatus ? (
                  <div className="flex items-center gap-2 text-[12.5px] text-muted">
                    <LoaderCircle className="h-3.5 w-3.5 ak-spin" /> {t("location.checking")}
                  </div>
                ) : dirStatus && !dirStatus.valid ? (
                  <ErrorBox message={dirStatus.message} />
                ) : dirStatus ? (
                  <ErrorBox
                    message={t("location.noSpace", {
                      need: formatBytes(requiredBytes + 32 * 1024 * 1024),
                      free: formatBytes(dirStatus.freeBytes),
                    })}
                  />
                ) : null}
              </div>
            ) : null}

            <div className="mt-4 grid grid-cols-2 gap-2.5">
              <SummaryTile
                icon={<Download className="h-4 w-4 text-accent-2" />}
                label={info.coreUpdateAvailable ? t("location.upgrade") : t("location.install")}
                value={t("location.appLine", {
                  ver: info.payloadVersion ?? info.appVersion,
                  old: info.coreUpdateAvailable && info.existingVersion ? t("location.prevVersion", { ver: info.existingVersion }) : "",
                  count: selectedIds.length,
                })}
              />
              <SummaryTile icon={<HardDrive className="h-4 w-4 text-accent-2" />} label={t("location.spaceLabel")} value={t("location.approx", { size: formatBytes(requiredBytes) })} />
            </div>

            <div className="mt-4 space-y-2.5">
              <CheckLine checked={desktopShortcut} onChange={setDesktopShortcut} label={t("location.desktop")} />
              <CheckLine checked={launchAfter} onChange={setLaunchAfter} label={t("location.launch", { name: t("app.name") })} />
            </div>

            {error && (
              <div className="mt-3">
                <ErrorBox message={error} onDismiss={() => setError("")} />
              </div>
            )}
          </div>
        )}

        {step === "installing" && (
          <div className="ak-fade flex h-full flex-col items-center justify-center px-16 text-center">
            <div className="relative mb-6">
              <div className="absolute inset-0 rounded-full bg-accent/30 blur-2xl" />
              <img src="/icon.png" alt="" className="relative h-20 w-20 rounded-[22px]" draggable={false} />
            </div>
            <div className="text-[18px] font-semibold">{t("installing.title", { name: t("app.name") })}</div>
            <div className="mt-1.5 text-[12.5px] text-muted">{progress.message || t("common.pleaseWait")}</div>
            <div className="mt-6 w-full max-w-[460px]">
              <div className="h-2 overflow-hidden rounded-full bg-panel-2">
                <div
                  className="h-full rounded-full bg-gradient-to-r from-accent to-accent-2 transition-[width] duration-200 ease-out"
                  style={{ width: `${Math.max(2, Math.min(100, progress.percent))}%` }}
                />
              </div>
              <div className="mt-2 flex justify-between text-[11.5px] text-muted">
                <span>{stageLabel(progress.stage, t)}</span>
                <span className="tabular-nums text-slate-300">{Math.round(progress.percent)}%</span>
              </div>
            </div>
          </div>
        )}

        {step === "done" && result && (
          <div className="ak-fade flex h-full flex-col items-center justify-center px-12 text-center">
            <div className="relative mb-5">
              <div className="absolute inset-0 rounded-full bg-emerald-400/25 blur-2xl" />
              <div className="relative flex h-20 w-20 items-center justify-center rounded-full bg-gradient-to-br from-emerald-400 to-teal-500 shadow-xl">
                <Check className="h-10 w-10 text-white" strokeWidth={3} />
              </div>
            </div>
            <h2 className="text-[22px] font-semibold">{info.coreUpdateAvailable ? t("done.updated") : t("done.installed")}</h2>
            <p className="mt-1.5 text-[13px] text-muted">
              {t("done.summary", {
                name: t("app.name"),
                ver: result.version,
                action: info.coreUpdateAvailable ? t("done.actionUpdated") : t("done.actionInstalled"),
                dir: result.dir,
              })}
            </p>
            {result.updatedFeatures.length > 0 && (
              <p className="mt-2 text-[12px] text-amber-200">
                {t("done.upgradedFeatures", {
                  count: result.updatedFeatures.length,
                  names: result.updatedFeatures.map((id) => {
                    const p = info.plugins.find((x) => x.id === id);
                    return `${p ? pluginText(t, p, "name") : id}${p?.installedVersion ? ` v${p.installedVersion} → v${p.version}` : ""}`;
                  }).join(t("listSeparator")),
                })}
              </p>
            )}

            <div className="mt-5 flex max-w-[560px] flex-wrap justify-center gap-2">
              {result.installedFeatures.length === 0 && (
                <span className="rounded-full border border-line bg-panel-2/70 px-2.5 py-1 text-[12px] text-muted">{t("done.noFeatures")}</span>
              )}
              {result.installedFeatures.map((id) => {
                const p = info.plugins.find((x) => x.id === id);
                const updated = result.updatedFeatures.includes(id);
                return (
                  <span key={id} className={`inline-flex items-center gap-1.5 rounded-full border px-3 py-1 text-[12px] ${updated ? "border-amber-400/45 bg-amber-400/15 text-amber-100" : "border-accent/35 bg-accent/15 text-indigo-200"}`}>
                    <PluginGlyph folder={p?.folder ?? id} className="h-3.5 w-3.5" /> {p ? pluginText(t, p, "name") : id}
                    {updated && <span className="text-[10.5px] text-amber-300">{t("done.updatedTag")}</span>}
                  </span>
                );
              })}
            </div>

            <div className="mt-4 flex items-center gap-4 text-[12px] text-muted">
              <span>{t("done.elapsed", { value: result.elapsedMs < 1000 ? `${result.elapsedMs} ms` : t("done.seconds", { n: (result.elapsedMs / 1000).toFixed(1) }) })}</span>
              <span className="h-3 w-px bg-line" />
              <span>{t("done.written", { value: formatBytes(result.bytesWritten) })}</span>
              <span className="h-3 w-px bg-line" />
              <span>{result.launched ? t("done.launched", { name: t("app.name") }) : launchAfter ? t("done.manualLaunch", { name: t("app.name") }) : t("done.notLaunched", { name: t("app.name") })}</span>
            </div>

            </div>
        )}
      </div>

      <Footer
        left={
          step === "done" && result ? (
            <span className="text-[11.5px] text-muted">{t("done.uninstaller", { path: `${result.dir}\\uninstall.exe` })}</span>
          ) : undefined
        }
      >
        {step === "welcome" && (
          <Button variant="primary" onClick={() => setStep("plugins")} disabled={!info.payloadReady}>
            {t("footer.select")} <ArrowRight className="h-4 w-4" />
          </Button>
        )}
        {step === "plugins" && (
          <>
            <span className="mr-auto min-w-0 truncate text-[12px] text-muted">
              {t("footer.selected", { sel: selectedIds.length, total: stablePlugins.length })}
              {selectedInstalledCount > 0 && (
                <span>
                  {" "}{t("footer.selectedInstalled", {
                    count: selectedInstalledCount,
                    updates: selectedUpgradeCount > 0 ? t("footer.updates", { count: selectedUpgradeCount }) : ` ${t("footer.kept")}`,
                  })}
                </span>
              )}
              {selectedIds.length > 0 && <span> {t("footer.approx", { size: formatBytes(requiredBytes) })}</span>}
            </span>
            <Button variant="ghost" onClick={() => setStep("welcome")}>
              <ArrowLeft className="h-4 w-4" /> {t("footer.prev")}
            </Button>
            <Button variant="primary" onClick={() => setStep("location")} disabled={!info.payloadReady}>
              {t("footer.next")} <ArrowRight className="h-4 w-4" />
            </Button>
          </>
        )}
        {step === "location" && (
          <>
            <Button variant="ghost" onClick={() => setStep("plugins")}>
              <ArrowLeft className="h-4 w-4" /> {t("footer.prev")}
            </Button>
            <div className="flex-1" />
            <Button variant="ghost" onClick={finish}>
              {t("common.cancel")}
            </Button>
            <Button variant="primary" onClick={() => void startInstall()} disabled={!spaceOk || !info.payloadReady}>
              <Rocket className="h-4 w-4" /> {t("footer.start")}
            </Button>
          </>
        )}
        {step === "installing" && (
          <>
            <span className="mr-auto text-[12px] text-muted">{t("installing.keepOpen")}</span>
            <Button variant="primary" disabled busy>
              {t("installing.action")}
            </Button>
          </>
        )}
        {step === "done" && result && (
          <>
            <div className="flex-1" />
            <Button variant="ghost" onClick={() => void api.launch(result.dir).catch((e) => setError(String(e)))}>
              <Rocket className="h-4 w-4" /> {t("footer.launch", { name: t("app.name") })}
            </Button>
            <Button variant="primary" onClick={finish}>
              {t("footer.finish")}
            </Button>
          </>
        )}
      </Footer>
    </div>
  );
}

function Footer({ children, left }: { children: ReactNode; left?: ReactNode }) {
  return (
    <div className="flex items-center gap-3 border-t border-line/70 bg-panel/70 px-7 py-3.5">
      <div className="min-w-0 flex-1 truncate">{left}</div>
      <div className="flex shrink-0 items-center gap-2.5">{children}</div>
    </div>
  );
}

function PluginRow({ p, checked, onToggle }: { p: PluginOption; checked: boolean; onToggle: () => void }) {
  const { t } = useInstallerI18n();
  const locked = p.installed;
  const name = pluginText(t, p, "name");
  const desc = pluginText(t, p, "desc");
  return (
    <button
      type="button"
      onClick={locked ? undefined : onToggle}
      disabled={locked}
      title={
        locked
          ? p.updateAvailable
            ? t("plugins.lockedUpdateTip", { old: p.installedVersion ?? "", new: p.version, name: t("app.name") })
            : p.installedNewer
              ? t("plugins.lockedNewerTip", { old: p.installedVersion ?? "" })
              : t("plugins.lockedKeepTip", { name: t("app.name") })
          : undefined
      }
      className={`flex w-full items-start gap-3 rounded-xl border px-3.5 py-3 text-left transition-colors ${
        locked
          ? "cursor-default border-accent/55 bg-accent/[0.09]"
          : checked
            ? "border-accent/55 bg-accent/[0.09]"
            : "border-line bg-panel/70 hover:border-slate-600 hover:bg-panel-2/70"
      }`}
    >
      <span
        className={`mt-0.5 flex h-[18px] w-[18px] shrink-0 items-center justify-center rounded-[5px] border transition-colors ${
          checked ? "border-transparent bg-gradient-to-br from-accent to-accent-2" : "border-slate-500 bg-transparent"
        }`}
      >
        {checked && <Check className="h-3 w-3 text-white" strokeWidth={3.2} />}
      </span>
      <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-accent/25 to-accent-2/15 text-accent-2">
        <PluginGlyph folder={p.folder} className="h-4.5 w-4.5" />
      </span>
      <span className="min-w-0 flex-1">
        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <span className="text-[14px] font-medium text-slate-50">{name}</span>
          {p.nameEn && p.nameEn !== name && <span className="text-[11.5px] text-muted">{p.nameEn}</span>}
          {locked ? (
            p.updateAvailable ? (
              <span className="inline-flex items-center gap-1 rounded-md bg-amber-400/15 px-1.5 py-px text-[10.5px] font-medium text-amber-300">
                <ArrowUpCircle className="h-2.5 w-2.5" /> {t("plugins.updateBadge", { old: p.installedVersion ?? "", new: p.version })}
              </span>
            ) : p.installedNewer ? (
              <span className="inline-flex items-center gap-1 rounded-md bg-emerald-400/15 px-1.5 py-px text-[10.5px] font-medium text-emerald-300">
                <Lock className="h-2.5 w-2.5" /> {t("plugins.keepNewer", { ver: p.installedVersion ?? "" })}
              </span>
            ) : (
              <span className="inline-flex items-center gap-1 rounded-md bg-emerald-400/15 px-1.5 py-px text-[10.5px] font-medium text-emerald-300">
                <Lock className="h-2.5 w-2.5" /> {t("plugins.installedLatest", { ver: p.installedVersion ?? p.version })}
              </span>
            )
          ) : (
            p.recommended && (
              <span className="rounded-md bg-accent/20 px-1.5 py-px text-[10.5px] font-medium text-indigo-200">{t("plugins.recommended")}</span>
            )
          )}
          <span className="ml-auto shrink-0 text-[11.5px] tabular-nums text-muted">{formatBytes(p.sizeBytes)}</span>
        </span>
        <span className="mt-1 block text-[12px] leading-relaxed text-slate-400">{desc}</span>
        <span className="mt-1.5 flex flex-wrap items-center gap-1.5">
          {p.shortcutDefault && (
            <span className="rounded-md border border-line bg-panel-2/70 px-1.5 py-px text-[10.5px] text-slate-300">{t("plugins.shortcut", { key: p.shortcutDefault })}</span>
          )}
          {p.permissions.map((perm) => (
            <span key={perm} className="rounded-md border border-line/80 bg-panel-2/40 px-1.5 py-px text-[10.5px] text-muted">
              {t(`perms.${perm}`) === `perms.${perm}` ? (PERMISSION_LABELS[perm] ?? perm) : t(`perms.${perm}`)}
            </span>
          ))}
        </span>
      </span>
    </button>
  );
}

function SummaryTile({ icon, label, value }: { icon: ReactNode; label: string; value: string }) {
  return (
    <div className="rounded-xl border border-line bg-panel/70 px-3.5 py-2.5">
      <div className="flex items-center gap-1.5 text-[11.5px] text-muted">
        {icon}
        {label}
      </div>
      <div className="mt-1 truncate text-[13px] font-medium text-slate-100">{value}</div>
    </div>
  );
}

function CheckLine({ checked, onChange, label }: { checked: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <button type="button" onClick={() => onChange(!checked)} className="flex w-full items-center gap-2.5 text-left">
      <span
        className={`flex h-[17px] w-[17px] items-center justify-center rounded-[5px] border transition-colors ${
          checked ? "border-transparent bg-gradient-to-br from-accent to-accent-2" : "border-slate-500"
        }`}
      >
        {checked && <Check className="h-3 w-3 text-white" strokeWidth={3.2} />}
      </span>
      <span className="text-[12.5px] text-slate-200">{label}</span>
    </button>
  );
}

function stageLabel(stage: string, t: (key: string, vars?: Record<string, string | number>) => string): string {
  switch (stage) {
    case "prepare":
      return t("stage.prepare");
    case "core":
      return t("stage.core");
    case "plugins":
      return t("stage.features");
    case "shortcuts":
      return t("stage.shortcuts");
    case "registry":
      return t("stage.register");
    case "launch":
      return t("stage.launch", { name: t("app.name") });
    case "done":
      return t("stage.done");
    default:
      return t("stage.wait");
  }
}

// ---------------------------------------------------------------- uninstall wizard

function UninstallWizard({ info }: { info: InitInfo }) {
  const { t } = useInstallerI18n();
  const dir = info.uninstallDir ?? "";
  const [step, setStep] = useState<UninstallStep>("confirm");
  const [removeUserData, setRemoveUserData] = useState(false);
  const [error, setError] = useState("");
  const [progress, setProgress] = useState<Progress>({ percent: 0, stage: "idle", message: "" });
  const [result, setResult] = useState<UninstallResult | null>(null);

  const run = async () => {
    setError("");
    setProgress({ percent: 0, stage: "start", message: t("common.pleaseWait") });
    setStep("removing");
    const unlisten = await onProgress((p) => setProgress(p));
    try {
      const res = await api.uninstall({ dir: dir || null, removeUserData });
      setResult(res);
      setStep("removed");
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
      setStep("confirm");
    } finally {
      unlisten();
    }
  };

  return (
    <div className="flex h-full flex-col bg-ink text-slate-100">
      <TitleBar />
      <div className="relative flex-1 overflow-y-auto">
        {step === "confirm" && (
          <div className="ak-fade flex h-full flex-col items-center justify-center px-12 text-center">
            <div className="mb-4 flex h-16 w-16 items-center justify-center rounded-2xl bg-danger/15 text-danger">
              <Trash2 className="h-8 w-8" />
            </div>
            <h2 className="text-[21px] font-semibold">{t("uninstall.title", { name: t("app.name") })}</h2>
            <p className="mt-2 max-w-[520px] text-[13px] leading-relaxed text-muted">
              {t("uninstall.desc", {
                ver: info.uninstallVersion ? t("uninstall.curVer", { ver: info.uninstallVersion }) : "",
              })}
            </p>
            <div className="mt-2 max-w-[560px] break-all rounded-lg border border-line bg-panel px-3.5 py-2 font-mono text-[12px] text-slate-200">{dir || t("uninstall.notFound")}</div>

            <button
              type="button"
              onClick={() => setRemoveUserData((v) => !v)}
              className={`mt-5 flex w-full max-w-[540px] items-start gap-3 rounded-xl border px-4 py-3 text-left transition-colors ${
                removeUserData ? "border-danger/50 bg-danger/10" : "border-line bg-panel/70 hover:bg-panel-2/70"
              }`}
            >
              <span
                className={`mt-0.5 flex h-[17px] w-[17px] shrink-0 items-center justify-center rounded-[5px] border ${
                  removeUserData ? "border-transparent bg-danger" : "border-slate-500"
                }`}
              >
                {removeUserData && <Check className="h-3 w-3 text-white" strokeWidth={3.2} />}
              </span>
              <span>
                <span className="block text-[13px] font-medium text-slate-100">{t("uninstall.userData")}</span>
                <span className="mt-0.5 block text-[11.5px] leading-relaxed text-muted">
                  {t("uninstall.userDataDesc", {
                    dir: info.userDataDir,
                    missing: info.userDataExists ? "" : t("uninstall.missing"),
                  })}
                </span>
              </span>
            </button>

            {error && (
              <div className="mt-4 w-full max-w-[540px]">
                <ErrorBox message={error} onDismiss={() => setError("")} />
              </div>
            )}
          </div>
        )}
        {step === "removing" && (
          <div className="ak-fade flex h-full flex-col items-center justify-center px-16 text-center">
            <LoaderCircle className="mb-4 h-10 w-10 ak-spin text-danger" />
            <div className="text-[17px] font-semibold">{t("uninstall.inProgress", { name: t("app.name") })}</div>
            <div className="mt-1.5 text-[12.5px] text-muted">{progress.message || t("common.pleaseWait")}</div>
            <div className="mt-6 w-full max-w-[420px]">
              <div className="h-2 overflow-hidden rounded-full bg-panel-2">
                <div className="h-full rounded-full bg-danger transition-[width] duration-200" style={{ width: `${Math.max(2, progress.percent)}%` }} />
              </div>
              <div className="mt-2 text-right text-[11.5px] tabular-nums text-slate-300">{Math.round(progress.percent)}%</div>
            </div>
          </div>
        )}
        {step === "removed" && result && (
          <div className="ak-fade flex h-full flex-col items-center justify-center px-12 text-center">
            <div className="mb-5 flex h-20 w-20 items-center justify-center rounded-full bg-gradient-to-br from-emerald-400 to-teal-500 shadow-xl">
              <Check className="h-10 w-10 text-white" strokeWidth={3} />
            </div>
            <h2 className="text-[22px] font-semibold">{t("uninstall.done")}</h2>
            <p className="mt-2 max-w-[520px] text-[13px] leading-relaxed text-muted">{result.message}</p>
            <div className="mt-2 break-all text-[11.5px] text-muted">{result.dir}</div>
          </div>
        )}
      </div>

      <Footer left={<span className="text-[11.5px] text-muted">{t("uninstall.footer", { name: t("app.name"), dir: info.userDataDir })}</span>}>
        {step === "confirm" && (
          <>
            <Button variant="ghost" onClick={() => void api.close()}>
              {t("common.cancel")}
            </Button>
            <Button variant="danger" onClick={() => void run()} disabled={!dir}>
              <Trash2 className="h-4 w-4" /> {t("uninstall.title", { name: t("app.name") })}
            </Button>
          </>
        )}
        {step === "removing" && <Button variant="danger" disabled busy>{t("uninstall.removing")}</Button>}
        {step === "removed" && (
          <Button variant="primary" onClick={() => void api.close()}>
            {t("footer.finish")}
          </Button>
        )}
      </Footer>
    </div>
  );
}