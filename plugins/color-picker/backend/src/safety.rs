//! 取色器崩溃保护（熔断）：
//! - 对每个绘画软件单独统计实际写入失败；连续失败达到阈值后暂时停止向该软件写入，
//!   避免在软件假死、未响应、权限变化或内存结构不匹配时反复点击/写内存导致崩溃；
//! - 冷却时间从 20 秒开始指数退避，最长 120 秒；冷却结束后自动半开放行一次，
//!   成功立即恢复，失败则继续延长冷却；
//! - 连接类错误（软件没开、未配对、通道忙、旧预览被覆盖等）不计入失败，不会误触发保护；
//! - 可在设置中通过 RPC 手动重置某个软件或全部保护状态。
//! - 保护只影响“写入”，读取/状态查询保持可用，方便 UI 显示真实连接状态。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const FAILURE_THRESHOLD: u32 = 3;
const BASE_COOLDOWN_MS: u64 = 20_000;
const MAX_COOLDOWN_MS: u64 = 120_000;
/// 首次非连接类失败后的短暂保护性退避：避免在软件结构变化/忙时按 60Hz 连写三次。
const FIRST_FAILURE_BACKOFF_MS: u64 = 700;
/// 绘画软件连续两次回报“未响应 / 超时”后暂停写入（即使这类错误不触发硬熔断）。
const HANG_SOFT_BASE_MS: u64 = 4_000;
const HANG_SOFT_MAX_MS: u64 = 20_000;
/// 连续收到 8 次连接/超时类可忽略错误（2 秒内）时短暂让出 1.5 秒，避免高频空转。
const IGNORED_STREAK_LIMIT: u32 = 8;
const IGNORED_SOFT_PAUSE_MS: u64 = 1_500;

#[derive(Default, Clone)]
struct Entry {
    failures: u32,
    open_until: Option<Instant>,
    cooldown_ms: u64,
    /// 单次非致命失败后的短暂退避截止时间。
    backoff_until: Option<Instant>,
    /// 软件无响应/持续超时时的软暂停截止时间（不计入硬熔断 trips）。
    soft_until: Option<Instant>,
    hang_streak: u32,
    ignored_streak: u32,
    last_ignored_at: Option<Instant>,
    total_writes: u64,
    total_failures: u64,
    trips: u64,
    last_error: String,
    last_failure_at_ms: u64,
}

#[derive(Default)]
pub struct SafetyGuard {
    entries: Mutex<HashMap<String, Entry>>,
}

fn display_name(id: &str) -> &'static str {
    match id {
        "photoshop" => "Photoshop",
        "csp" => "CSP",
        "udm" => "优动漫 PAINT",
        "sai2" => "SAI2",
        "krita" => "Krita",
        "hsjpro" => "画世界 Pro",
        _ => "该软件",
    }
}

/// 连接/排队类错误不是软件结构异常，不能触发熔断；只有实际适配器写入失败才计数。
fn is_ignorable_error(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    const NEEDLES: &[&str] = &[
        "通道忙",
        "通道 ",
        "busy",
        "未连接",
        "未配对",
        "未检测到",
        "未找到正在运行",
        "尚未安装",
        "等待心跳",
        "未响应",
        "不存在",
        "已退出",
        "superseded",
        "已被更新",
        "已被更新",
        "not paired",
        "not connected",
        "没有可写入",
        "不支持该预览",
        "__use_full__",
        "timeout",
        "超时",
        // CSP Companion 在繁忙时可能错过一次响应窗口，命令已送达但未拿到回读；
        // 这类单次未确认按可忽略错误处理，避免直接触发保护性暂停造成后续写入连锁失败。
        "未收到命令响应",
        "未返回颜色状态",
    ];
    NEEDLES.iter().any(|n| m.contains(&n.to_ascii_lowercase()))
}

pub fn global() -> &'static SafetyGuard {
    static G: OnceLock<SafetyGuard> = OnceLock::new();
    G.get_or_init(SafetyGuard::default)
}

fn soft_pause_ms(streak: u32) -> u64 {
    let exp = streak.saturating_sub(1).min(3);
    HANG_SOFT_BASE_MS.saturating_mul(1u64 << exp).min(HANG_SOFT_MAX_MS)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl SafetyGuard {
    /// 写入前检查。返回 Err 时调用方必须放弃本次写入并把原因如实返回给前端。
    pub fn allow(&self, id: &str) -> Result<(), String> {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(id.to_string()).or_default();
        let now = Instant::now();
        if let Some(until) = entry.open_until {
            if now < until {
                let remain = until.duration_since(now).as_millis() as u64;
                return Err(format!(
                    "已为 {} 开启崩溃保护：连续写入失败后暂停写入，约 {:.1} 秒后自动重试（可在功能设置中重置保护）",
                    display_name(id),
                    remain as f64 / 1000.0
                ));
            }
            // 冷却结束：保留 open_until 不清空，等本次半开写入的结果决定恢复或继续退避。
        }
        if let Some(until) = entry.soft_until {
            if now < until {
                let remain = until.duration_since(now).as_millis() as u64;
                return Err(format!(
                    "已为 {} 开启保护性暂停：软件暂时无响应或连续超时，约 {:.1} 秒后自动重试（可在功能设置中重置保护）",
                    display_name(id),
                    remain as f64 / 1000.0
                ));
            }
            entry.soft_until = None;
        }
        if let Some(until) = entry.backoff_until {
            if now < until {
                let remain = until.duration_since(now).as_millis() as u64;
                return Err(format!(
                    "{} 写入失败后短暂退避，约 {:.1} 秒后自动重试以避免连续写入拖慢软件",
                    display_name(id),
                    remain as f64 / 1000.0
                ));
            }
            entry.backoff_until = None;
        }
        Ok(())
    }

    pub fn record_success(&self, id: &str) {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(id.to_string()).or_default();
        entry.total_writes += 1;
        entry.failures = 0;
        entry.open_until = None;
        entry.cooldown_ms = 0;
        entry.backoff_until = None;
        entry.soft_until = None;
        entry.hang_streak = 0;
        entry.ignored_streak = 0;
        entry.last_ignored_at = None;
    }

    pub fn record_failure(&self, id: &str, err: &str) {
        let low = err.to_ascii_lowercase();
        // 仅当错误明确表示目标进程未响应时才按“软件卡死”软暂停；普通超时说明文字
        // （例如“可能正在启动/被模态框阻塞或无响应”）不能算作进程已卡死。
        let hang_error = low.contains("未响应")
            || low.contains("not responding")
            || low.contains("hung");
        let ignorable = is_ignorable_error(err);
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(id.to_string()).or_default();
        let now = Instant::now();
        entry.total_failures += 1;
        entry.last_error = err.chars().take(240).collect();
        entry.last_failure_at_ms = now_ms();

        if hang_error {
            // 软件无响应：不当作结构损坏做 20s 硬熔断，但连续出现必须暂停写入，防止继续塞消息。
            entry.hang_streak += 1;
            entry.soft_until = Some(now + Duration::from_millis(soft_pause_ms(entry.hang_streak)));
            eprintln!(
                "[color-picker] safety: {} 暂时无响应（第 {} 次），已软暂停写入 {:.1}s；最近错误：{}",
                display_name(id),
                entry.hang_streak,
                soft_pause_ms(entry.hang_streak) as f64 / 1000.0,
                entry.last_error
            );
            return;
        }
        if ignorable {
            // 连接/通道忙/单次超时：不触发硬熔断；但 2 秒内连续堆到 8 次说明对端可能卡住，短暂让出。
            let recent = entry
                .last_ignored_at
                .map(|t| now.duration_since(t) <= Duration::from_secs(2))
                .unwrap_or(false);
            entry.ignored_streak = if recent { entry.ignored_streak.saturating_add(1) } else { 1 };
            entry.last_ignored_at = Some(now);
            if entry.ignored_streak >= IGNORED_STREAK_LIMIT {
                entry.ignored_streak = 0;
                entry.soft_until = Some(now + Duration::from_millis(IGNORED_SOFT_PAUSE_MS));
            }
            return;
        }

        // 结构/写入类真实失败。
        entry.ignored_streak = 0;
        entry.failures += 1;
        // 半开状态（冷却已过期但 open_until 还保留）写入失败直接再次熔断。
        let half_open_failed = entry.open_until.is_some();
        if entry.failures >= FAILURE_THRESHOLD || half_open_failed {
            let next = if entry.cooldown_ms == 0 {
                BASE_COOLDOWN_MS
            } else {
                entry.cooldown_ms.saturating_mul(2).min(MAX_COOLDOWN_MS)
            };
            entry.cooldown_ms = next;
            entry.open_until = Some(now + Duration::from_millis(next));
            entry.backoff_until = None;
            entry.soft_until = None;
            entry.trips += 1;
            entry.failures = 0;
            eprintln!(
                "[color-picker] safety: {} 连续写入失败，已暂停写入 {:.0}s 以保护绘画软件；最近错误：{}",
                display_name(id),
                next as f64 / 1000.0,
                entry.last_error
            );
        } else {
            // 第一次/第二次失败先短暂退避，绝不按预览频率连续重试写坏的内存页。
            let backoff = FIRST_FAILURE_BACKOFF_MS.saturating_mul(entry.failures as u64);
            entry.backoff_until = Some(now + Duration::from_millis(backoff));
        }
    }

    /// 是否处于保护期（只读，不改状态）。
    pub fn is_open(&self, id: &str) -> bool {
        let map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        map.get(id)
            .map(|e| {
                e.open_until.map(|u| now < u).unwrap_or(false)
                    || e.soft_until.map(|u| now < u).unwrap_or(false)
                    || e.backoff_until.map(|u| now < u).unwrap_or(false)
            })
            .unwrap_or(false)
    }

    pub fn reset(&self, id: Option<&str>) -> Value {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        match id {
            Some(id) if !id.is_empty() => {
                map.remove(id);
            }
            _ => map.clear(),
        }
        drop(map);
        self.status_json()
    }

    pub fn status_json(&self) -> Value {
        let map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<Value> = Vec::new();
        for id in ["photoshop", "csp", "udm", "sai2", "krita", "hsjpro"] {
            let e = map.get(id).cloned().unwrap_or_default();
            let now = Instant::now();
            let remain_until = |u: Option<Instant>| u.map(|x| x.saturating_duration_since(now).as_millis() as u64).unwrap_or(0);
            let hard_ms = remain_until(e.open_until);
            let soft_ms = remain_until(e.soft_until);
            let backoff_ms = remain_until(e.backoff_until);
            let remaining_ms = hard_ms.max(soft_ms).max(backoff_ms);
            list.push(json!({
                "id": id,
                "name": display_name(id),
                "protected": remaining_ms > 0,
                "remainingMs": remaining_ms,
                "cooldownMs": e.cooldown_ms,
                "hardProtected": hard_ms > 0,
                "softProtected": soft_ms > 0,
                "backoffMs": backoff_ms,
                "consecutiveFailures": e.failures,
                "hangStreak": e.hang_streak,
                "failures": e.total_failures,
                "writes": e.total_writes,
                "trips": e.trips,
                "lastError": e.last_error,
                "lastFailureAt": e.last_failure_at_ms,
            }));
        }
        json!({ "ok": true, "enabled": true, "threshold": FAILURE_THRESHOLD, "adapters": list })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_connection_errors_and_trips_after_threshold() {
        let g = SafetyGuard::default();
        g.record_failure("sai2", "SAI2 未连接");
        g.record_failure("sai2", "写入通道忙");
        assert!(g.allow("sai2").is_ok());
        assert!(!g.status_json()["adapters"][3]["protected"].as_bool().unwrap());
        for _ in 0..FAILURE_THRESHOLD {
            g.record_failure("sai2", "写入内存校验失败");
        }
        assert!(g.allow("sai2").is_err());
        let st = g.status_json();
        let row = st["adapters"].as_array().unwrap().iter().find(|x| x["id"] == "sai2").unwrap();
        assert_eq!(row["protected"], true);
        assert!(row["remainingMs"].as_u64().unwrap() > 0);
    }

    #[test]
    fn first_structural_failure_backs_off_before_tripping() {
        let g = SafetyGuard::default();
        g.record_failure("udm", "写入颜色槽字段失败");
        assert!(g.allow("udm").is_err(), "first failure should trigger a short protective backoff");
        let st = g.status_json();
        let row = st["adapters"].as_array().unwrap().iter().find(|x| x["id"] == "udm").unwrap();
        assert_eq!(row["trips"], 0);
        assert!(row["backoffMs"].as_u64().unwrap() > 0);
        g.reset(Some("udm"));
        assert!(g.allow("udm").is_ok());
    }

    #[test]
    fn unresponsive_software_soft_pauses_without_hard_trip() {
        let g = SafetyGuard::default();
        g.record_failure("csp", "CSP 未响应");
        assert!(g.allow("csp").is_err(), "unresponsive software must pause writes immediately");
        let st = g.status_json();
        let row = st["adapters"].as_array().unwrap().iter().find(|x| x["id"] == "csp").unwrap();
        assert_eq!(row["protected"], true);
        assert_eq!(row["softProtected"], true);
        assert_eq!(row["trips"], 0);
        assert!(row["remainingMs"].as_u64().unwrap() >= 3500);
        g.record_success("csp");
        assert!(g.allow("csp").is_ok());
    }

    #[test]
    fn reset_clears_protection() {
        let g = SafetyGuard::default();
        for _ in 0..FAILURE_THRESHOLD {
            g.record_failure("udm", "写色失败");
        }
        assert!(g.allow("udm").is_err());
        g.reset(Some("udm"));
        assert!(g.allow("udm").is_ok());
    }
}