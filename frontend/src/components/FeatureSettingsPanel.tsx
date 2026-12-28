// 功能设置路由面板：宿主只按功能 ID 分发到各功能自己维护的设置组件。
import { Button as HButton } from "@heroui/react";
import type { PluginInfo } from "@/types";
import { Group, Row } from "@/components/SettingsUI";
import { SETTINGS_PANELS } from "@/plugins/registry";

export function FeatureSettingsPanel({
  plugin,
  onOpenTool,
}: {
  plugin?: PluginInfo;
  onOpenTool?: (pluginId: string) => void;
} = {}) {
  if (plugin) {
    const SettingsPanel = SETTINGS_PANELS[plugin.manifest.id];
    if (SettingsPanel) {
      return <SettingsPanel onOpenTool={onOpenTool ? () => onOpenTool(plugin.manifest.id) : undefined} />;
    }
  }

  // 其他功能：这里保留一个直达入口，具体设置项在各自工具页内。
  return (
    <Group title="功能">
      <Row title={plugin?.manifest.name || "该功能"}>
        {plugin && onOpenTool && (
          <HButton size="sm" variant="secondary" onPress={() => onOpenTool(plugin.manifest.id)}>
            打开功能
          </HButton>
        )}
      </Row>
    </Group>
  );
}