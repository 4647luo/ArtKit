// 优动漫 PAINT 性能优化（同时覆盖 CSP）：真实性能采样、CPU 多核/GPU/混合基准、
// 大尺寸笔刷参数评估与本地基线、智能资源调度，以及 CSP / 优动漫外部适配（CPU 单核/多核、GPU）。
import { useCallback, useEffect, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  BarChart3,
  CheckCircle2,
  Cpu,
  Gauge,
  Layers,
  Play,
  RefreshCw,
  RotateCcw,
  Save,
  ShieldCheck,
  Sparkles,
  Trash2,
  Zap,
} from "lucide-react";
import { api } from "@/plugin-sdk";

const PLUGIN_ID = "com.artkit.brush-boost";

type TabKey = "monitor" | "bench" | "brush" | "texture" | "adapt";

type GpuPrefInfo = {
  set: boolean;
  raw?: string;
  preference: "high" | "power" | "auto" | string;
  label: string;
};
type InstallReport = {
  found: boolean;
  path: string;
  version: string;
  arch: string;
  running: boolean;
  pid: number;
  priority: string;
  priorityClass: number;
  affinityCores: number;
  affinityTotal: number;
  affinityRestricted: boolean;
  gpuPref: GpuPrefInfo;
};
type CpuSystemInfo = {
  cpuName: string;
  physicalCores: number;
  logicalCores: number;
  smtEnabled: boolean;
  allMask: string;
  physicalMask: string;
  totalRamMb: number;
  availableRamMb: number;
  recommendedMemMb: number;
  gpus: { name: string; vramMb: number }[];
};
type AdaptProfile = { priority: "normal" | "smart" | "high" | string; affinity: "all" | "physical" | string };
type AdaptSettings = {
  autoApply?: boolean;
  keepApplied?: boolean;
  preset?: string;
  profiles?: Record<string, AdaptProfile>;
  autoAppliedPids?: number[];
};
type AdaptPresetDef = {
  key: "balanced" | "performance" | "conservative";
  label: string;
  priority: "normal" | "smart" | "high";
  affinity: "all" | "physical";
  note: string;
};
const ADAPT_PRESETS: AdaptPresetDef[] = [
  { key: "balanced", label: "均衡（推荐）", priority: "smart", affinity: "all", note: "日常推荐，稳定提升响应" },
  { key: "performance", label: "性能优先", priority: "high", affinity: "all", note: "响应最快，适合大尺寸笔刷" },
  { key: "conservative", label: "兼容保守", priority: "normal", affinity: "all", note: "不改优先级，仅解除核心限制" },
];
type ScanResult = {
  ok?: boolean;
  cpuCores?: number;
  system?: CpuSystemInfo;
  csp?: InstallReport;
  udm?: InstallReport;
  adaptProfiles?: Record<string, AdaptProfile>;
  adaptAppliedPids?: number[];
};
type SchedulerState = {
  mode: "monitor" | "auto" | "manual";
  pressureActive: boolean;
  pressureReason: string;
  pressureSinceMs: number;
  highLoadPercent: number;
  lowLoadPercent: number;
  lastAutoCpuPercent: number;
  lastAutoSampleMs: number;
  loweredProcessCount: number;
  boostedTargets: number;
  note: string;
};
type ThreadSample = { tid: number; cpuPercent: number };
type GpuEngine = { name: string; percent: number };
type GpuSample = {
  available: boolean;
  engines: GpuEngine[];
  totalPercent: number;
  dedicatedMemMb: number;
  sharedMemMb: number;
  warmingUp: boolean;
};
type LiveApp = {
  pid: number;
  appId: string;
  name: string;
  exeName: string;
  exePath: string;
  priority: string;
  priorityClass: number;
  affinityCores: number;
  affinityTotal: number;
  affinityRestricted: boolean;
  cpuPercent: number | null;
  coresEquivalent: number | null;
  workingSetMb: number;
  privateMb: number;
  peakWorkingSetMb: number;
  threadsObserved: number;
  threadsActive: number;
  topThreads: ThreadSample[];
  topThreadShare: number | null;
  threadsSumPercent: number;
  classification: string;
  gpu: GpuSample;
  warmingUp: boolean;
};
type LiveResult = {
  ok?: boolean;
  cpuCores?: number;
  systemCpuPercent?: number | null;
  perCore?: number[];
  apps?: LiveApp[];
  scheduler?: SchedulerState;
  sampledAtMs?: number;
};
type Timing = { runs: number[]; minMs: number; avgMs: number; maxMs: number };
type BenchReport = {
  ok: boolean;
  width: number;
  height: number;
  pixels: number;
  threads: number;
  runs: number;
  cpuSingle: Timing;
  cpuMulti: Timing;
  gpu?: Timing | null;
  hybrid?: Timing | null;
  speedupMulti: number;
  speedupGpu?: number | null;
  speedupHybrid?: number | null;
  checksumSingle: string;
  checksumMulti: string;
  exactMatchMulti: boolean;
  gpuDevice: string;
  gpuAvailable: boolean;
  gpuError: string;
  exactMatchGpu: boolean;
  exactMatchHybrid: boolean;
  note: string;
};
type TextureBenchReport = {
  ok: boolean;
  kind: string;
  kindLabel: string;
  description: string;
  textureSize: number;
  canvasSize: number;
  pixels: number;
  threads: number;
  runs: number;
  passes: number;
  cpuSingle: Timing;
  cpuMulti: Timing;
  gpu?: Timing | null;
  hybrid?: Timing | null;
  speedupMulti: number;
  speedupGpu?: number | null;
  speedupHybrid?: number | null;
  checksumSingle: string;
  checksumMulti: string;
  exactMatchMulti: boolean;
  gpuDevice: string;
  gpuAvailable: boolean;
  gpuError: string;
  exactMatchGpu: boolean;
  exactMatchHybrid: boolean;
  note: string;
};
type BrushParams = {
  name: string;
  diameter: number;
  spacing: number;
  textureSize: number;
  tipCount: number;
  textureComplexity: number;
  watercolor: boolean;
  mixing: boolean;
  airbrush: boolean;
  stabilization: number;
  canvasMp: number;
  layers: number;
};
type Recommendation = { priority: string; title: string; detail: string };
type BrushAnalysis = {
  ok: boolean;
  params: BrushParams;
  measuredMs: number;
  score: number;
  level: string;
  threads: number;
  workloadSize: number;
  passes: number;
  factors: string[];
  recommendations: Recommendation[];
  note: string;
};
type Profile = {
  id: string;
  name: string;
  createdAtMs: number;
  params: BrushParams;
  measuredMs?: number;
  score?: number;
  level?: string;
};

const DEFAULT_BRUSH: BrushParams = {
  name: "大尺寸水彩笔刷",
  diameter: 600,
  spacing: 4,
  textureSize: 1024,
  tipCount: 2,
  textureComplexity: 5,
  watercolor: true,
  mixing: true,
  airbrush: false,
  stabilization: 40,
  canvasMp: 16,
  layers: 8,
};

const TEX_KINDS: { key: string; label: string; hint: string }[] = [
  { key: "paper", label: "纸纹", hint: "纸张纤维纹理，2 次采样" },
  { key: "grain", label: "颗粒 / 噪点", hint: "颗粒相乘调制，2 次采样" },
  { key: "dual", label: "双重笔刷", hint: "主笔尖 + 副笔刷叠印，3 次采样 × 2 遍" },
  { key: "stamp", label: "图章 / 复杂笔尖", hint: "多图章纹理叠印，4 次采样 × 3 遍" },
  { key: "watercolor", label: "水彩 / 混色纹理", hint: "高权重颜料混色，4 次采样 × 2 遍" },
];

const CLASS_LABEL: Record<string, { label: string; cls: string }> = {
  single_thread_bound: { label: "单线程受限", cls: "bg-amber-500/15 text-amber-700 dark:text-amber-300" },
  multi_thread: { label: "多线程并行", cls: "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300" },
  mixed: { label: "混合负载", cls: "bg-sky-500/15 text-sky-700 dark:text-sky-300" },
  light: { label: "轻度负载", cls: "bg-surface-secondary text-muted" },
  warming: { label: "采样中", cls: "bg-surface-secondary text-muted" },
};

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e ?? "操作失败");
}


function Bar({ value, max, tone = "accent" }: { value: number; max: number; tone?: "accent" | "amber" | "emerald" }) {
  const pct = Math.max(0, Math.min(100, max > 0 ? (value / max) * 100 : 0));
  const bg = tone === "amber" ? "bg-amber-500" : tone === "emerald" ? "bg-emerald-500" : "bg-accent";
  return (
    <div className="h-1.5 w-full overflow-hidden rounded-full bg-surface-secondary">
      <div className={`h-full rounded-full ${bg}`} style={{ width: `${pct}%` }} />
    </div>
  );
}

function NumField({
  label,
  value,
  onChange,
  min,
  max,
  step = 1,
  suffix,
}: {
  label: string;
  value: number;
  onChange: (v: number) => void;
  min?: number;
  max?: number;
  step?: number;
  suffix?: string;
}) {
  return (
    <label className="block text-[11.5px] text-muted">
      <span>{label}</span>
      <div className="mt-1 flex items-center gap-1.5">
        <input
          type="number"
          value={value}
          min={min}
          max={max}
          step={step}
          onChange={(e) => onChange(Number(e.target.value))}
          className="h-8 w-full rounded-lg border border-border bg-surface px-2.5 text-[12.5px] text-foreground outline-none focus:border-accent/60"
        />
        {suffix && <span className="shrink-0 text-[11px]">{suffix}</span>}
      </div>
    </label>
  );
}

function Toggle({ label, checked, onChange }: { label: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <button
      type="button"
      onClick={() => onChange(!checked)}
      className={
        "h-8 rounded-lg border px-3 text-[12px] transition-colors " +
        (checked
          ? "border-accent/50 bg-accent/15 text-accent"
          : "border-border bg-surface text-muted hover:text-foreground")
      }
    >
      {label}：{checked ? "开" : "关"}
    </button>
  );
}

export function BrushBoostView() {
  const [tab, setTab] = useState<TabKey>("monitor");
  const [scan, setScan] = useState<ScanResult | null>(null);
  const [scanning, setScanning] = useState(false);
  const [live, setLive] = useState<LiveResult | null>(null);
  const [scheduler, setScheduler] = useState<SchedulerState | null>(null);
  const [boostMode, setBoostMode] = useState<"smart" | "high">("smart");
  const [busyPid, setBusyPid] = useState<number | null>(null);
  const [schedBusy, setSchedBusy] = useState(false);
  const [message, setMessage] = useState<{ kind: "ok" | "err"; text: string } | null>(null);
  const aliveRef = useRef(true);

  const [benchSize, setBenchSize] = useState(1024);
  const [benchBusy, setBenchBusy] = useState(false);
  const [bench, setBench] = useState<BenchReport | null>(null);

  const [brushParams, setBrushParams] = useState<BrushParams>(DEFAULT_BRUSH);
  const [analysis, setAnalysis] = useState<BrushAnalysis | null>(null);
  const [analyzing, setAnalyzing] = useState(false);
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [baseline, setBaseline] = useState<Profile | null>(null);
  const [profileDir, setProfileDir] = useState("");

  const [texKind, setTexKind] = useState("paper");
  const [texSize, setTexSize] = useState(512);
  const [texCanvasSize, setTexCanvasSize] = useState(512);
  const [texBusy, setTexBusy] = useState(false);
  const [texReport, setTexReport] = useState<TextureBenchReport | null>(null);
  const [adaptBusy, setAdaptBusy] = useState<string | null>(null);
  const [adaptSettings, setAdaptSettings] = useState<AdaptSettings>({ autoApply: true, keepApplied: true, preset: "balanced" });
  const [adaptSettingBusy, setAdaptSettingBusy] = useState(false);

  const patchBrush = (patch: Partial<BrushParams>) => setBrushParams((p) => ({ ...p, ...patch }));

  const runScan = useCallback(async () => {
    setScanning(true);
    try {
      const r = await api.pluginInvoke<ScanResult>(PLUGIN_ID, "brush.scan", {});
      if (aliveRef.current) setScan(r ?? null);
    } catch (e) {
      if (aliveRef.current) setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setScanning(false);
    }
  }, []);

  const pullLive = useCallback(async () => {
    try {
      const r = await api.pluginInvoke<LiveResult>(PLUGIN_ID, "brush.live", {});
      if (!aliveRef.current) return;
      setLive(r ?? null);
      if (r?.scheduler) setScheduler(r.scheduler);
    } catch {
      /* 保留上一次数据 */
    }
  }, []);

  const refreshSettings = useCallback(async () => {
    try {
      const s = await api.pluginInvoke<{ mode?: string; scheduler?: SchedulerState; adapt?: AdaptSettings }>(PLUGIN_ID, "brush.settings", {});
      if (!aliveRef.current) return;
      if (s?.mode === "smart" || s?.mode === "high") setBoostMode(s.mode);
      if (s?.scheduler) setScheduler(s.scheduler);
      if (s?.adapt) setAdaptSettings(s.adapt);
    } catch {
      /* ignore */
    }
  }, []);

  const loadProfiles = useCallback(async () => {
    try {
      const r = await api.pluginInvoke<{ profiles?: Profile[]; dir?: string }>(PLUGIN_ID, "brush.profiles.list", {});
      if (!aliveRef.current) return;
      setProfiles(r?.profiles ?? []);
      setProfileDir(r?.dir ?? "");
    } catch {
      /* ignore */
    }
  }, []);

  useEffect(() => {
    aliveRef.current = true;
    void runScan();
    void refreshSettings();
    void loadProfiles();
    return () => {
      aliveRef.current = false;
    };
  }, [runScan, refreshSettings, loadProfiles]);

  // 只在「实时监控」页可见时每秒采样一次，避免在其它页面持续轮询占用资源。
  useEffect(() => {
    if (tab !== "monitor") return;
    void pullLive();
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") void pullLive();
    }, 1000);
    return () => window.clearInterval(timer);
  }, [tab, pullLive]);

  // 进入「软件适配」页时刷新一次安装/运行/系统信息，不后台轮询。
  useEffect(() => {
    if (tab === "adapt") void runScan();
  }, [tab, runScan]);

  const changeBoostMode = async (next: "smart" | "high") => {
    setBoostMode(next);
    try {
      await api.pluginInvoke(PLUGIN_ID, "brush.settings.set", { mode: next });
    } catch {
      /* ignore */
    }
  };

  const changeSchedulerMode = async (next: "monitor" | "auto" | "manual") => {
    if (schedBusy) return;
    setSchedBusy(true);
    setMessage(null);
    try {
      const r = await api.pluginInvoke<{ scheduler?: SchedulerState }>(PLUGIN_ID, "brush.settings.set", { schedulerMode: next });
      if (r?.scheduler) setScheduler(r.scheduler);
      setMessage({
        kind: "ok",
        text:
          next === "auto"
            ? "已切换为自动性能模式：每 1 秒观察优动漫 / CSP，高负载持续 2 秒后自动降低 ArtKit 非必要后台任务优先级，负载回落后恢复。"
            : next === "manual"
              ? "已切换为手动性能模式：立即降低 ArtKit 非必要后台任务优先级，直到你点击「恢复原始状态」。"
              : "已切换为性能监控模式：只采样显示，不自动调整任何进程。",
      });
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setSchedBusy(false);
    }
  };

  const updateAdaptSetting = async (patch: { adaptAutoApply?: boolean; adaptKeepApplied?: boolean; adaptPreset?: string }, okText: string) => {
    if (adaptSettingBusy) return;
    setAdaptSettingBusy(true);
    setMessage(null);
    try {
      const r = await api.pluginInvoke<{ adapt?: AdaptSettings }>(PLUGIN_ID, "brush.settings.set", patch);
      if (r?.adapt) setAdaptSettings(r.adapt);
      setMessage({ kind: "ok", text: okText });
      void runScan();
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setAdaptSettingBusy(false);
    }
  };

  const restoreOriginal = async () => {
    if (schedBusy) return;
    setSchedBusy(true);
    setMessage(null);
    try {
      const r = await api.pluginInvoke<{
        restoredBoostedProcesses?: number;
        restoredAffinityProcesses?: number;
        restoredGpuPreferences?: number;
        message?: string;
        scheduler?: SchedulerState;
      }>(PLUGIN_ID, "brush.scheduler.restore", {});
      if (r?.scheduler) setScheduler(r.scheduler);
      setMessage({
        kind: "ok",
        text:
          r?.message ??
          `已恢复原始状态：调度切回性能监控模式，ArtKit 后台进程优先级与软件适配已还原。`,
      });
      await Promise.all([pullLive(), runScan()]);
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setSchedBusy(false);
    }
  };

  const applyBoost = async (app: LiveApp, action: "smart" | "high" | "restore") => {
    if (busyPid != null) return;
    setBusyPid(app.pid);
    setMessage(null);
    try {
      const r = await api.pluginInvoke<{ message?: string; restoredAffinity?: boolean }>(PLUGIN_ID, "brush.apply", {
        pid: app.pid,
        mode: action,
      });
      setMessage({
        kind: "ok",
        text: `${r?.message ?? `${app.name} 已调整`}${r?.restoredAffinity ? "，并已恢复全部 CPU 核心亲和性" : ""}。`,
      });
      await pullLive();
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setBusyPid(null);
    }
  };

  const runBench = async () => {
    if (benchBusy) return;
    setBenchBusy(true);
    setMessage(null);
    try {
      const r = await api.pluginInvoke<BenchReport>(PLUGIN_ID, "brush.benchmark", {
        width: benchSize,
        height: benchSize,
        runs: 3,
      });
      if (aliveRef.current) setBench(r ?? null);
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setBenchBusy(false);
    }
  };

  const runAnalyze = async () => {
    if (analyzing) return;
    setAnalyzing(true);
    setMessage(null);
    try {
      const r = await api.pluginInvoke<BrushAnalysis>(PLUGIN_ID, "brush.analyze", brushParams);
      if (aliveRef.current) setAnalysis(r ?? null);
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setAnalyzing(false);
    }
  };

  const runTextureBench = async () => {
    if (texBusy) return;
    setTexBusy(true);
    setMessage(null);
    try {
      const r = await api.pluginInvoke<TextureBenchReport>(PLUGIN_ID, "brush.textureBench", {
        kind: texKind,
        textureSize: texSize,
        canvasSize: texCanvasSize,
        runs: 3,
      });
      if (aliveRef.current) setTexReport(r ?? null);
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setTexBusy(false);
    }
  };

  const runAdapt = async (
    appId: "csp" | "udm",
    kind: "apply" | "reset",
    payload: { priority?: string; affinity?: string; gpu?: string } = {},
  ) => {
    const key = `${appId}:${kind}`;
    if (adaptBusy) return;
    setAdaptBusy(key);
    setMessage(null);
    try {
      const r = await api.pluginInvoke<{ message?: string }>(PLUGIN_ID, kind === "reset" ? "brush.adapt.reset" : "brush.adapt.apply", {
        appId,
        ...payload,
      });
      setMessage({ kind: "ok", text: r?.message ?? "已套用软件适配。" });
      await runScan();
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setAdaptBusy(null);
    }
  };

  const runGpuPref = async (appId: "csp" | "udm", mode: "high" | "default") => {
    if (adaptBusy) return;
    setAdaptBusy(`${appId}:gpu`);
    setMessage(null);
    try {
      const r = await api.pluginInvoke<{ message?: string }>(PLUGIN_ID, "brush.adapt.gpu", { appId, mode });
      setMessage({ kind: "ok", text: r?.message ?? "已更新 Windows GPU 偏好。" });
      await runScan();
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    } finally {
      if (aliveRef.current) setAdaptBusy(null);
    }
  };

  const saveBaseline = async () => {
    try {
      const r = await api.pluginInvoke<{ profile?: Profile }>(PLUGIN_ID, "brush.profiles.save", {
        params: brushParams,
        analysis,
      });
      await loadProfiles();
      if (r?.profile) setBaseline(r.profile);
      setMessage({ kind: "ok", text: "已保存为本地参数基线（JSON）。不会修改优动漫 / CSP 内的笔刷素材或预设。" });
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    }
  };

  const restoreBaseline = (p: Profile) => {
    setBrushParams(p.params);
    setBaseline(p);
    setAnalysis(null);
    setMessage({ kind: "ok", text: `已把基线「${p.name}」的参数载入上方表单，可重新分析或按建议手动调整软件内笔刷。` });
  };

  const deleteBaseline = async (p: Profile) => {
    try {
      await api.pluginInvoke(PLUGIN_ID, "brush.profiles.delete", { id: p.id });
      if (baseline?.id === p.id) setBaseline(null);
      await loadProfiles();
    } catch (e) {
      setMessage({ kind: "err", text: errText(e) });
    }
  };

  const apps = live?.apps ?? [];
  const totalCores = live?.cpuCores ?? scan?.cpuCores ?? 0;
  const perCore = live?.perCore ?? [];
  const system = scan?.system;
  const adaptProfiles = scan?.adaptProfiles ?? {};
  const schedMode = scheduler?.mode ?? "monitor";
  const activePreset = ADAPT_PRESETS.find((p) => p.key === adaptSettings.preset) ?? ADAPT_PRESETS[0];

  const tabs: { key: TabKey; label: string; icon: typeof Gauge }[] = [
    { key: "monitor", label: "实时监控与调度", icon: Gauge },
    { key: "bench", label: "CPU / GPU 基准", icon: BarChart3 },
    { key: "brush", label: "大尺寸笔刷评估", icon: Layers },
    { key: "texture", label: "纹理笔刷评估", icon: Sparkles },
    { key: "adapt", label: "软件适配", icon: ShieldCheck },
  ];

  const profileText = (p?: AdaptProfile) => {
    if (!p) return "未开启自动适配";
    const pr = p.priority === "high" ? "高优先级" : p.priority === "normal" ? "不提升优先级" : "高于标准优先级";
    return `${pr} + ${p.affinity === "physical" ? "仅物理核心" : "全部逻辑线程"}`;
  };

  const renderAdaptCard = (key: "csp" | "udm", title: string, info: InstallReport | undefined) => {
    const found = !!info?.found;
    const running = !!info?.running;
    const profile = adaptProfiles[key];
    const curPriority = profile?.priority ?? "normal";
    const curAffinity = profile?.affinity ?? "all";
    const busy = adaptBusy?.startsWith(key + ":") ?? false;
    const gpuPref = info?.gpuPref;
    const btn = "inline-flex h-7 items-center gap-1 rounded-lg border px-2.5 text-[11.5px] transition-colors disabled:cursor-not-allowed disabled:opacity-40";
    return (
      <section className="rounded-2xl border border-border bg-surface p-4">
        <div className="flex flex-wrap items-start gap-3">
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <div className="text-[14px] font-semibold text-foreground">{title}</div>
              {!found ? (
                <span className="rounded-full bg-surface-secondary px-2 py-0.5 text-[11px] text-muted">未检测到安装</span>
              ) : (
                <>
                  <span className="rounded-full bg-surface-secondary px-2 py-0.5 font-mono text-[11px] text-foreground">
                    v{info?.version || "版本未知"} · {info?.arch || "未知架构"}
                  </span>
                  <span
                    className={
                      "rounded-full px-2 py-0.5 text-[11px] " +
                      (running ? "bg-emerald-500/15 text-emerald-600 dark:text-emerald-400" : "bg-surface-secondary text-muted")
                    }
                  >
                    {running ? `运行中 · PID ${info?.pid}` : "未运行"}
                  </span>
                </>
              )}
              {profile && (
                <span className="rounded-full bg-accent/15 px-2 py-0.5 text-[11px] text-accent">自动适配已记住：{profileText(profile)}</span>
              )}
            </div>
            {found && <div className="mt-1 break-all font-mono text-[11px] text-muted">{info?.path}</div>}
            {found && (
              <div className="mt-2 flex flex-wrap items-center gap-1.5 text-[11px]">
                <span className="rounded-full bg-surface-secondary px-2 py-0.5 text-muted">
                  当前优先级：{running && info?.priority ? info.priority : "未运行"}
                </span>
                <span className="rounded-full bg-surface-secondary px-2 py-0.5 text-muted">
                  CPU 核心：
                  {running
                    ? `${info?.affinityCores ?? 0}/${info?.affinityTotal ?? 0}${info?.affinityRestricted ? "（已限制）" : "（全部可用）"}`
                    : "未运行"}
                </span>
                <span
                  className={
                    "rounded-full px-2 py-0.5 " +
                    (gpuPref?.preference === "high"
                      ? "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300"
                      : gpuPref?.preference === "power"
                        ? "bg-amber-500/15 text-amber-700 dark:text-amber-300"
                        : "bg-surface-secondary text-muted")
                  }
                >
                  Windows 图形偏好：{gpuPref?.label ?? "未设置"}
                </span>
              </div>
            )}
          </div>
        </div>

        {!found ? (
          <div className="mt-3 rounded-xl border border-border/60 bg-surface-secondary px-3 py-2 text-[12px] leading-relaxed text-muted">
            未在常见安装路径或运行进程中检测到 {title}。装好后启动一次软件，再点右上角「重新扫描」即可。
          </div>
        ) : (
          <div className="mt-4 space-y-3">
            <div className="rounded-xl border border-border/70 bg-surface-secondary/40 px-3 py-2.5 text-[11.5px] leading-relaxed text-muted">
              仅使用 Windows 官方进程级接口调整调度：不注入 DLL、不 Hook、不改软件文件，也不对程序加壳，减少杀毒软件误报。
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={busy}
                onClick={() => void runAdapt(key, "apply", { priority: activePreset.priority, affinity: activePreset.affinity, gpu: "skip" })}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-accent px-3 text-[12px] font-medium text-white transition-opacity hover:opacity-90 disabled:opacity-50"
              >
                {busy ? <RefreshCw className="h-3.5 w-3.5 animate-spin" /> : <Zap className="h-3.5 w-3.5" />}
                一键适配（{activePreset.label}）
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => void runAdapt(key, "reset")}
                className={btn + " border-border bg-surface text-muted hover:border-accent/60 hover:text-foreground"}
              >
                <RotateCcw className="h-3.5 w-3.5" />
                恢复此软件默认
              </button>
              <span className="text-[11px] text-muted">
                当前档位说明：{activePreset.note}。
              </span>
            </div>

            <div className="grid gap-3 lg:grid-cols-3">
              <div className="rounded-xl border border-border/70 bg-surface-secondary/40 p-3">
                <div className="text-[12px] font-medium text-foreground">CPU 单核响应</div>
                <div className="mt-1 text-[11px] leading-relaxed text-muted">
                  提升主绘制线程的调度优先级，让笔触响应更稳；不会改系统服务或内核参数。
                </div>
                <div className="mt-2 flex flex-wrap gap-1.5">
                  {(
                    [
                      { v: "smart", label: "高于标准" },
                      { v: "high", label: "高" },
                      { v: "normal", label: "标准" },
                    ] as const
                  ).map((o) => (
                    <button
                      key={o.v}
                      type="button"
                      disabled={busy}
                      onClick={() => void runAdapt(key, "apply", { priority: o.v, affinity: curAffinity, gpu: "skip" })}
                      className={
                        btn +
                        " " +
                        (running && curPriority === o.v
                          ? "border-accent/60 bg-accent/10 text-accent"
                          : "border-border bg-surface text-foreground hover:border-accent/50")
                      }
                    >
                      {o.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="rounded-xl border border-border/70 bg-surface-secondary/40 p-3">
                <div className="text-[12px] font-medium text-foreground">CPU 多核并行</div>
                <div className="mt-1 text-[11px] leading-relaxed text-muted">
                  画布更新与大尺寸笔刷会用到多线程：优先全部逻辑线程；若主线程与后台线程争用 SMT，可试仅物理核心。
                </div>
                <div className="mt-2 flex flex-wrap gap-1.5">
                  <button
                    type="button"
                    disabled={busy || !running}
                    onClick={() => void runAdapt(key, "apply", { priority: curPriority, affinity: "all", gpu: "skip" })}
                    className={
                      btn +
                      " " +
                      (running && curAffinity === "all"
                        ? "border-accent/60 bg-accent/10 text-accent"
                        : "border-border bg-surface text-foreground hover:border-accent/50")
                    }
                  >
                    全部逻辑线程
                  </button>
                  <button
                    type="button"
                    disabled={busy || !running || !system?.smtEnabled}
                    title={system?.smtEnabled ? "每个物理核心只保留一个线程，减少 SMT 兄弟线程争用" : "本机没有检测到 SMT 兄弟线程"}
                    onClick={() => void runAdapt(key, "apply", { priority: curPriority, affinity: "physical", gpu: "skip" })}
                    className={
                      btn +
                      " " +
                      (running && curAffinity === "physical"
                        ? "border-accent/60 bg-accent/10 text-accent"
                        : "border-border bg-surface text-foreground hover:border-accent/50")
                    }
                  >
                    仅物理核心（实验）
                  </button>
                </div>
                <div className="mt-1.5 text-[10.5px] text-muted">
                  {system
                    ? `本机：${system.physicalCores} 物理核心 / ${system.logicalCores} 逻辑线程${system.smtEnabled ? "（支持 SMT）" : "（无 SMT）"}`
                    : "正在读取 CPU 拓扑…"}
                </div>
              </div>

              <div className="rounded-xl border border-border/70 bg-surface-secondary/40 p-3">
                <div className="text-[12px] font-medium text-foreground">GPU 加速</div>
                <div className="mt-1 text-[11px] leading-relaxed text-muted">
                  Windows「设置 → 系统 → 显示 → 图形」的每应用偏好：设为高性能 GPU 后，画布显示、3D、滤镜优先走独显；重启软件后生效。
                </div>
                <div className="mt-2 flex flex-wrap gap-1.5">
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void runGpuPref(key, "high")}
                    className={
                      btn +
                      " " +
                      (gpuPref?.preference === "high"
                        ? "border-accent/60 bg-accent/10 text-accent"
                        : "border-border bg-surface text-foreground hover:border-accent/50")
                    }
                  >
                    设为高性能 GPU
                  </button>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void runGpuPref(key, "default")}
                    className={btn + " border-border bg-surface text-muted hover:border-accent/60 hover:text-foreground"}
                  >
                    跟随 Windows 默认
                  </button>
                </div>
              </div>
            </div>
          </div>
        )}
      </section>
    );
  };

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-center gap-3 border-b border-border/60 px-6 py-4">
        <div className="grid h-10 w-10 place-items-center rounded-xl bg-accent/15 text-accent">
          <Zap className="h-5 w-5" />
        </div>
        <div className="min-w-0 flex-1">
          <div className="text-[16px] font-semibold text-foreground">笔刷优化（CSP / 优动漫）· 测试阶段</div>
          <div className="truncate text-[12px] text-muted">
            适配 CSP 和优动漫的笔刷优化，测试阶段有概率出现 bug，不建议安装。
          </div>
        </div>
        <button
          type="button"
          onClick={() => void runScan()}
          disabled={scanning}
          className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-border bg-surface px-3 text-[12.5px] text-foreground transition-colors hover:border-accent/60 disabled:opacity-50"
        >
          <RefreshCw className={"h-3.5 w-3.5 " + (scanning ? "animate-spin" : "")} />
          {scanning ? "扫描中…" : "重新扫描"}
        </button>
      </div>

      <div className="flex flex-wrap items-center gap-1.5 border-b border-border/60 px-6 py-2">
        {tabs.map((t) => {
          const Icon = t.icon;
          return (
            <button
              key={t.key}
              type="button"
              onClick={() => setTab(t.key)}
              className={
                "inline-flex h-8 items-center gap-1.5 rounded-lg px-3 text-[12px] transition-colors " +
                (tab === t.key
                  ? "bg-accent/15 font-medium text-accent"
                  : "text-muted hover:bg-surface-secondary hover:text-foreground")
              }
            >
              <Icon className="h-3.5 w-3.5" />
              {t.label}
            </button>
          );
        })}
      </div>

      <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-6 py-5">
        {message && (
          <div
            className={
              "flex items-start gap-2 rounded-xl px-3 py-2 text-[12.5px] " +
              (message.kind === "ok"
                ? "border border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                : "border border-danger/30 bg-danger/10 text-danger")
            }
          >
            {message.kind === "ok" ? <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0" /> : <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />}
            <span>{message.text}</span>
          </div>
        )}

        {tab === "monitor" && (
          <>
            <section className="rounded-2xl border border-border bg-surface">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-border/60 px-4 py-3">
                <div>
                  <div className="flex items-center gap-2 text-[14px] font-medium text-foreground">
                    <Gauge className="h-4 w-4 text-accent" />
                    智能资源调度
                  </div>
                  <div className="text-[12px] text-muted">
                    绘画高负载时优先保障绘画软件：暂停/降级 ArtKit 非必要后台任务与自身采样后端，并通知主界面关闭动画；不改绘画软件优先级/系统服务/注册表。
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => void restoreOriginal()}
                  disabled={schedBusy}
                  className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-border bg-surface px-3 text-[12px] text-muted transition-colors hover:border-accent/60 hover:text-foreground disabled:opacity-50"
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                  恢复原始状态
                </button>
              </div>
              <div className="grid gap-2 p-4 sm:grid-cols-3">
                {(
                  [
                    { key: "monitor", title: "性能监控模式", desc: "只采样显示，不自动调整任何进程（默认，最保守）。" },
                    { key: "auto", title: "自动性能模式", desc: "每 1 秒采样优动漫/CSP；高负载持续 2 秒时降低 ArtKit 后台优先级，并临时提升前台绘画进程（高于标准 + 高内存页优先级 + 关闭能效节流），回落后自动恢复。" },
                    { key: "manual", title: "手动性能模式", desc: "立即进入性能状态并保持，适合你已知要长时间重笔刷绘制时。" },
                  ] as const
                ).map((o) => (
                  <button
                    key={o.key}
                    type="button"
                    onClick={() => void changeSchedulerMode(o.key)}
                    disabled={schedBusy}
                    className={
                      "rounded-xl border p-3 text-left transition-colors disabled:opacity-60 " +
                      (schedMode === o.key ? "border-accent/60 bg-accent/10" : "border-border bg-surface hover:border-accent/40")
                    }
                  >
                    <div className="flex items-center gap-2 text-[12.5px] font-medium text-foreground">
                      <span
                        className={
                          "h-2 w-2 rounded-full " + (schedMode === o.key ? "bg-accent" : "bg-border")
                        }
                      />
                      {o.title}
                    </div>
                    <div className="mt-1 text-[11.5px] leading-relaxed text-muted">{o.desc}</div>
                  </button>
                ))}
              </div>
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t border-border/60 px-4 py-2.5 text-[11.5px] text-muted">
                <span>
                  当前状态：
                  <span className={scheduler?.pressureActive ? "font-medium text-emerald-600 dark:text-emerald-400" : "text-foreground"}>
                    {scheduler?.pressureActive ? `性能状态生效中（${scheduler.pressureReason || "已降低 ArtKit 后台占用"}）` : "原始状态"}
                  </span>
                </span>
                <span>已降级 ArtKit 进程：{scheduler?.loweredProcessCount ?? 0}</span>
                <span>自动模式最近采样：{scheduler?.lastAutoSampleMs ? `${scheduler.lastAutoCpuPercent.toFixed(1)}%` : "尚未采样"}</span>
                <span>自动阈值：≥{scheduler?.highLoadPercent ?? 55}% 进入 / ≤{scheduler?.lowLoadPercent ?? 25}% 恢复</span>
              </div>
            </section>

            <section className="rounded-2xl border border-border bg-surface px-4 py-3">
              <div className="flex flex-wrap items-center gap-x-5 gap-y-1 text-[12px] text-muted">
                <span className="inline-flex items-center gap-1.5 text-foreground">
                  <Cpu className="h-3.5 w-3.5 text-accent" />
                  本机逻辑核心：{totalCores || "—"} 核
                </span>
                <span>整机 CPU：{live?.systemCpuPercent != null ? `${live.systemCpuPercent.toFixed(1)}%` : "采样中…"}</span>
                <span className="opacity-80">进程 CPU 100% ≈ 一个核心满载，超过 100% 表示已经在用多核。</span>
              </div>
              {perCore.length > 0 && (
                <div className="mt-3 grid grid-cols-6 gap-x-3 gap-y-2 sm:grid-cols-12">
                  {perCore.map((v, i) => (
                    <div key={i} title={`核心 ${i}: ${v.toFixed(1)}%`}>
                      <div className="mb-1 flex items-center justify-between text-[10.5px] text-muted">
                        <span>C{i}</span>
                        <span>{v.toFixed(0)}%</span>
                      </div>
                      <Bar value={v} max={100} tone={v >= 85 ? "amber" : "accent"} />
                    </div>
                  ))}
                </div>
              )}
            </section>

            <section className="rounded-2xl border border-border bg-surface">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-border/60 px-4 py-3">
                <div>
                  <div className="flex items-center gap-2 text-[14px] font-medium text-foreground">
                    <Activity className="h-4 w-4 text-accent" />
                    运行中的绘画软件（进程 / 线程 / GPU 真实采样）
                  </div>
                  <div className="text-[12px] text-muted">
                    仅在本页可见时每秒采样；线程级统计用于判断瓶颈更像单线程受限、多线程并行还是混合负载，不会仅凭任务管理器单核占用下结论。
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <span className="text-[12px] text-muted">手动提升到</span>
                  <div className="inline-flex rounded-lg border border-border bg-surface-secondary p-0.5">
                    {(
                      [
                        { key: "smart", label: "高于标准" },
                        { key: "high", label: "高优先级" },
                      ] as const
                    ).map((o) => (
                      <button
                        key={o.key}
                        type="button"
                        onClick={() => void changeBoostMode(o.key)}
                        className={
                          "rounded-md px-2.5 py-1 text-[11.5px] font-medium transition-colors " +
                          (boostMode === o.key ? "bg-surface text-foreground shadow-sm" : "text-muted hover:text-foreground")
                        }
                      >
                        {o.label}
                      </button>
                    ))}
                  </div>
                </div>
              </div>

              {apps.length === 0 ? (
                <div className="px-4 py-8 text-center text-[12.5px] text-muted">
                  当前没有检测到运行中的绘画软件（支持 Photoshop、CSP、优动漫 PAINT、SAI2、Krita、画世界 Pro）。启动软件后这里会自动出现。
                </div>
              ) : (
                <div className="divide-y divide-border/60">
                  {apps.map((app) => {
                    const cls = CLASS_LABEL[app.classification] ?? { label: app.classification, cls: "bg-surface-secondary text-muted" };
                    const coresText =
                      app.cpuPercent == null
                        ? "采样中…"
                        : `${app.cpuPercent.toFixed(1)}% · 约 ${app.coresEquivalent?.toFixed(2) ?? "0"} 核`;
                    const gpuEngines = app.gpu?.engines ?? [];
                    return (
                      <div key={app.pid} className="space-y-2.5 px-4 py-3.5">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-[13.5px] font-medium text-foreground">{app.name}</span>
                          <span className="font-mono text-[11px] text-muted">PID {app.pid}</span>
                          <span className="rounded-full bg-surface-secondary px-2 py-0.5 text-[11px] text-muted">
                            优先级：{app.priority}
                          </span>
                          <span
                            className={
                              "rounded-full px-2 py-0.5 text-[11px] " +
                              (app.affinityRestricted ? "bg-amber-500/15 text-amber-700 dark:text-amber-300" : "bg-surface-secondary text-muted")
                            }
                          >
                            核心 {app.affinityCores}/{app.affinityTotal || totalCores}
                            {app.affinityRestricted ? "（受限）" : ""}
                          </span>
                          <span className={"rounded-full px-2 py-0.5 text-[11px] " + cls.cls}>{cls.label}</span>
                          <span className="ml-auto flex items-center gap-1.5">
                            <button
                              type="button"
                              onClick={() => void applyBoost(app, boostMode)}
                              disabled={busyPid != null}
                              className="inline-flex h-7 items-center gap-1 rounded-lg bg-accent px-2.5 text-[11.5px] font-medium text-white transition-opacity hover:opacity-90 disabled:opacity-50"
                            >
                              <Zap className="h-3 w-3" />
                              {busyPid === app.pid ? "调整中…" : boostMode === "high" ? "设为高优先级" : "设为高于标准"}
                            </button>
                            <button
                              type="button"
                              onClick={() => void applyBoost(app, "restore")}
                              disabled={busyPid != null}
                              className="inline-flex h-7 items-center gap-1 rounded-lg border border-border bg-surface px-2 text-[11.5px] text-muted transition-colors hover:border-accent/60 hover:text-foreground disabled:opacity-50"
                            >
                              <RotateCcw className="h-3 w-3" />
                              恢复
                            </button>
                          </span>
                        </div>

                        <div className="grid gap-x-6 gap-y-1 text-[11.5px] text-muted sm:grid-cols-2 lg:grid-cols-4">
                          <span>CPU：{coresText}</span>
                          <span>
                            内存：工作集 {app.workingSetMb.toFixed(0)} MB · 私有 {app.privateMb.toFixed(0)} MB
                          </span>
                          <span>
                            线程：观测 {app.threadsObserved} · 活跃(≥5%) {app.threadsActive}
                            {app.topThreadShare != null ? ` · 最忙线程占 ${app.topThreadShare.toFixed(0)}%` : ""}
                          </span>
                          <span>
                            GPU：总占用 {(app.gpu?.totalPercent ?? 0).toFixed(1)}% · 显存 {(app.gpu?.dedicatedMemMb ?? 0).toFixed(0)} MB
                          </span>
                        </div>

                        {app.topThreads?.length > 0 && (
                          <div className="grid gap-1.5 sm:grid-cols-3">
                            {app.topThreads.slice(0, 3).map((t) => (
                              <div key={t.tid} className="rounded-lg border border-border/60 bg-surface-secondary/60 px-2.5 py-1.5">
                                <div className="flex items-center justify-between text-[11px] text-muted">
                                  <span className="font-mono">线程 {t.tid}</span>
                                  <span className="text-foreground">{t.cpuPercent.toFixed(1)}%</span>
                                </div>
                                <div className="mt-1">
                                  <Bar value={t.cpuPercent} max={100} tone={t.cpuPercent >= 70 ? "amber" : "accent"} />
                                </div>
                              </div>
                            ))}
                          </div>
                        )}

                        {gpuEngines.length > 0 && (
                          <div className="flex flex-wrap gap-1.5">
                            {gpuEngines
                              .filter((e) => ["3D", "Compute", "Copy", "VideoDecode", "VideoEncode"].includes(e.name) || e.percent > 0.5)
                              .map((e) => (
                                <span key={e.name} className="rounded-md bg-surface-secondary px-2 py-0.5 font-mono text-[10.5px] text-muted">
                                  {e.name} {e.percent.toFixed(1)}%
                                </span>
                              ))}
                            {app.gpu?.warmingUp && <span className="text-[10.5px] text-muted">GPU 计数器预热中…</span>}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </section>
          </>
        )}

        {tab === "bench" && (
          <>
            <section className="rounded-2xl border border-border bg-surface px-4 py-3">
              <div className="flex flex-wrap items-start gap-2 text-[12px] leading-relaxed text-muted">
                <Cpu className="mt-0.5 h-4 w-4 shrink-0 text-accent" />
                <div>
                  这是 ArtKit 内置的<span className="font-medium text-foreground">真实参考内核基准</span>（5×5 整数笔刷式混合，RGBA8 逐位校验），
                  在同一幅图像上真实对比 CPU 单线程、CPU 多线程（行分块 + 工作窃取）、Direct3D 11 GPU Compute Shader 与 CPU+GPU 混合四种方案。
                  它用于验证本机多核 / GPU 的并行收益与结果一致性，<span className="font-medium text-foreground">不是优动漫 / CSP 内部引擎计时</span>，
                  也不会修改软件文件或笔刷效果。GPU 耗时包含上传、计算与回读；所有数据每次点击都现场测量。
                </div>
              </div>
            </section>

            <section className="rounded-2xl border border-border bg-surface">
              <div className="flex flex-wrap items-center gap-3 border-b border-border/60 px-4 py-3">
                <div className="text-[13.5px] font-medium text-foreground">基准参数</div>
                <div className="inline-flex rounded-lg border border-border bg-surface-secondary p-0.5">
                  {[512, 1024, 1536].map((s) => (
                    <button
                      key={s}
                      type="button"
                      onClick={() => setBenchSize(s)}
                      className={
                        "rounded-md px-2.5 py-1 text-[11.5px] " +
                        (benchSize === s ? "bg-surface text-foreground shadow-sm" : "text-muted hover:text-foreground")
                      }
                    >
                      {s}×{s}
                    </button>
                  ))}
                </div>
                <span className="text-[11.5px] text-muted">每项预热后测量 3 次取平均</span>
                <button
                  type="button"
                  onClick={() => void runBench()}
                  disabled={benchBusy}
                  className="ml-auto inline-flex h-8 items-center gap-1.5 rounded-lg bg-accent px-3 text-[12px] font-medium text-white transition-opacity hover:opacity-90 disabled:opacity-50"
                >
                  {benchBusy ? <RefreshCw className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                  {benchBusy ? "实测中…" : "开始真实基准"}
                </button>
              </div>

              {!bench ? (
                <div className="px-4 py-8 text-center text-[12.5px] text-muted">
                  点击「开始真实基准」后会在本机现场测量，结果包含平均 / 最小 / 最大耗时、加速比、GPU 型号与逐位一致性校验。
                </div>
              ) : (
                <div className="space-y-4 p-4">
                  <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
                    {(
                      [
                        { title: "CPU 单线程", t: bench.cpuSingle, speed: 1, tone: "bg-slate-500" },
                        { title: "CPU 多线程", t: bench.cpuMulti, speed: bench.speedupMulti, tone: "bg-accent" },
                        {
                          title: "GPU 计算",
                          t: bench.gpu ?? null,
                          speed: bench.speedupGpu ?? 0,
                          tone: "bg-emerald-500",
                        },
                        {
                          title: "CPU + GPU 混合",
                          t: bench.hybrid ?? null,
                          speed: bench.speedupHybrid ?? 0,
                          tone: "bg-sky-500",
                        },
                      ] as const
                    ).map((x) => (
                      <div key={x.title} className="rounded-xl border border-border/70 bg-surface-secondary/50 p-3">
                        <div className="flex items-center justify-between text-[12px] text-muted">
                          <span>{x.title}</span>
                          <span className={"h-2 w-2 rounded-full " + x.tone} />
                        </div>
                        {x.t ? (
                          <>
                            <div className="mt-1 flex items-baseline gap-1.5">
                              <span className="text-[22px] font-semibold tabular-nums text-foreground">{x.t.avgMs.toFixed(2)}</span>
                              <span className="text-[11.5px] text-muted">ms</span>
                              {x.speed > 0 && (
                                <span className="ml-auto rounded-full bg-emerald-500/15 px-2 py-0.5 text-[11px] text-emerald-700 dark:text-emerald-300">
                                  {x.speed.toFixed(2)}×
                                </span>
                              )}
                            </div>
                            <div className="mt-1 text-[11px] text-muted">
                              最小 {x.t.minMs.toFixed(2)} / 最大 {x.t.maxMs.toFixed(2)} ms · {bench.runs} 次
                            </div>
                          </>
                        ) : (
                          <div className="mt-2 text-[11.5px] leading-relaxed text-amber-700 dark:text-amber-300">
                            {bench.gpuError || "本次未能运行该方案"}
                          </div>
                        )}
                      </div>
                    ))}
                  </div>

                  <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[11.5px] text-muted">
                    <span>图像：{bench.width}×{bench.height}（{bench.pixels.toLocaleString()} 像素）</span>
                    <span>线程数：{bench.threads}</span>
                    <span>GPU：{bench.gpuDevice || "未获取到"}</span>
                    <span>
                      结果校验：
                      <span className={bench.exactMatchMulti ? "text-emerald-600 dark:text-emerald-400" : "text-danger"}>
                        多线程 {bench.exactMatchMulti ? "逐位一致" : "不一致"}
                      </span>
                      {" · "}
                      <span className={bench.exactMatchGpu ? "text-emerald-600 dark:text-emerald-400" : "text-danger"}>
                        GPU {bench.exactMatchGpu ? "逐位一致" : "不一致/未运行"}
                      </span>
                      {" · "}
                      <span className={bench.exactMatchHybrid ? "text-emerald-600 dark:text-emerald-400" : "text-danger"}>
                        混合 {bench.exactMatchHybrid ? "逐位一致" : "不一致/未运行"}
                      </span>
                    </span>
                    <span className="font-mono">校验和 {bench.checksumSingle}</span>
                  </div>

                  {bench.speedupMulti > 1.5 && (
                    <div className="rounded-xl border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-[12px] leading-relaxed text-emerald-700 dark:text-emerald-300">
                      实测多线程相对单线程加速 {bench.speedupMulti.toFixed(2)}×
                      {bench.speedupGpu ? `，GPU 相对单线程加速 ${bench.speedupGpu.toFixed(2)}×` : ""}，且校验逐位一致：说明这类可并行图像计算在本机确实能获得多核 / GPU 收益。
                      优动漫 / CSP 的闭源笔刷引擎不能由外部直接替换；ArtKit 负责外部适配（CPU 优先级与核心亲和性、Windows 高性能 GPU 偏好）、绘制时降低自身后台占用，并在「软件适配」页给出软件内设置与笔刷参数建议。
                    </div>
                  )}
                </div>
              )}
            </section>

            <div className="text-[11.5px] leading-relaxed text-muted">{bench?.note ?? ""}</div>
          </>
        )}

        {tab === "brush" && (
          <>
            <section className="rounded-2xl border border-border bg-surface px-4 py-3">
              <div className="flex items-start gap-2 text-[12px] leading-relaxed text-muted">
                <Layers className="mt-0.5 h-4 w-4 shrink-0 text-accent" />
                <div>
                  填写你在优动漫 PAINT / CSP 里当前笔刷的参数，点「分析」会用真实多线程参考内核按这些参数缩放负载并现场测量，
                  再给出负载来源与具体优化建议。这里<span className="font-medium text-foreground">只读评估</span>，不会修改软件里的笔刷素材、参数或颜色混合结果；
                  可把当前参数保存为本地基线（JSON），之后恢复或对比。
                </div>
              </div>
            </section>

            <section className="rounded-2xl border border-border bg-surface p-4">
              <div className="mb-3 text-[13.5px] font-medium text-foreground">笔刷参数</div>
              <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
                <label className="block text-[11.5px] text-muted sm:col-span-2">
                  <span>基线名称</span>
                  <input
                    value={brushParams.name}
                    onChange={(e) => patchBrush({ name: e.target.value })}
                    className="mt-1 h-8 w-full rounded-lg border border-border bg-surface px-2.5 text-[12.5px] text-foreground outline-none focus:border-accent/60"
                  />
                </label>
                <NumField label="笔刷直径" value={brushParams.diameter} onChange={(v) => patchBrush({ diameter: v })} min={1} max={4096} suffix="px" />
                <NumField label="笔刷间距" value={brushParams.spacing} onChange={(v) => patchBrush({ spacing: v })} min={1} max={100} suffix="%" />
                <NumField label="笔尖纹理尺寸" value={brushParams.textureSize} onChange={(v) => patchBrush({ textureSize: v })} min={32} max={2048} suffix="px" />
                <NumField label="笔尖数量" value={brushParams.tipCount} onChange={(v) => patchBrush({ tipCount: v })} min={1} max={16} />
                <NumField label="纹理复杂度(1-5)" value={brushParams.textureComplexity} onChange={(v) => patchBrush({ textureComplexity: v })} min={1} max={5} />
                <NumField label="画布分辨率" value={brushParams.canvasMp} onChange={(v) => patchBrush({ canvasMp: v })} min={0.1} max={200} step={0.5} suffix="MP" />
                <NumField label="图层数量" value={brushParams.layers} onChange={(v) => patchBrush({ layers: v })} min={1} max={200} />
                <NumField label="抖动修正" value={brushParams.stabilization} onChange={(v) => patchBrush({ stabilization: v })} min={0} max={100} suffix="%" />
              </div>
              <div className="mt-3 flex flex-wrap gap-2">
                <Toggle label="水彩边缘/混色" checked={brushParams.watercolor} onChange={(v) => patchBrush({ watercolor: v })} />
                <Toggle label="颜色混合" checked={brushParams.mixing} onChange={(v) => patchBrush({ mixing: v })} />
                <Toggle label="喷枪/连续喷涂" checked={brushParams.airbrush} onChange={(v) => patchBrush({ airbrush: v })} />
              </div>
              <div className="mt-4 flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={() => void runAnalyze()}
                  disabled={analyzing}
                  className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-accent px-3 text-[12px] font-medium text-white transition-opacity hover:opacity-90 disabled:opacity-50"
                >
                  {analyzing ? <RefreshCw className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                  {analyzing ? "实测分析中…" : "分析并实测"}
                </button>
                <button
                  type="button"
                  onClick={() => void saveBaseline()}
                  className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-border bg-surface px-3 text-[12px] text-foreground transition-colors hover:border-accent/60"
                >
                  <Save className="h-3.5 w-3.5" />
                  保存为原始参数基线
                </button>
                {analysis && (
                  <span className="text-[11.5px] text-muted">
                    参考内核实测 <span className="font-mono text-foreground">{analysis.measuredMs.toFixed(2)} ms</span> · 负载评分{" "}
                    <span className="font-mono text-foreground">{analysis.score}/100</span>（{analysis.level}）
                  </span>
                )}
              </div>
            </section>

            {analysis && (
              <section className="rounded-2xl border border-border bg-surface p-4">
                <div className="flex flex-wrap items-center gap-2">
                  <div className="text-[13.5px] font-medium text-foreground">评估结果</div>
                  <span
                    className={
                      "rounded-full px-2 py-0.5 text-[11px] " +
                      (analysis.level === "极高" || analysis.level === "高"
                        ? "bg-danger/10 text-danger"
                        : analysis.level === "中"
                          ? "bg-amber-500/15 text-amber-700 dark:text-amber-300"
                          : "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300")
                    }
                  >
                    负载：{analysis.level}
                  </span>
                  <span className="text-[11.5px] text-muted">
                    参考内核：{analysis.workloadSize}×{analysis.workloadSize} · {analysis.passes} 遍 × {analysis.threads} 线程
                  </span>
                  {baseline && (
                    <span className="ml-auto text-[11.5px] text-muted">
                      基线「{baseline.name}」：
                      {baseline.measuredMs != null ? ` ${baseline.measuredMs.toFixed(2)} ms` : "未记录耗时"}
                      {baseline.score != null ? ` · 评分 ${baseline.score}` : ""}
                    </span>
                  )}
                </div>
                <div className="mt-3">
                  <div className="mb-1 flex items-center justify-between text-[11.5px] text-muted">
                    <span>相对负载评分（0–100，越高越重）</span>
                    <span>{analysis.score}/100</span>
                  </div>
                  <Bar value={analysis.score} max={100} tone={analysis.score >= 60 ? "amber" : "accent"} />
                </div>
                <div className="mt-3 flex flex-wrap gap-1.5">
                  {analysis.factors.map((f, i) => (
                    <span key={i} className="rounded-md bg-surface-secondary px-2 py-1 text-[11px] text-muted">
                      {f}
                    </span>
                  ))}
                </div>
                <div className="mt-4 space-y-2">
                  {analysis.recommendations.map((r, i) => (
                    <div
                      key={i}
                      className={
                        "rounded-xl border px-3 py-2 " +
                        (r.priority === "高"
                          ? "border-danger/30 bg-danger/5"
                          : r.priority === "中"
                            ? "border-amber-500/30 bg-amber-500/5"
                            : "border-border/60 bg-surface-secondary/50")
                      }
                    >
                      <div className="flex items-center gap-2 text-[12.5px] font-medium text-foreground">
                        <span
                          className={
                            "rounded px-1.5 py-0.5 text-[10.5px] " +
                            (r.priority === "高"
                              ? "bg-danger/15 text-danger"
                              : r.priority === "中"
                                ? "bg-amber-500/15 text-amber-700 dark:text-amber-300"
                                : "bg-surface-secondary text-muted")
                          }
                        >
                          {r.priority}
                        </span>
                        {r.title}
                      </div>
                      <div className="mt-1 text-[12px] leading-relaxed text-muted">{r.detail}</div>
                    </div>
                  ))}
                </div>
                <div className="mt-3 text-[11.5px] leading-relaxed text-muted">{analysis.note}</div>
              </section>
            )}

            <section className="rounded-2xl border border-border bg-surface p-4">
              <div className="flex flex-wrap items-center gap-2">
                <div className="text-[13.5px] font-medium text-foreground">本地参数基线备份</div>
                <span className="text-[11.5px] text-muted">存放在 ArtKit 自己的数据目录（profiles JSON），不会写入软件目录</span>
              </div>
              {profileDir && <div className="mt-1 break-all font-mono text-[10.5px] text-muted">{profileDir}</div>}
              {profiles.length === 0 ? (
                <div className="mt-3 text-[12px] text-muted">还没有保存过基线。填好当前笔刷参数后点上方「保存为原始参数基线」。</div>
              ) : (
                <div className="mt-3 divide-y divide-border/60 rounded-xl border border-border/60">
                  {profiles.map((p) => (
                    <div key={p.id} className="flex flex-wrap items-center gap-2 px-3 py-2.5">
                      <div className="min-w-0 flex-1">
                        <div className="text-[12.5px] font-medium text-foreground">
                          {p.name}
                          {baseline?.id === p.id && (
                            <span className="ml-2 rounded-full bg-accent/15 px-2 py-0.5 text-[10.5px] text-accent">当前基线</span>
                          )}
                        </div>
                        <div className="mt-0.5 text-[11px] text-muted">
                          {new Date(p.createdAtMs).toLocaleString()} · 直径 {p.params.diameter}px · 纹理 {p.params.textureSize}px · 复杂度 {p.params.textureComplexity}/5
                          {p.measuredMs != null ? ` · 实测 ${p.measuredMs.toFixed(2)} ms` : ""}
                          {p.score != null ? ` · 评分 ${p.score}` : ""}
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={() => restoreBaseline(p)}
                        className="inline-flex h-7 items-center gap-1 rounded-lg border border-border bg-surface px-2.5 text-[11.5px] text-foreground transition-colors hover:border-accent/60"
                      >
                        <RotateCcw className="h-3 w-3" />
                        载入参数
                      </button>
                      <button
                        type="button"
                        onClick={() => void deleteBaseline(p)}
                        className="inline-flex h-7 items-center gap-1 rounded-lg border border-border bg-surface px-2.5 text-[11.5px] text-muted transition-colors hover:border-danger/50 hover:text-danger"
                      >
                        <Trash2 className="h-3 w-3" />
                        删除
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </section>
          </>
        )}

        {tab === "texture" && (
          <>
            <section className="rounded-2xl border border-border bg-surface px-4 py-3">
              <div className="flex items-start gap-2 text-[12px] leading-relaxed text-muted">
                <Sparkles className="mt-0.5 h-4 w-4 shrink-0 text-accent" />
                <div>
                  纹理笔刷（纸纹、颗粒、双重笔刷、图章/复杂笔尖、水彩混色纹理）的并行上限评估：用 ArtKit 自己的参考内核现场实测
                  CPU 单线程 / CPU 多线程 / D3D11 GPU / CPU+GPU 混合的真实耗时与逐位一致性，并给出软件内可落地的参数与设置建议。
                  <span className="font-medium text-foreground">不注入 DLL、不下载/安装第三方加速器、不修改 CSP / 优动漫文件</span>；
                  软件内真正可并行的部分由它自身的内核与官方性能设置决定，ArtKit 负责外部适配与瓶颈定位。
                </div>
              </div>
            </section>

            <section className="rounded-2xl border border-border bg-surface p-4">
              <div className="text-[13.5px] font-medium text-foreground">纹理笔刷参考内核实测</div>
              <div className="mt-1 text-[11.5px] leading-relaxed text-muted">
                选择一种纹理笔刷类型，本机现场跑 CPU 单线程 / CPU 多线程（行分块工作窃取）/ D3D11 GPU / CPU+GPU 混合；每种方案校验输出校验和是否逐位一致。
                结果为 ArtKit 参考内核的真实耗时，不代表 CSP / 优动漫内部耗时。
              </div>
              <div className="mt-3 flex flex-wrap gap-1.5">
                {TEX_KINDS.map((k) => (
                  <button
                    key={k.key}
                    type="button"
                    title={k.hint}
                    onClick={() => setTexKind(k.key)}
                    className={
                      "h-8 rounded-lg border px-3 text-[12px] transition-colors " +
                      (texKind === k.key
                        ? "border-accent/50 bg-accent/15 font-medium text-accent"
                        : "border-border bg-surface text-muted hover:text-foreground")
                    }
                  >
                    {k.label}
                  </button>
                ))}
              </div>
              <div className="mt-3 grid gap-3 sm:grid-cols-3">
                <label className="block text-[11.5px] text-muted">
                  <span>纹理尺寸</span>
                  <select
                    value={texSize}
                    onChange={(e) => setTexSize(Number(e.target.value))}
                    className="mt-1 h-8 w-full rounded-lg border border-border bg-surface px-2.5 text-[12.5px] text-foreground outline-none focus:border-accent/60"
                  >
                    <option value={256}>256 × 256（轻纹理）</option>
                    <option value={512}>512 × 512（中等纹理）</option>
                    <option value={1024}>1024 × 1024（高分辨率纹理）</option>
                  </select>
                </label>
                <label className="block text-[11.5px] text-muted">
                  <span>参考画布</span>
                  <select
                    value={texCanvasSize}
                    onChange={(e) => setTexCanvasSize(Number(e.target.value))}
                    className="mt-1 h-8 w-full rounded-lg border border-border bg-surface px-2.5 text-[12.5px] text-foreground outline-none focus:border-accent/60"
                  >
                    <option value={512}>512 × 512</option>
                    <option value={768}>768 × 768</option>
                    <option value={1024}>1024 × 1024</option>
                  </select>
                </label>
                <div className="flex items-end">
                  <button
                    type="button"
                    onClick={() => void runTextureBench()}
                    disabled={texBusy}
                    className="inline-flex h-8 w-full items-center justify-center gap-1.5 rounded-lg bg-accent px-3 text-[12px] font-medium text-white transition-opacity hover:opacity-90 disabled:opacity-50"
                  >
                    {texBusy ? <RefreshCw className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                    {texBusy ? "实测中…" : "运行纹理内核基准"}
                  </button>
                </div>
              </div>
              <div className="mt-2 text-[11.5px] text-muted">
                当前类型：{TEX_KINDS.find((k) => k.key === texKind)?.label ?? "纸纹"} · {TEX_KINDS.find((k) => k.key === texKind)?.hint}
              </div>
            </section>

            {texReport && (
              <section className="rounded-2xl border border-border bg-surface p-4">
                <div className="flex flex-wrap items-center gap-2">
                  <div className="text-[13.5px] font-medium text-foreground">{texReport.kindLabel} · 实测结果</div>
                  <span className="rounded-full bg-surface-secondary px-2 py-0.5 text-[11px] text-muted">
                    {texReport.canvasSize}×{texReport.canvasSize} 画布 · {texReport.textureSize}×{texReport.textureSize} 纹理 · {texReport.passes} 遍 × {texReport.threads} 线程
                  </span>
                  <span
                    className={
                      "ml-auto rounded-full px-2 py-0.5 text-[11px] " +
                      (texReport.exactMatchMulti && (!texReport.gpuAvailable || texReport.exactMatchGpu) && (!texReport.hybrid || texReport.exactMatchHybrid)
                        ? "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300"
                        : "bg-amber-500/15 text-amber-700 dark:text-amber-300")
                    }
                  >
                    {texReport.exactMatchMulti && (!texReport.gpuAvailable || texReport.exactMatchGpu) && (!texReport.hybrid || texReport.exactMatchHybrid)
                      ? "并行输出逐位一致"
                      : "存在不一致项"}
                  </span>
                </div>
                <div className="mt-3 grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
                  <div className="rounded-xl border border-border/60 bg-surface-secondary/40 p-3">
                    <div className="text-[11.5px] text-muted">CPU 单线程</div>
                    <div className="mt-1 font-mono text-[18px] font-semibold text-foreground">{texReport.cpuSingle.avgMs.toFixed(2)} ms</div>
                    <div className="mt-1 text-[11px] text-muted">最小 {texReport.cpuSingle.minMs.toFixed(2)} / 最大 {texReport.cpuSingle.maxMs.toFixed(2)}</div>
                  </div>
                  <div className="rounded-xl border border-border/60 bg-surface-secondary/40 p-3">
                    <div className="text-[11.5px] text-muted">CPU 多线程</div>
                    <div className="mt-1 font-mono text-[18px] font-semibold text-emerald-600 dark:text-emerald-400">
                      {texReport.cpuMulti.avgMs.toFixed(2)} ms · {texReport.speedupMulti.toFixed(2)}×
                    </div>
                    <div className="mt-1 text-[11px] text-muted">{texReport.exactMatchMulti ? "与单线程逐位一致" : "校验和与单线程不一致"}</div>
                  </div>
                  <div className="rounded-xl border border-border/60 bg-surface-secondary/40 p-3">
                    <div className="text-[11.5px] text-muted">D3D11 GPU</div>
                    {texReport.gpu ? (
                      <>
                        <div className="mt-1 font-mono text-[18px] font-semibold text-sky-600 dark:text-sky-400">
                          {texReport.gpu.avgMs.toFixed(2)} ms · {(texReport.speedupGpu ?? 0).toFixed(2)}×
                        </div>
                        <div className="mt-1 text-[11px] text-muted">
                          {texReport.exactMatchGpu ? "逐位一致" : "校验和不一致"} · {texReport.gpuDevice || "GPU"}
                        </div>
                      </>
                    ) : (
                      <div className="mt-2 text-[12px] text-muted">GPU 不可用：{texReport.gpuError || "初始化失败"}</div>
                    )}
                  </div>
                  <div className="rounded-xl border border-border/60 bg-surface-secondary/40 p-3">
                    <div className="text-[11.5px] text-muted">CPU + GPU 混合</div>
                    {texReport.hybrid ? (
                      <>
                        <div className="mt-1 font-mono text-[18px] font-semibold text-amber-600 dark:text-amber-400">
                          {texReport.hybrid.avgMs.toFixed(2)} ms · {(texReport.speedupHybrid ?? 0).toFixed(2)}×
                        </div>
                        <div className="mt-1 text-[11px] text-muted">{texReport.exactMatchHybrid ? "逐位一致" : "校验和不一致"}</div>
                      </>
                    ) : (
                      <div className="mt-2 text-[12px] text-muted">本次未完成混合方案</div>
                    )}
                  </div>
                </div>
                <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-muted">
                  <span>校验和：<span className="font-mono text-foreground">{texReport.checksumSingle}</span></span>
                  <span>路径：{texReport.description}</span>
                  <span>GPU 耗时包含上传、计算与回读</span>
                </div>
                <div className="mt-2 text-[11.5px] leading-relaxed text-muted">{texReport.note}</div>
              </section>
            )}

            <section className="rounded-2xl border border-border bg-surface p-4">
              <div className="text-[13.5px] font-medium text-foreground">特定纹理笔刷的适配建议（不改软件文件）</div>
              <ul className="mt-2 space-y-1.5 text-[12px] leading-relaxed text-muted">
                <li>• <span className="font-medium text-foreground">纸纹 / 颗粒 / 双重笔刷</span>：尽量保持「全部逻辑线程」，不要用其它工具限制 CSP / 优动漫的 CPU 核心数；在「软件适配」页一键套用推荐档位，让画布更新与大尺寸笔刷能用到多核。</li>
                <li>• <span className="font-medium text-foreground">图章 / 复杂笔尖 / 水彩混色纹理</span>：按官方说明，画布绘制更新与大尺寸笔刷可多核，但底子混色 / 渗色与邻域扩散具有前后依赖，主要由单线程计算，带邻域依赖的部分不能强行拆分。软件内建议：底子混色避免选「渗出」（可选「适合图层」或普通混合），水彩边界保持「在拖拽后处理」开启。</li>
                <li>• <span className="font-medium text-foreground">笔尖与纹理尺寸</span>：高分辨率纹理（1024px+）叠加多图章、大直径、小间距会放大缓存与带宽压力。可在笔刷副本里降低纹理分辨率、减少副笔刷/图章层数、适当拉大间距或缩小笔尖；大直径笔刷本身不是问题，但长期 500px 以上且叠满效果时更容易卡顿。</li>
                <li>• <span className="font-medium text-foreground">GPU 能帮什么</span>：官方说明显卡加速主要影响画布显示、3D 与部分滤镜，不会把整个笔刷内核搬到 GPU；双显卡机型可在「软件适配」页把 CSP / 优动漫设为高性能 GPU，减少走核显带来的显示与滤镜延迟。</li>
                <li>• <span className="font-medium text-foreground">ArtKit 后台让路</span>：切到「实时监控与调度」启用「自动性能模式」：优动漫 / CSP 高负载持续 2 秒后自动降低素材库、找参考等后台功能与自身采样优先级；取色器与自动保存不降级。</li>
              </ul>
            </section>
          </>
        )}

        {tab === "adapt" && (
          <>
            <section className="rounded-2xl border border-border bg-surface px-4 py-3">
              <div className="flex items-start gap-2 text-[12px] leading-relaxed text-muted">
                <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0 text-accent" />
                <div>
                  针对 CSP 与优动漫 PAINT 的笔刷优化（测试阶段）：只做进程级适配（优先级、CPU 核心、资源调度）与软件内设置建议。
                  ArtKit 仅使用 Windows 官方进程级接口，<span className="font-medium text-foreground">不注入 DLL、不 Hook、不改软件文件，也不对程序加壳</span>，减少杀毒软件误报；所有改动都可恢复。
                </div>
              </div>
            </section>

            <section className="rounded-2xl border border-border bg-surface p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="text-[13.5px] font-medium text-foreground">笔刷加速设置</div>
                <span className="text-[11px] text-muted">作用于 CSP / 优动漫；所有改动都可在下方一键恢复</span>
              </div>
              <div className="mt-3 grid gap-3 lg:grid-cols-3">
                <div className="rounded-xl border border-border/70 bg-surface-secondary/40 p-3">
                  <div className="text-[12px] font-medium text-foreground">推荐档位</div>
                  <div className="mt-1 text-[11px] leading-relaxed text-muted">测试阶段，有概率出现 bug，不建议安装。</div>
                  <div className="mt-2 flex flex-wrap gap-1.5">
                    {ADAPT_PRESETS.map((p) => (
                      <button
                        key={p.key}
                        type="button"
                        title={p.note}
                        disabled={adaptSettingBusy}
                        onClick={() =>
                          void updateAdaptSetting(
                            { adaptPreset: p.key },
                            `推荐档位已切换为「${p.label}」：${p.note}。`,
                          )
                        }
                        className={
                          "inline-flex h-7 items-center rounded-lg border px-2.5 text-[11.5px] transition-colors disabled:opacity-40 " +
                          (activePreset.key === p.key
                            ? "border-accent/60 bg-accent/10 text-accent"
                            : "border-border bg-surface text-foreground hover:border-accent/50")
                        }
                      >
                        {p.label}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="rounded-xl border border-border/70 bg-surface-secondary/40 p-3">
                  <div className="text-[12px] font-medium text-foreground">启动时自动套用</div>
                  <div className="mt-1 text-[11px] leading-relaxed text-muted">开启后，CSP / 优动漫新进程出现约 1 秒内自动套用已记住的档位。</div>
                  <div className="mt-2 flex flex-wrap gap-1.5">
                    {([true, false] as const).map((v) => (
                      <button
                        key={String(v)}
                        type="button"
                        disabled={adaptSettingBusy}
                        onClick={() =>
                          void updateAdaptSetting(
                            { adaptAutoApply: v },
                            v ? "已开启启动时自动套用。" : "已关闭启动时自动套用：已记住的档位仍会保留，软件启动后需手动点「一键适配」。",
                          )
                        }
                        className={
                          "inline-flex h-7 items-center rounded-lg border px-2.5 text-[11.5px] transition-colors disabled:opacity-40 " +
                          ((adaptSettings.autoApply ?? true) === v
                            ? "border-accent/60 bg-accent/10 text-accent"
                            : "border-border bg-surface text-foreground hover:border-accent/50")
                        }
                      >
                        {v ? "开启" : "关闭"}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="rounded-xl border border-border/70 bg-surface-secondary/40 p-3">
                  <div className="text-[12px] font-medium text-foreground">持续保持适配</div>
                  <div className="mt-1 text-[11px] leading-relaxed text-muted">如果软件初始化或系统把优先级 / CPU 核心数改回默认，自动重新套用已选档位。</div>
                  <div className="mt-2 flex flex-wrap gap-1.5">
                    {([true, false] as const).map((v) => (
                      <button
                        key={String(v)}
                        type="button"
                        disabled={adaptSettingBusy}
                        onClick={() =>
                          void updateAdaptSetting(
                            { adaptKeepApplied: v },
                            v ? "已开启持续保持适配。" : "已关闭持续保持适配：只套用一次，之后由软件与系统自行管理。",
                          )
                        }
                        className={
                          "inline-flex h-7 items-center rounded-lg border px-2.5 text-[11.5px] transition-colors disabled:opacity-40 " +
                          ((adaptSettings.keepApplied ?? true) === v
                            ? "border-accent/60 bg-accent/10 text-accent"
                            : "border-border bg-surface text-foreground hover:border-accent/50")
                        }
                      >
                        {v ? "开启" : "关闭"}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
              <div className="mt-2 text-[11px] leading-relaxed text-muted">
                说明：关闭「启动时自动套用」不会删除已记住的档位；点击某软件的「恢复此软件默认」或页面底部「恢复原始状态」会停止该软件的持续保持并还原所有改动。
              </div>
            </section>

            <section className="rounded-2xl border border-border bg-surface p-4">
              <div className="flex flex-wrap items-center gap-2">
                <div className="text-[13.5px] font-medium text-foreground">本机硬件与系统概况</div>
                {scanning && <RefreshCw className="h-3.5 w-3.5 animate-spin text-muted" />}
              </div>
              {system ? (
                <div className="mt-3 grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
                  <div className="rounded-xl border border-border/70 bg-surface-secondary/40 p-3">
                    <div className="text-[11px] text-muted">处理器</div>
                    <div className="mt-1 break-words text-[12.5px] font-medium text-foreground">{system.cpuName || "未知"}</div>
                    <div className="mt-1 text-[11px] text-muted">
                      {system.physicalCores} 物理核心 / {system.logicalCores} 逻辑线程{system.smtEnabled ? " · 支持 SMT" : " · 无 SMT"}
                    </div>
                    <div className="mt-1 font-mono text-[10.5px] text-muted">
                      全部 {system.allMask} · 物理核心 {system.physicalMask}
                    </div>
                  </div>
                  <div className="rounded-xl border border-border/70 bg-surface-secondary/40 p-3">
                    <div className="text-[11px] text-muted">内存</div>
                    <div className="mt-1 text-[12.5px] font-medium text-foreground">{(system.totalRamMb / 1024).toFixed(1)} GB 总内存</div>
                    <div className="mt-1 text-[11px] text-muted">当前可用约 {(system.availableRamMb / 1024).toFixed(1)} GB</div>
                    <div className="mt-1 text-[11px] text-muted">
                      软件内可用内存建议上限参考：约 <span className="font-medium text-foreground">{system.recommendedMemMb} MB</span>
                    </div>
                  </div>
                  <div className="rounded-xl border border-border/70 bg-surface-secondary/40 p-3 sm:col-span-2">
                    <div className="text-[11px] text-muted">显卡（DXGI 枚举）</div>
                    {system.gpus.length > 0 ? (
                      <ul className="mt-1 space-y-0.5 text-[12px] text-foreground">
                        {system.gpus.map((g, i) => (
                          <li key={i} className="break-words">
                            {g.name}
                            {g.vramMb > 0 && <span className="text-muted"> · 显存约 {(g.vramMb / 1024).toFixed(1)} GB</span>}
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <div className="mt-1 text-[12px] text-muted">未枚举到硬件显卡</div>
                    )}
                    <div className="mt-1 text-[11px] leading-relaxed text-muted">
                      GPU 偏好在「Windows 设置 → 系统 → 显示 → 图形」中按应用生效；桌面独显 + 核显笔记本建议把 CSP / 优动漫设为高性能。
                    </div>
                  </div>
                </div>
              ) : (
                <div className="mt-3 text-[12px] text-muted">正在读取硬件信息…</div>
              )}
            </section>

            {renderAdaptCard("csp", "CLIP STUDIO PAINT（CSP）", scan?.csp)}
            {renderAdaptCard("udm", "优动漫 PAINT（国行 CSP）", scan?.udm)}

            <section className="rounded-2xl border border-border bg-surface p-4">
              <div className="text-[13.5px] font-medium text-foreground">软件内设置与笔刷建议（只读引导，不直接改软件偏好）</div>
              <ul className="mt-2 space-y-1.5 text-[12px] leading-relaxed text-muted">
                <li>• <span className="font-medium text-foreground">内存 / 撤销</span>：在软件「文件 → 环境设置 → 性能」里把可用内存设为约 {system?.recommendedMemMb ?? "总内存的 75%"} MB（给系统、ArtKit 与驱动留出余量）；撤销次数按需降到 30～50；虚拟内存放 SSD，并保持足够可用空间。</li>
                <li>• <span className="font-medium text-foreground">CPU 单核 / 多核</span>：CSP 官方说明画布绘制更新与大尺寸笔刷会使用多核，但底子混色 / 渗色等带先后依赖的部分仍主要走单线程。保持「全部逻辑线程」，不要人为限制核心数；若实时监控发现长期只有 1 个线程吃满，优先减少水彩混色 / 纹理叠层或缩小笔尖，而不是强拆实时笔触。</li>
                <li>• <span className="font-medium text-foreground">GPU 加速</span>：若软件环境设置里有 GPU 加速选项就保持开启；并在上方把 Windows 图形偏好设为「高性能 GPU」。官方说明显卡主要改善画布显示、3D 与部分滤镜，不会把整个笔刷内核搬到 GPU；重启软件后 GPU 偏好才生效。</li>
                <li>• <span className="font-medium text-foreground">笔刷参数</span>：底子混色避免选「渗出」；水彩边界保持「在拖拽后处理」开启；高分辨率纸纹 / 笔尖纹理（1024px+）可复制笔刷后降低尺寸，减少副笔刷 / 图章层数，适当拉大间距；只改副本，不破坏原笔刷。</li>
                <li>• <span className="font-medium text-foreground">画布与图层</span>：高分辨率、多图层时减少撤销步数、隐藏无关图层、必要时降低画布显示倍率；绘画时避免同时运行其他高内存软件。</li>
              </ul>
            </section>

            <section className="rounded-2xl border border-border bg-surface p-4">
              <div className="text-[13.5px] font-medium text-foreground">安全回退与测量边界</div>
              <ul className="mt-2 space-y-1.5 text-[12px] leading-relaxed text-muted">
                <li>• 单软件回退：每张软件卡片上的「恢复此软件默认」会移除它的自动适配档位，并恢复当前进程的原始优先级、CPU 亲和性与 ArtKit 修改前的 GPU 偏好。</li>
                <li>• 全部回退：「实时监控与调度」里的「恢复原始状态」会恢复所有进程级改动、还原所有 GPU 偏好备份、关闭自动适配并切回性能监控模式。</li>
                <li>• 改动范围：仅调整目标进程的优先级 / 亲和性与资源调度；手动点击 GPU 偏好时才写当前用户 `HKCU` 设置。不需要管理员权限，不修改软件安装目录、笔刷素材、预设、颜色混合结果、系统服务或系统核心参数。</li>
                <li>• 真实边界：外部程序无法在不注入 / Hook / 修改软件的情况下把闭源笔刷引擎改成多核或 GPU 计算；「仅物理核心」是可选实验档（减少 SMT 兄弟线程争用），若手感变差请切回「全部逻辑线程」。纹理参考内核是 ArtKit 自己的实测数据，不冒充 CSP / 优动漫内部耗时。</li>
              </ul>
            </section>
          </>
        )}
      </div>
    </div>
  );
}