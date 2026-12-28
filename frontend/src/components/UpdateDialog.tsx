import { CalendarDays, Download, Heart, Sparkles } from "lucide-react";
import { Button, Modal } from "@/components/ui";
import { formatReleaseDate, type UpdateRelease } from "@/lib/updates";

/** 新版本提示弹窗：取消 / 本版本不提醒 / 更新。 */
export function UpdateDialog({
  open,
  release,
  currentVersion,
  onClose,
  onSkip,
  onUpdate,
}: {
  open: boolean;
  release: UpdateRelease | null;
  currentVersion: string;
  onClose: () => void;
  onSkip: () => void;
  onUpdate: () => void;
}) {
  if (!release) return null;
  const date = formatReleaseDate(release.publishedAt);
  const hasInstaller = !!release.downloadUrl;
  return (
    <Modal
      open={open}
      title="发现新版本"
      width={520}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button variant="ghost" onClick={onSkip} title={`不再提示 v${release.version}，更新版本发布后会再次提醒`}>
            本版本不提醒
          </Button>
          <Button variant="primary" icon={<Download className="h-4 w-4" />} onClick={onUpdate}>
            更新
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        <div className="flex items-center gap-3 rounded-2xl border border-border/60 bg-surface-secondary/50 px-4 py-3.5">
          <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-accent-soft text-accent">
            <Sparkles className="h-5 w-5" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="text-[14px] font-semibold text-foreground">{release.title}</div>
            <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11.5px] text-muted">
              <span>
                当前 v{currentVersion} → <span className="font-medium text-accent">v{release.version}</span>
              </span>
              {date && (
                <span className="inline-flex items-center gap-1">
                  <CalendarDays className="h-3 w-3" />
                  {date}
                </span>
              )}
            </div>
          </div>
        </div>

        {release.notes ? (
          <div>
            <div className="mb-1.5 text-[12px] font-medium text-muted">更新内容</div>
            <div className="max-h-[220px] overflow-y-auto whitespace-pre-wrap break-words rounded-xl border border-border/60 bg-surface px-3.5 py-3 text-[12.5px] leading-5 text-foreground/90">
              {release.notes}
            </div>
          </div>
        ) : (
          <div className="text-[12.5px] leading-5 text-muted">
            新版本已经发布，建议下载安装包覆盖安装；你的设置与素材数据会保留。
          </div>
        )}

        <div className="flex items-start gap-2 rounded-xl bg-pink-500/8 px-3 py-2.5 text-[11.5px] leading-5 text-muted">
          <Heart className="mt-0.5 h-3.5 w-3.5 shrink-0 text-pink-500" />
          <span>
            {hasInstaller
              ? `点击「更新」将在浏览器中下载安装包${release.assetName ? `（${release.assetName}）` : ""}，下载完成后运行即可覆盖更新。`
              : "点击「更新」将打开 GitHub Releases 页面，请下载最新的 Windows 安装包运行更新。"}
          </span>
        </div>
      </div>
    </Modal>
  );
}