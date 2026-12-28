// 找参考功能设置面板：首页推荐开关与快捷搜索快捷键。

import { useEffect, useState } from "react";
import { api, Group, Row, SettingsSegmented, ShortcutEditor } from "@/plugin-sdk";

export function ReferenceFinderSettings() {
  const [recommend, setRecommend] = useState(true);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    void api
      .pluginInvoke<{ recommend?: boolean }>("com.artkit.reference-finder", "search.settings", {})
      .then((s) => {
        if (alive) setRecommend(s?.recommend !== false);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, []);

  const setRecommendSetting = async (on: boolean) => {
    if (busy) return;
    setBusy(true);
    const prev = recommend;
    setRecommend(on);
    try {
      await api.pluginInvoke("com.artkit.reference-finder", "search.settings.set", { recommend: on });
    } catch {
      setRecommend(prev);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-3">
      <Group title="找参考">
        <Row title="首页推荐图片" desc="在找参考首页展示来源网站的推荐图片（当前为花瓣网公开发现流），关闭后只显示搜索框。">
          <SettingsSegmented
            value={recommend ? "on" : "off"}
            options={[
              { key: "on", label: "开启" },
              { key: "off", label: "关闭" },
            ]}
            onChange={(k) => void setRecommendSetting(k === "on")}
          />
        </Row>
      </Group>
      <Group title="快捷键">
        <div className="space-y-1 px-4 py-3">
          <div className="text-[13px] font-medium text-foreground">快捷搜索</div>
          <ShortcutEditor
            pluginId="com.artkit.reference-finder"
            action="search.popup"
            placeholder="Alt+Shift+F"
            hint="默认 Alt+Shift+F；按下后弹出精简的透明搜索窗，输入关键词回车即可搜索；清空后保存表示停用快捷键。"
          />
        </div>
      </Group>
    </div>
  );
}