import { PackageX, Play, PowerOff } from "lucide-react";
import { useApp } from "@/hooks/useApp";
import { api, errText } from "@/lib/api";
import { Button, Card, PageHeader } from "@/components/ui";
import { PluginIcon } from "@/components/PluginIcon";
import { TOOL_VIEWS } from "@/plugins/registry";

/** Generic gate shown when the feature that owns a page is uninstalled or disabled. */
export function PluginGate({ pluginId, title, subtitle }: { pluginId: string; title?: string; subtitle?: string }) {
  const { plugins, navigate, toast, reloadPlugins } = useApp();
  const plugin = plugins.find((p) => p.manifest.id === pluginId);
  const fallback = TOOL_VIEWS[pluginId];
  const installed = !!plugin?.installed;
  const name = plugin?.manifest.name ?? fallback?.label ?? "该功能";

  const enable = async () => {
    if (!plugin) return;
    try {
      await api.enablePlugin(plugin.manifest.id);
      toast("success", `已启用「${plugin.manifest.name}」功能`);
      await reloadPlugins();
    } catch (e) {
      toast("error", errText(e));
    }
  };

  return (
    <div className="ak-fade-in">
      <PageHeader title={title ?? name} subtitle={subtitle ?? "铜锣烧工具箱的具体工具以独立功能提供，安装后即可使用。"} />
      <Card className="mx-auto mt-6 max-w-xl text-center">
        <div className="mx-auto flex h-14 w-14 items-center justify-center rounded-2xl bg-surface3 text-muted">
          {plugin && installed ? (
            <PowerOff className="h-6 w-6" />
          ) : plugin ? (
            <PluginIcon name={plugin.manifest.icon} className="h-6 w-6" />
          ) : (
            <PackageX className="h-6 w-6" />
          )}
        </div>
        <h2 className="mt-4 text-[17px] font-semibold text-fg">
          {!plugin ? "未找到对应功能" : installed ? `「${name}」功能当前已禁用` : `「${name}」功能未安装`}
        </h2>
        <p className="mx-auto mt-1.5 max-w-md text-[13px] leading-6 text-muted">
          {!plugin
            ? "该页面对应的功能不在当前安装中。请重新运行 铜锣烧工具箱安装程序，勾选需要的功能后再次安装。"
            : installed
              ? "功能被禁用后，其窗口、快捷键与后台进程都会停止，但配置与用户数据会保留。启用后即可继续使用。"
              : `该功能当前未安装或已被卸载。请重新运行 铜锣烧工具箱安装程序并勾选「${name}」完成安装；原有用户数据会保留。`}
        </p>
        <div className="mt-5 flex justify-center gap-2">
          {installed && plugin ? (
            <>
              <Button variant="primary" icon={<Play className="h-4 w-4" />} onClick={() => void enable()}>
                启用功能
              </Button>
              <Button variant="secondary" onClick={() => navigate("home", { focus: plugin.manifest.id })}>
                返回首页管理
              </Button>
            </>
          ) : (
            <Button variant="primary" onClick={() => navigate("home")}>
              返回首页
            </Button>
          )}
        </div>
      </Card>
    </div>
  );
}