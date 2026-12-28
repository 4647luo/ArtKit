import {
  Cpu,
  EyeOff,
  Layers,
  MonitorCheck,
  ShieldCheck,
  Sparkles,
  TriangleAlert,
} from "lucide-react";
import { useApp } from "@/hooks/useApp";
import { Badge, Card, PageHeader, cx } from "@/components/ui";

const FEATURES = [
  { title: "功能宿主架构", desc: "铜锣烧工具箱主程序只负责运行环境、功能管理与通信服务；每个具体工具都是独立功能，由安装程序按需选择安装，可在首页中启用、禁用或卸载。" },
  { title: "独立进程隔离", desc: "功能以独立进程运行并通过带版本号的 JSON-RPC 协议通信，功能异常退出不会导致主程序崩溃；前端 UI 经权限与 API 约束运行在同一 WebView 中。" },
  { title: "取色器功能", desc: "真实屏幕取色、实时像素放大镜、自动复制 HEX 并写入绘画软件前景色、最近 10 条取色记录。" },
  { title: "参考画布", desc: "轻量参考图画布：添加本地图片、拖拽导入、Ctrl+V 粘贴、拖动缩放、窗口置顶与布局自动保存。" },
  { title: "功能通信与联动", desc: "功能之间只能通过宿主提供的通信服务协作，例如把参考画布结果保存到素材库；各功能保持独立，不互相干扰核心操作。" },
];

const COMPAT = [
  { name: "Adobe Photoshop", note: "CEP 桥接扩展，普通窗口 / 最大化 / 多显示器 / 高 DPI" },
  { name: "Clip Studio Paint", note: "Companion 手机模式配对" },
  { name: "优动漫 PAINT", note: "内存颜色槽，与 CSP 分别验证" },
  { name: "PaintTool SAI 2", note: "内存颜色槽（2026.12.01 已实测）" },
  { name: "PaintTool SAI 1", note: "识别窗口，仅复制 HEX（不支持直接写入）" },
];

const LIMITS = [
  "独占全屏（DirectX Exclusive Fullscreen）画面、受保护内容（如 DRM 视频）无法被系统截取，此时取色可能得到黑色或桌面内容。",
  "HDR 画面、广色域显示器或启用系统颜色管理时，捕获到的数值取决于桌面合成后的显示状态，可能与绘图软件内部数值存在差异。",
  "普通屏幕取色读取的是屏幕最终显示像素，不等于直接获取绘图软件内部图层颜色；铜锣烧工具箱不依赖也不修改绘图软件的私有接口。",
];

export function AboutPage() {
  const { appVersion, plugins, navigate } = useApp();
  const installedList = plugins.filter((p) => p.installed);
  const installed = installedList.length;

  return (
    <div className="ak-fade-in">
      <PageHeader title="关于" subtitle="铜锣烧工具箱版本信息、功能架构、兼容性说明与隐私承诺。" />

      {/* Hero */}
      <Card className="relative overflow-hidden">
        <div className="relative flex flex-wrap items-center gap-5">
          <img src="/icon.png" alt="铜锣烧工具箱" className="h-18 w-18 rounded-[18px] shadow-sm" draggable={false} />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2.5">
              <h2 className="text-[24px] font-semibold tracking-tight text-fg">铜锣烧工具箱</h2>
              <Badge tone="accent">v{appVersion}</Badge>
              <Badge tone="muted">Windows 桌面版</Badge>
            </div>
            <div className="mt-1 text-[14px] text-muted">专业绘画辅助工具箱 · 一个主程序，多个独立功能。</div>
            <div className="mt-1 text-[12.5px] text-muted">
              为数字绘画师、插画师、漫画创作者与动漫设计师打造的功能化桌面辅助工具箱。当前已安装 {installed} 个功能
              {installed > 0 ? `（${installedList.map((p) => p.manifest.name).join("、")}）` : ""}。
            </div>
          </div>
          <div className="flex max-w-[300px] flex-col items-end gap-1.5">
            <Badge tone="accent">功能由安装程序管理</Badge>
            <span className="text-right text-[11.5px] leading-4 text-muted">
              添加或重新安装功能请重新运行 铜锣烧工具箱安装程序；已安装功能可在首页中启用、禁用或卸载。
            </span>
          </div>
        </div>
      </Card>

      <div className="mt-5 grid grid-cols-2 gap-4">
        {/* Features */}
        <Card>
          <div className="mb-3 flex items-center gap-2 text-[14.5px] font-semibold text-fg">
            <Sparkles className="h-4.5 w-4.5 text-accent" /> 核心能力
          </div>
          <div className="grid grid-cols-1 gap-2.5">
            {FEATURES.map((f) => (
              <div key={f.title} className="rounded-xl border border-border bg-surface2/50 px-3.5 py-3">
                <div className="text-[13.5px] font-medium text-fg">{f.title}</div>
                <div className="mt-0.5 text-[12.5px] leading-5 text-muted">{f.desc}</div>
              </div>
            ))}
          </div>
        </Card>

        <div className="space-y-4">
          {/* Compatibility */}
          <Card>
            <div className="mb-3 flex items-center gap-2 text-[14.5px] font-semibold text-fg">
              <MonitorCheck className="h-4.5 w-4.5 text-accent" /> 绘画软件兼容性
            </div>
            <div className="space-y-2">
              {COMPAT.map((c) => (
                <div key={c.name} className="flex items-center justify-between gap-3 rounded-xl border border-border bg-surface2/50 px-3.5 py-2.5">
                  <div>
                    <div className="text-[13.5px] font-medium text-fg">{c.name}</div>
                    <div className="text-[12px] text-muted">{c.note}</div>
                  </div>
                  <Badge tone="ok" dot>
                    兼容目标
                  </Badge>
                </div>
              ))}
            </div>
            <div className="mt-2.5 text-[12px] leading-5 text-muted">
              兼容要求：普通窗口模式、最大化窗口模式、多显示器、高 DPI 环境下均可取色；取色完成后自动恢复到原绘图软件，不破坏其原有快捷键与绘画操作。
            </div>
          </Card>

          {/* Limitations */}
          <Card>
            <div className="mb-3 flex items-center gap-2 text-[14.5px] font-semibold text-fg">
              <TriangleAlert className="h-4.5 w-4.5 text-warn" /> 已知限制与提示
            </div>
            <ul className="space-y-2">
              {LIMITS.map((l, i) => (
                <li key={i} className="flex gap-2.5 text-[12.5px] leading-5 text-muted">
                  <span className="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full bg-warn/80" />
                  <span>{l}</span>
                </li>
              ))}
            </ul>
          </Card>
        </div>
      </div>

      <div className="mt-4 grid grid-cols-2 gap-4">
        {/* Privacy */}
        <Card>
          <div className="mb-3 flex items-center gap-2 text-[14.5px] font-semibold text-fg">
            <ShieldCheck className="h-4.5 w-4.5 text-ok" /> 隐私与安全
          </div>
          <div className="space-y-2 text-[12.5px] leading-5 text-muted">
            {[
              "默认完全本地运行，不需要注册账号。",
              "不上传屏幕内容、不读取也不上传绘画文件，不收集无关个人数据。",
              "屏幕画面只在取色瞬间于本机内存中处理，不写入磁盘。",
              "安装程序只复制用户勾选的功能；发布清单记录每个功能包的 SHA-256，用于校验发布产物是否被改动。",
              "用户数据（%APPDATA%\\com.artkit.desktop）与功能程序文件分开存放，维护安装或卸载功能时默认保留历史与设置。",
              "每个功能运行在独立进程，默认只读写自己的配置与数据目录，并通过宿主通信总线协作；独立进程提供的是崩溃隔离，不是操作系统级沙箱，不能阻止功能访问当前用户可读写的文件。",
            ].map((t, i) => (
              <div key={i} className="flex gap-2.5">
                <span className="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full bg-ok/80" />
                <span>{t}</span>
              </div>
            ))}
          </div>
        </Card>

        {/* Architecture */}
        <Card>
          <div className="mb-3 flex items-center gap-2 text-[14.5px] font-semibold text-fg">
            <Layers className="h-4.5 w-4.5 text-accent" /> 技术架构
          </div>
          <div className="grid grid-cols-2 gap-2">
            {[
              ["核心语言", "Rust"],
              ["桌面框架", "Tauri 2"],
              ["前端", "React 19 + TypeScript"],
              ["样式 / 图标", "Tailwind CSS 4 · Lucide"],
              ["异步运行时", "Tokio"],
              ["本地数据库", "SQLite（rusqlite）"],
              ["配置存储", "JSON"],
              ["功能接口", "版本化 Plugin API 1.0"],
              ["功能隔离", "独立进程 + stdio JSON-RPC（崩溃隔离）"],
              ["屏幕捕获", "Windows GDI 虚拟桌面快照"],
            ].map(([k, v]) => (
              <div key={k} className="rounded-lg border border-border bg-surface2/50 px-3 py-2">
                <div className="text-[11px] text-muted">{k}</div>
                <div className="mt-0.5 text-[12.5px] font-medium text-fg">{v}</div>
              </div>
            ))}
          </div>
          <div className="mt-3 flex items-start gap-2 rounded-xl border border-border bg-surface2/50 px-3.5 py-2.5 text-[12px] leading-5 text-muted">
            <Cpu className="mt-0.5 h-3.5 w-3.5 shrink-0 text-accent" />
            功能管理不采用未经版本管理的 Rust 动态库 ABI 协议；铜锣烧工具箱使用安装时按勾选复制的独立进程功能包，每个功能由独立进程运行。
          </div>
        </Card>
      </div>

      <div className="mt-4 flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-surface2/60 px-4 py-3 text-[12px] text-muted">
        <span className="flex items-center gap-2">
          <EyeOff className="h-3.5 w-3.5" />
          许可证：MIT · 版权所有 © 2026 铜锣烧工具箱
        </span>
        <div className="flex items-center gap-2">
          <button className={cx("focus-ring rounded-md text-accent hover:underline")} onClick={() => navigate("home")}>
            首页
          </button>
          <span className="text-borderstrong">·</span>
          <button className={cx("focus-ring rounded-md text-accent hover:underline")} onClick={() => navigate("settings")}>
            设置
          </button>
        </div>
      </div>
    </div>
  );
}