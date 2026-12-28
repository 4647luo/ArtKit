// 「设置 → 功能 → 性能优化」里的笔刷加速设置：与「软件适配」页共用同一套后端设置。
import { useCallback, useEffect, useState } from "react";
import { Button as HButton } from "@heroui/react";
import { api, errText } from "@/plugin-sdk";
import { Group, Row } from "@/plugin-sdk";

const PLUGIN_ID = "com.artkit.brush-boost";

type SettingsResp = {
  ok?: boolean;
  adapt?: {
    autoApply?: boolean;
    keepApplied?: boolean;
    preset?: string;
  };
  scheduler?: { mode?: string };
};

function MiniSeg({
  value,
  options,
  disabled,
  onChange,
}: {
  value: string;
  options: Array<{ key: string; label: string }>;
  disabled?: boolean;
  onChange: (key: string) => void;
}) {
  return (
    <div className="inline-flex rounded-lg border border-border bg-surface-secondary p-0.5">
      {options.map((o) => (
        <button
          key={o.key}
          type="button"
          disabled={disabled}
          onClick={() => onChange(o.key)}
          className={
            "rounded-md px-2.5 py-1 text-[11.5px] font-medium transition-all duration-150 active:scale-[0.97] disabled:opacity-45 " +
            (value === o.key ? "bg-surface text-foreground shadow-sm" : "text-muted hover:text-foreground")
          }
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

export function BrushBoostSettingsPanel({ onOpenTool }: { onOpenTool?: () => void }) {
  const [data, setData] = useState<SettingsResp | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  const load = useCallback(async () => {
    try {
      const r = await api.pluginInvoke<SettingsResp>(PLUGIN_ID, "brush.settings", {});
      setData(r ?? null);
      setError("");
    } catch (e) {
      setError(`读取设置失败：${errText(e)}`);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const patch = async (key: string, params: Record<string, unknown>) => {
    if (busy) return;
    setBusy(key);
    setError("");
    setNotice("");
    try {
      const r = await api.pluginInvoke<SettingsResp>(PLUGIN_ID, "brush.settings.set", params);
      setData(r ?? null);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(null);
    }
  };

  const applyPresetNow = async () => {
    if (busy) return;
    setBusy("applyPreset");
    setError("");
    setNotice("");
    try {
      const r = await api.pluginInvoke<{ ok?: boolean; message?: string }>(PLUGIN_ID, "brush.adapt.applyPreset", {});
      setNotice(r?.message || "已套用当前推荐档位。");
      await load();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(null);
    }
  };

  const preset = data?.adapt?.preset ?? "balanced";
  const autoApply = data?.adapt?.autoApply ?? true;
  const keepApplied = data?.adapt?.keepApplied ?? true;
  const schedulerMode = data?.scheduler?.mode ?? "monitor";

  return (
    <div className="space-y-3">
      <Group title="笔刷加速（CSP / 优动漫）">
        <Row title="推荐档位" desc="测试阶段，有概率出现 bug，不建议安装。">
          <MiniSeg
            value={preset}
            disabled={!!busy}
            options={[
              { key: "balanced", label: "均衡" },
              { key: "performance", label: "性能优先" },
              { key: "conservative", label: "兼容保守" },
            ]}
            onChange={(k) => void patch("preset", { adaptPreset: k })}
          />
        </Row>
        <Row title="立即套用当前档位" desc="按当前档位适配正在运行的 CSP / 优动漫。">
          <HButton size="sm" variant="secondary" isDisabled={!!busy} onPress={() => void applyPresetNow()}>
            {busy === "applyPreset" ? "正在套用…" : "立即套用"}
          </HButton>
        </Row>
        {notice && <div className="px-4 pb-2 text-[11.5px] leading-5 text-success">{notice}</div>}
        <Row title="启动时自动套用" desc="软件启动约 1 秒内自动套用已记住的档位。">
          <MiniSeg
            value={autoApply ? "on" : "off"}
            disabled={!!busy}
            options={[
              { key: "on", label: "开启" },
              { key: "off", label: "关闭" },
            ]}
            onChange={(k) => void patch("autoApply", { adaptAutoApply: k === "on" })}
          />
        </Row>
        <Row title="持续保持适配" desc="优先级或核心数被改回默认时自动重新套用。">
          <MiniSeg
            value={keepApplied ? "on" : "off"}
            disabled={!!busy}
            options={[
              { key: "on", label: "开启" },
              { key: "off", label: "关闭" },
            ]}
            onChange={(k) => void patch("keepApplied", { adaptKeepApplied: k === "on" })}
          />
        </Row>
        {error && <div className="px-4 pb-3 text-[11.5px] leading-5 text-danger">{error}</div>}
      </Group>

      <Group title="后台资源调度">
        <Row title="调度模式" desc="自动模式在高负载时临时提升前台的 CSP / 优动漫并降低 ArtKit 后台占用，负载回落后自动恢复。">
          <MiniSeg
            value={schedulerMode}
            disabled={!!busy}
            options={[
              { key: "monitor", label: "监控" },
              { key: "auto", label: "自动" },
              { key: "manual", label: "手动" },
            ]}
            onChange={(k) => void patch("scheduler", { schedulerMode: k })}
          />
        </Row>
      </Group>

      {onOpenTool && (
        <Group title="软件适配">
          <Row title="CPU 单核 / 多核、GPU 与恢复" desc="单独调整 CPU 优先级、核心数、GPU 偏好与恢复默认。">
            <HButton size="sm" variant="secondary" onPress={onOpenTool}>
              打开软件适配页
            </HButton>
          </Row>
        </Group>
      )}
    </div>
  );
}