//! Tiny file logger: `[2026-12-21 10:30:00.123] [INFO ] target: message`.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use log::{Level, LevelFilter, Log, Metadata, Record};

/// 逐行刷新：日志写入频率低，立即刷盘可保证异常退出/反馈日志包含本次运行的完整记录。
const FLUSH_EVERY_LINES: u32 = 1;

struct FileLogger {
    state: Mutex<LoggerState>,
}

struct LoggerState {
    writer: Option<BufWriter<File>>,
    path: PathBuf,
    written: u64,
    max_bytes: u64,
    pending_lines: u32,
}

impl FileLogger {
    fn rotate_if_needed(state: &mut LoggerState) {
        if state.written <= state.max_bytes {
            return;
        }
        if let Some(mut w) = state.writer.take() {
            let _ = w.flush();
        }
        let backup = state.path.with_extension("log.1");
        let _ = std::fs::remove_file(&backup);
        let _ = std::fs::rename(&state.path, &backup);
        state.writer = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&state.path)
            .ok()
            .map(BufWriter::new);
        state.written = 0;
        state.pending_lines = 0;
    }
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!(
            "[{}] [{:<5}] {}: {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            record.level().as_str(),
            record.target(),
            record.args()
        );
        // Also mirror warnings/errors to stderr for terminal runs.
        if record.level() <= Level::Warn {
            eprint!("{line}");
        }
        if let Ok(mut state) = self.state.lock() {
            if state.writer.is_none() {
                state.writer = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&state.path)
                    .ok()
                    .map(BufWriter::new);
            }
            if let Some(writer) = state.writer.as_mut() {
                let _ = writer.write_all(line.as_bytes());
            }
            state.written += line.len() as u64;
            state.pending_lines += 1;
            let urgent = record.level() <= Level::Warn;
            if urgent || state.pending_lines >= FLUSH_EVERY_LINES {
                if let Some(writer) = state.writer.as_mut() {
                    let _ = writer.flush();
                }
                state.pending_lines = 0;
            }
            Self::rotate_if_needed(&mut state);
        }
    }

    fn flush(&self) {
        if let Ok(mut state) = self.state.lock() {
            if let Some(writer) = state.writer.as_mut() {
                let _ = writer.flush();
                state.pending_lines = 0;
            }
        }
    }
}

static LOGGER: OnceLock<&'static FileLogger> = OnceLock::new();

/// Installs the global logger writing into `log_dir/artkit.log` (max 2 MB, one backup).
pub fn init(log_dir: &PathBuf) -> std::io::Result<()> {
    if LOGGER.get().is_some() {
        return Ok(());
    }
    std::fs::create_dir_all(log_dir)?;
    let path = log_dir.join("artkit.log");
    let written = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let writer = OpenOptions::new().create(true).append(true).open(&path).ok().map(BufWriter::new);
    let logger: &'static FileLogger = Box::leak(Box::new(FileLogger {
        state: Mutex::new(LoggerState { writer, path, written, max_bytes: 2 * 1024 * 1024, pending_lines: 0 }),
    }));
    let _ = LOGGER.set(logger);
    let _ = log::set_logger(logger);
    log::set_max_level(LevelFilter::Info);
    Ok(())
}

/// Flushes log file on shutdown.
pub fn shutdown() {
    if let Some(logger) = LOGGER.get() {
        logger.flush();
    }
}

/// 去除文本中的个人隐私：Windows/macOS/Linux 用户目录名、邮箱地址。
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        out.push_str(&redact_line(line));
    }
    out
}

fn redact_line(line: &str) -> String {
    let mut s = redact_user_paths(line);
    s = redact_emails(&s);
    s
}

/// 把 `C:\Users\<name>\...`、`C:/Users/<name>/...`、`/Users/<name>/...`、`/home/<name>/...`
/// 中的用户名替换为 `<用户>`。只保留根目录与后续路径，足够定位问题但不暴露用户名。
fn redact_user_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    'outer: loop {
        // (起点, 前缀+`Users` 长度, 用户名分隔符)
        let mut best: Option<(usize, usize, char)> = None;
        // JSON 多层转义会出现 2/4/6/8 个连续反斜杠（如 `C:\\\\Users\\\\name`），逐种匹配。
        for run in 1..=4usize {
            let sep_run = "\\".repeat(run);
            let needle = format!("{sep_run}Users{sep_run}");
            if let Some(pos) = rest.find(&needle) {
                // `C:\Users\` 只匹配大写 Users。
                if best.map(|(p, _, _)| pos < p).unwrap_or(true) {
                    best = Some((pos, pos + needle.len(), '\\'));
                }
            }
        }
        for needle in ["/Users/", "/home/"] {
            if let Some(pos) = rest.find(needle) {
                if best.map(|(p, _, _)| pos < p).unwrap_or(true) {
                    best = Some((pos, pos + needle.len(), '/'));
                }
            }
        }
        let Some((_, after_prefix, sep)) = best else {
            out.push_str(rest);
            break 'outer;
        };
        out.push_str(&rest[..after_prefix]);
        let tail = &rest[after_prefix..];
        let end = tail
            .char_indices()
            .find(|(_, c)| *c == sep || *c == '"' || *c == '\'' || c.is_whitespace() || *c == ',' || *c == ';' || *c == ')' || *c == ']')
            .map(|(i, _)| i)
            .unwrap_or(tail.len());
        if end == 0 {
            rest = tail;
            continue;
        }
        out.push_str("<用户>");
        rest = &tail[end..];
    }
    out
}

/// 把形如 `name@example.com` 的邮箱替换为 `<邮箱>`；保留不完整或非邮箱的 token。
fn redact_emails(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut String| {
        if !token.is_empty() {
            if is_email(token) {
                out.push_str("<邮箱>");
            } else {
                out.push_str(token);
            }
            token.clear();
        }
    };
    for ch in input.chars() {
        if ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ';' | '(' | ')' | '<' | '>' | '[' | ']' | '{' | '}') {
            flush(&mut token, &mut out);
            out.push(ch);
        } else {
            token.push(ch);
        }
    }
    flush(&mut token, &mut out);
    out
}

fn is_email(token: &str) -> bool {
    let t = token.trim_matches(|c: char| matches!(c, '.' | ':' | '，' | '。'));
    let Some((local, domain)) = t.split_once('@') else { return false };
    if local.is_empty() || domain.is_empty() || !domain.contains('.') || local.len() > 64 || domain.len() > 253 {
        return false;
    }
    !domain.contains('@')
}

fn tail_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return lines.join("\n");
    }
    lines[lines.len() - max_lines..].join("\n")
}

/// 生成一份可直接作为邮件附件的问题反馈日志（仅含版本、功能状态、连接/传输错误等诊断信息）。
/// 自动去除用户目录名、邮箱等隐私；返回生成的文件绝对路径。保留最近 5 份，旧文件自动清理。
pub fn prepare_feedback_bundle(log_dir: &std::path::Path, extra: &str, app_version: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(log_dir)?;
    shutdown();
    let now = chrono::Local::now();
    let path = log_dir.join(format!("feedback-{}.log", now.format("%Y%m%d-%H%M%S")));
    let log_path = log_dir.join("artkit.log");
    let raw_log = std::fs::read_to_string(&log_path).unwrap_or_default();
    let log_tail = tail_lines(&raw_log, 1600);
    let safe_extra: String = redact(extra).chars().take(60_000).collect();
    let mut body = String::new();
    body.push_str("铜锣烧工具箱（ArtKit）问题反馈日志\n");
    body.push_str(&format!("生成时间：{}\n", now.format("%Y-%m-%d %H:%M:%S")));
    body.push_str(&format!("程序版本：{}\n", app_version));
    body.push_str(&format!("系统：{} / {}\n", std::env::consts::OS, std::env::consts::ARCH));
    body.push_str("隐私说明：仅包含版本、功能连接状态、颜色传输错误与运行日志；已自动去除用户名、邮箱等个人隐私信息。\n");
    body.push_str("\n========== 功能诊断（取色器 / 绘画软件状态）==========\n");
    if safe_extra.trim().is_empty() {
        body.push_str("（无附加诊断）\n");
    } else {
        body.push_str(safe_extra.trim_end());
        body.push('\n');
    }
    body.push_str("\n========== 运行日志（artkit.log 最近 1600 行，已脱敏）==========\n");
    if log_tail.trim().is_empty() {
        body.push_str("（日志为空）\n");
    } else {
        body.push_str(&redact(&log_tail));
        body.push('\n');
    }
    std::fs::write(&path, body)?;
    // 只保留最近 5 份反馈日志，避免占空间。
    if let Ok(rd) = std::fs::read_dir(log_dir) {
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("feedback-") && n.ends_with(".log"))
                    .unwrap_or(false)
            })
            .collect();
        files.sort();
        if files.len() > 5 {
            for p in &files[..files.len() - 5] {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_hides_user_paths_and_emails() {
        let raw = r#"打开失败 C:\Users\TestUser\AppData\Roaming\artkit\config.json 联系 someone@example.com"#;
        let out = redact(raw);
        assert!(!out.contains("TestUser"), "user name leaked: {out}");
        assert!(!out.contains("someone@example.com"), "email leaked: {out}");
        assert!(out.contains(r"C:\Users\<用户>\AppData\Roaming\artkit\config.json"));
        assert!(out.contains("<邮箱>"));
        // JSON 字符串里的双反斜杠路径同样必须脱敏
        let json = r#"{"path":"C:\\Users\\TestUser\\AppData\\Roaming\\artkit"}"#;
        let out_json = redact(json);
        assert!(!out_json.contains("TestUser"), "json user name leaked: {out_json}");
        assert!(out_json.contains(r"C:\\Users\\<用户>\\AppData"));
        // 不含路径/邮箱的普通诊断信息保持原样
        let plain = "color-picker v0.2.8 lane[photoshop] confirm_failed: busy";
        assert_eq!(redact(plain), plain);
    }

    #[test]
    fn feedback_bundle_writes_sanitized_tail() {
        let dir = std::env::temp_dir().join(format!("artkit-feedback-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("artkit.log"), "ok line\nfail C:\\Users\\TestUser\\x email a@b.com\n").unwrap();
        let p = prepare_feedback_bundle(&dir, "extra C:/Users/TestUser/y mail c@d.org", "0.2.8").unwrap();
        let body = std::fs::read_to_string(&p).unwrap();
        assert!(body.contains("程序版本：0.2.8"));
        assert!(body.contains("<用户>"));
        assert!(body.contains("<邮箱>"));
        assert!(!body.contains("TestUser"));
        assert!(!body.contains("a@b.com"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}