// 参考画布功能设置面板：当前画布概况、快捷键说明与打开功能入口。

import { useEffect, useState } from "react";
import { ActionButton, api, Group, Row, ShortcutRows } from "@/plugin-sdk";

export function ReferenceBoardSettings({ onOpenTool }: { onOpenTool?: () => void }) {
  const [meta, setMeta] = useState<{ boardName?: string; items?: unknown[]; opacity?: number; alwaysOnTop?: boolean } | null>(null);

  useEffect(() => {
    let alive = true;
    void api
      .pluginInvoke<{ boardName?: string; items?: unknown[]; opacity?: number; alwaysOnTop?: boolean }>("com.artkit.reference-board", "board.getMeta", {})
      .then((m) => {
        if (alive) setMeta(m ?? null);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, []);

  return (
    <div className="space-y-3">
      <Group title="参考画布">
        <Row title="当前画布" desc="布局与图片自动保存，切换或新建画布前也会先保存。">
          <span className="text-[12px] text-muted">
            {meta ? `${meta.boardName || "默认画布"} · ${meta.items?.length ?? 0} 张参考图` : "读取中…"}
          </span>
        </Row>
        <Row title="当前设置" desc="透明度和浮窗置顶可在参考画布工具栏调整。">
          <span className="text-[12px] text-muted">
            {meta ? `透明度 ${Math.round((meta.opacity ?? 1) * 100)}% · ${meta.alwaysOnTop ? "浮窗置顶" : "不置顶"}` : "—"}
          </span>
        </Row>
      </Group>
      <Group title="快捷键">
        <ShortcutRows
          rows={[
            { label: "粘贴剪贴板图片", keys: ["Ctrl", "V"] },
            { label: "删除选中的图片", keys: ["Delete"] },
            { label: "取消选中", keys: ["Esc"] },
            { label: "缩放图片 / 画布", keys: ["滚轮"] },
            { label: "平移画布", keys: ["拖拽空白"] },
          ]}
        />
      </Group>
      {onOpenTool && (
        <Group title="操作">
          <Row title="参考画布">
            <ActionButton size="sm" variant="secondary" onPress={onOpenTool}>
              打开功能
            </ActionButton>
          </Row>
        </Group>
      )}
    </div>
  );
}