// 素材库功能设置面板：保存位置选择、快捷键说明与打开功能入口。

import { useCallback, useEffect, useState } from "react";
import { ActionButton, api, Group, Row, ShortcutRows } from "@/plugin-sdk";

export function AssetLibrarySettings({ onOpenTool }: { onOpenTool?: () => void }) {
  const [info, setInfo] = useState<{ root?: string; configured?: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState("");

  const load = useCallback(async () => {
    try {
      const r = await api.pluginInvoke<{ root?: string; configured?: boolean }>("com.artkit.asset-library", "library.storage", {});
      setInfo(r ?? null);
    } catch {
      setInfo(null);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const chooseRoot = async () => {
    if (busy) return;
    setBusy(true);
    setMsg("");
    try {
      const dir = await api.dialogOpenFolder("选择素材库保存图片的位置");
      if (!dir) return;
      const r = await api.pluginInvoke<{ root?: string; configured?: boolean }>("com.artkit.asset-library", "library.setStorageRoot", { root: dir });
      setInfo(r ?? null);
      setMsg("保存位置已更新。");
    } catch (e) {
      setMsg(`设置失败：${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-3">
      <Group title="素材库">
        <Row title="保存位置" desc={msg || (info?.configured ? info.root || "" : "尚未选择素材保存文件夹。")}>
          <div className="flex items-center gap-2">
            <ActionButton size="sm" variant="secondary" isDisabled={busy} onPress={() => void chooseRoot()}>
              {busy ? "选择中…" : "更改位置"}
            </ActionButton>
            {onOpenTool && (
              <ActionButton size="sm" variant="ghost" onPress={onOpenTool}>
                打开功能
              </ActionButton>
            )}
          </div>
        </Row>
      </Group>
      <Group title="快捷键">
        <ShortcutRows
          rows={[
            { label: "关闭弹窗 / 取消", keys: ["Esc"] },
            { label: "确认标签输入", keys: ["Enter"] },
            { label: "导入图片", keys: ["拖拽到窗口"] },
          ]}
        />
      </Group>
    </div>
  );
}