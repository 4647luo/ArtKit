// 设置 → 关于：版本信息、检查更新、反馈与免责声明。
// 从 SettingsModal 独立出来，检查更新与日志反馈的状态只在打开关于页时挂载。

import { useState } from "react";
import { ExternalLink, Info, Mail, MessageCircle, RefreshCw, Sparkles } from "lucide-react";
import { api, errText } from "@/lib/api";
import { useApp } from "@/hooks/useApp";
import { Button, Modal } from "@/components/ui";
import { Group, Row } from "@/components/SettingsUI";
import { DisclaimerGroup } from "@/components/settings/DisclaimerGroup";
import { UpdateDialog } from "@/components/UpdateDialog";
import { COLOR_PICKER_ID, DEFAULT_TOOL_IDS } from "@/plugins/registry";
import {
  checkForUpdates,
  GITHUB_REPO_URL,
  saveSkippedVersion,
  updateDownloadTarget,
  type UpdateRelease,
} from "@/lib/updates";

export function AboutSection() {
  const { settings, plugins, appVersion, toast } = useApp();
  const [feedbackOpen, setFeedbackOpen] = useState(false);
  const [feedbackBusy, setFeedbackBusy] = useState(false);
  const [feedbackLogPath, setFeedbackLogPath] = useState<string | null>(null);
  const [feedbackError, setFeedbackError] = useState<string | null>(null);
  const [feedbackDownloadBusy, setFeedbackDownloadBusy] = useState(false);
  const [updateCheckBusy, setUpdateCheckBusy] = useState(false);
  const [updateCheckMsg, setUpdateCheckMsg] = useState("");
  const [manualUpdate, setManualUpdate] = useState<UpdateRelease | null>(null);

  const enabledCount = plugins
    .filter((p) => p.installed && p.enabled && p.manifest.stage === "stable")
    .sort((a, b) => {
      const ia = DEFAULT_TOOL_IDS.indexOf(a.manifest.id);
      const ib = DEFAULT_TOOL_IDS.indexOf(b.manifest.id);
      return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
    }).length;

  const runManualUpdateCheck = async () => {
    if (updateCheckBusy) return;
    setUpdateCheckBusy(true);
    setUpdateCheckMsg("正在检查 GitHub 最新版本…");
    try {
      const res = await checkForUpdates(appVersion);
      setUpdateCheckMsg(res.message);
      if (res.status === "available" && res.release) {
        setManualUpdate(res.release);
      } else if (res.status === "latest" || res.status === "none") {
        toast("success", res.message);
      } else {
        toast("error", res.message);
      }
    } catch (e) {
      const msg = `检查更新失败：${errText(e)}`;
      setUpdateCheckMsg(msg);
      toast("error", msg);
    } finally {
      setUpdateCheckBusy(false);
    }
  };

  const openManualUpdate = async () => {
    if (!manualUpdate) return;
    const target = updateDownloadTarget(manualUpdate);
    try {
      await api.openUrl(target);
      toast(
        "success",
        manualUpdate.downloadUrl
          ? `已打开安装包下载链接，下载完成后运行即可更新到 v${manualUpdate.version}`
          : `已打开 GitHub Releases 页面，请下载 v${manualUpdate.version} 安装包`,
      );
      setManualUpdate(null);
    } catch (e) {
      toast("error", `打开更新链接失败：${errText(e)}`);
    }
  };

  const skipManualUpdate = () => {
    if (!manualUpdate) return;
    saveSkippedVersion(manualUpdate.version);
    toast("info", `已设置 v${manualUpdate.version} 不再提醒`);
    setManualUpdate(null);
  };

  const collectFeedbackDiag = async () => {
    try {
      const [diag, poll] = await Promise.all([
        api.pluginInvoke(COLOR_PICKER_ID, "software.diagnostics", {}, 2500).catch(() => null),
        api.pluginInvoke(COLOR_PICKER_ID, "software.poll", {}, 2500).catch(() => null),
      ]);
      return [
        `appVersion: ${appVersion}`,
        `theme: ${settings.general.theme}`,
        `plugins: ${plugins.map((p) => `${p.manifest.id}:${p.enabled ? "enabled" : "disabled"}:${p.installed ? "installed" : "not-installed"}`).join(", ")}`,
        `software: ${JSON.stringify((poll as { adapters?: unknown } | null)?.adapters ?? null)}`,
        `diagnostics: ${JSON.stringify(diag)}`,
      ].join("\n");
    } catch {
      return `appVersion: ${appVersion}`;
    }
  };

  const downloadFeedbackLog = async () => {
    if (feedbackDownloadBusy) return;
    setFeedbackDownloadBusy(true);
    setFeedbackError(null);
    try {
      const dest = await api.dialogSaveFile("保存日志文件", `铜锣烧工具箱-反馈日志-v${appVersion}.txt`, ["txt"]);
      if (!dest) return;
      const diagText = await collectFeedbackDiag();
      const path = await api.exportFeedbackLog(diagText, dest);
      setFeedbackLogPath(path);
      void api.copyText(path).catch(() => undefined);
      setFeedbackOpen(true);
    } catch (e) {
      setFeedbackError(String(e));
      setFeedbackOpen(true);
    } finally {
      setFeedbackDownloadBusy(false);
    }
  };

  const openFeedbackMail = (logPath?: string) => {
    const subject = encodeURIComponent(`铜锣烧工具箱 v${appVersion} 问题反馈`);
    const lines = [
      "问题描述：",
      "",
      "复现步骤：",
      "",
      "期望结果：",
      "",
      logPath
        ? `日志文件已生成，请将其作为附件添加到本邮件：\n${logPath}`
        : "（本次未附带日志文件）",
    ];
    const body = encodeURIComponent(lines.join("\n"));
    void api.openUrl(`mailto:lianjingup@outlook.com?subject=${subject}&body=${body}`).catch(() => undefined);
  };

  const sendFeedbackWithLog = async () => {
    if (feedbackBusy) return;
    setFeedbackBusy(true);
    setFeedbackError(null);
    try {
      const diagText = await collectFeedbackDiag();
      const path = await api.prepareFeedbackLog(diagText);
      setFeedbackLogPath(path);
      void api.copyText(path).catch(() => undefined);
      openFeedbackMail(path);
    } catch (e) {
      setFeedbackError(String(e));
    } finally {
      setFeedbackBusy(false);
    }
  };

  return (
    <>
      <div className="mx-auto max-w-[720px]">
        <div className="mb-5 flex items-center gap-4 rounded-[22px] border border-border/60 bg-surface px-5 py-5 shadow-[0_1px_2px_rgba(16,24,40,0.04)]">
          <img src="/icon.png" alt="铜锣烧工具箱" className="h-14 w-14 rounded-2xl shadow-sm" draggable={false} />
          <div className="min-w-0 flex-1">
            <div className="text-[18px] font-semibold tracking-tight text-foreground">铜锣烧工具箱</div>
            <div className="mt-0.5 text-[12px] text-muted">轻量桌面创作工具箱 · 使用本软件即表示同意下方《用户协议与免责声明》</div>
          </div>
          <div className="rounded-full bg-accent-soft px-3 py-1 font-mono text-[12px] font-medium text-accent">
            v{appVersion}
          </div>
        </div>

        <Group title="版本信息">
          <Row icon={Info} color="#F59E0B" title="铜锣烧工具箱版本">
            <span className="font-mono text-[12.5px] text-muted">v{appVersion}</span>
          </Row>
          <Row icon={Sparkles} color="#EC4899" title="已安装功能">
            <span className="text-[12.5px] text-muted">{enabledCount} 个已启用</span>
          </Row>
          <Row
            icon={RefreshCw}
            color="#3B82F6"
            title="检查更新"
            desc={updateCheckMsg || undefined}
          >
            <button
              type="button"
              disabled={updateCheckBusy}
              onClick={() => void runManualUpdateCheck()}
              className="rounded-full border border-border px-3 py-1 text-[11.5px] font-medium text-foreground hover:bg-surface-secondary disabled:opacity-50"
            >
              {updateCheckBusy ? "检查中…" : "检查更新"}
            </button>
          </Row>
          <Row icon={ExternalLink} color="#8B5CF6" title="GitHub 仓库">
            <button
              type="button"
              onClick={() => void api.openUrl(GITHUB_REPO_URL).catch((e) => toast("error", `打开仓库失败：${errText(e)}`))}
              className="rounded-full bg-accent-soft px-3 py-1 text-[11.5px] font-medium text-accent hover:underline"
            >
              打开仓库
            </button>
          </Row>
        </Group>

        <Group title="联系与反馈">
          <Row icon={MessageCircle} color="#22C55E" title="讨论群" desc="欢迎加入 QQ 讨论群交流使用问题与建议。">
            <span className="font-mono text-[12.5px] text-foreground">QQ 1134997677</span>
          </Row>
          <Row icon={Mail} color="#3B82F6" title="问题反馈邮箱" desc="lianjingup@outlook.com">
            <div className="flex items-center gap-2">
              <button
                type="button"
                disabled={feedbackDownloadBusy}
                onClick={() => void downloadFeedbackLog()}
                className="rounded-full border border-border px-3 py-1 text-[11.5px] font-medium text-foreground hover:bg-surface-secondary disabled:opacity-50"
              >
                {feedbackDownloadBusy ? "生成中…" : "下载日志文件"}
              </button>
              <button
                type="button"
                onClick={() => {
                  setFeedbackLogPath(null);
                  setFeedbackError(null);
                  setFeedbackOpen(true);
                }}
                className="rounded-full bg-accent-soft px-3 py-1 text-[11.5px] font-medium text-accent hover:underline"
              >
                发送邮件
              </button>
            </div>
          </Row>
        </Group>

        <DisclaimerGroup />
      </div>

      <Modal
        open={feedbackOpen}
        title="发送问题反馈"
        width={460}
        onClose={() => {
          if (feedbackBusy) return;
          setFeedbackOpen(false);
        }}
        footer={
          feedbackLogPath ? (
            <>
              <button
                type="button"
                onClick={() => void api.openPathInExplorer(feedbackLogPath).catch(() => undefined)}
                className="rounded-lg border border-border px-3 py-1.5 text-[12px] font-medium text-foreground hover:bg-surface-secondary"
              >
                打开日志位置
              </button>
              <button
                type="button"
                onClick={() => setFeedbackOpen(false)}
                className="rounded-lg bg-accent px-3 py-1.5 text-[12px] font-medium text-accent-foreground"
              >
                完成
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                disabled={feedbackBusy}
                onClick={() => {
                  openFeedbackMail();
                  setFeedbackOpen(false);
                }}
                className="rounded-lg border border-border px-3 py-1.5 text-[12px] font-medium text-foreground hover:bg-surface-secondary disabled:opacity-50"
              >
                不附带，直接发送
              </button>
              <button
                type="button"
                disabled={feedbackBusy}
                onClick={() => void sendFeedbackWithLog()}
                className="rounded-lg bg-accent px-3 py-1.5 text-[12px] font-medium text-accent-foreground disabled:opacity-50"
              >
                {feedbackBusy ? "正在生成日志…" : "附带日志并发送"}
              </button>
            </>
          )
        }
      >
        {feedbackLogPath ? (
          <div className="space-y-2 text-[12.5px] leading-5 text-foreground">
            <p>日志文件已生成并复制路径，可自行将其作为附件发送到 lianjingup@outlook.com：</p>
            <div className="break-all rounded-lg border border-border bg-surface-secondary px-2.5 py-2 font-mono text-[11px] text-muted">
              {feedbackLogPath}
            </div>
            <p className="text-muted">点击「打开日志位置」可在文件夹中看到该文件，直接拖入邮件即可。</p>
          </div>
        ) : (
          <div className="space-y-2 text-[12.5px] leading-5 text-foreground">
            <p className="font-medium">发送邮件时是否附带日志文件？</p>
            <p className="text-muted">
              附带日志有助于快速定位问题。日志仅包含程序版本、功能启用状态、绘画软件连接状态、颜色传输错误与运行日志，并会自动去除用户名、邮箱等个人隐私信息。
            </p>
            {feedbackError && <p className="text-danger">生成日志失败：{feedbackError}</p>}
          </div>
        )}
      </Modal>

      <UpdateDialog
        open={!!manualUpdate}
        release={manualUpdate}
        currentVersion={appVersion}
        onClose={() => setManualUpdate(null)}
        onSkip={skipManualUpdate}
        onUpdate={() => void openManualUpdate()}
      />
    </>
  );
}