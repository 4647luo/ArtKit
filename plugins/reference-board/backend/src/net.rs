//! 参考画布从在线来源下载原图时的 HTTP 工具（与找参考插件使用相同的系统代理 / Referer 规则）。

use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

use crate::board::{sniff, MAX_IMAGE_BYTES};

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn normalize_source(source: &str) -> String {
    if source.starts_with("custom") {
        "custom".to_string()
    } else {
        source.to_string()
    }
}

fn is_known_source(src: &str) -> bool {
    matches!(src, "huaban" | "pinterest" | "pixiv" | "custom" | "generic")
}

fn referer_for(url: &str, source: &str) -> Option<String> {
    match source {
        "huaban" => Some("https://huaban.com/".to_string()),
        "pinterest" => Some("https://www.pinterest.com/".to_string()),
        "pixiv" => Some("https://www.pixiv.net/".to_string()),
        "custom" => {
            let u = url.trim();
            let scheme_end = u.find("://")?;
            let scheme = &u[..scheme_end];
            let after = &u[scheme_end + 3..];
            let host_end = after.find('/').unwrap_or(after.len());
            if host_end == 0 {
                None
            } else {
                Some(format!("{scheme}://{}/", &after[..host_end]))
            }
        }
        _ => None,
    }
}

fn status_message(code: u16) -> String {
    match code {
        403 => "被目标网站拒绝（HTTP 403），可能需要登录或稍后重试".to_string(),
        404 => "接口不存在（HTTP 404），目标网站可能已调整".to_string(),
        429 => "请求过于频繁（HTTP 429），请稍后再试".to_string(),
        500..=599 => format!("目标网站暂时不可用（HTTP {code}）"),
        other => format!("请求失败（HTTP {other}）"),
    }
}

fn system_proxy() -> Option<ureq::Proxy> {
    static DETECTED: OnceLock<Option<String>> = OnceLock::new();
    let raw = DETECTED.get_or_init(detect_proxy_url);
    raw.as_ref().and_then(|url| ureq::Proxy::new(url).ok())
}

fn detect_proxy_url() -> Option<String> {
    for key in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"] {
        if let Ok(v) = std::env::var(key) {
            if let Some(url) = normalize_proxy(&v) {
                return Some(url);
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        return windows_system_proxy();
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

fn normalize_proxy(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("socks") {
        return None;
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(t.to_string())
    } else {
        Some(format!("http://{t}"))
    }
}

#[cfg(target_os = "windows")]
fn windows_system_proxy() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    let out = std::process::Command::new("reg")
        .args(["query", KEY])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut enabled = false;
    let mut server: Option<String> = None;
    for line in text.lines() {
        let toks: Vec<&str> = line.split_whitespace().collect();
        if toks.len() < 3 {
            continue;
        }
        if toks[0] == "ProxyEnable" {
            let v = toks[2];
            enabled = match v.strip_prefix("0x") {
                Some(hex) => u32::from_str_radix(hex, 16).unwrap_or(0) != 0,
                None => v != "0",
            };
        } else if toks[0] == "ProxyServer" {
            if let Some(pos) = line.find("REG_SZ") {
                server = Some(line[pos + "REG_SZ".len()..].trim().to_string());
            }
        }
    }
    if !enabled {
        return None;
    }
    let s = server?;
    let pick = if s.contains('=') {
        let mut http: Option<String> = None;
        let mut https: Option<String> = None;
        for part in s.split(';') {
            if let Some((scheme, addr)) = part.split_once('=') {
                let sc = scheme.trim().to_ascii_lowercase();
                if sc == "https" {
                    https = Some(addr.trim().to_string());
                } else if sc == "http" && http.is_none() {
                    http = Some(addr.trim().to_string());
                }
            }
        }
        https.or(http)?
    } else {
        s.split(';').next()?.trim().to_string()
    };
    normalize_proxy(&pick)
}

fn agent(timeout_secs: u64) -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(timeout_secs))
        .timeout_write(Duration::from_secs(10))
        .user_agent(UA);
    if let Some(proxy) = system_proxy() {
        builder = builder.proxy(proxy);
    }
    builder.build()
}

fn fetch_image(agent: &ureq::Agent, url: &str, source: &str, max: usize) -> Result<(Vec<u8>, String), String> {
    let u = url.trim();
    if !(u.starts_with("https://") || u.starts_with("http://")) {
        return Err("只允许 http / https 图片地址".into());
    }
    let mut req = agent.get(u).set("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8");
    if let Some(r) = referer_for(u, source) {
        req = req.set("Referer", &r);
    }
    match req.call() {
        Ok(resp) => {
            let ct = resp.header("Content-Type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            let mut buf: Vec<u8> = Vec::new();
            resp.into_reader().take((max + 1) as u64).read_to_end(&mut buf).map_err(|e| format!("下载图片失败：{e}"))?;
            if buf.is_empty() {
                return Err("图片内容为空".into());
            }
            if buf.len() > max {
                return Err(format!("图片过大（超过 {} MB）", max / 1048576));
            }
            let mime = match sniff(&buf) {
                Some((_, m)) => m.to_string(),
                None => {
                    if ct.starts_with("image/") {
                        ct
                    } else {
                        return Err("返回的内容不是图片".into());
                    }
                }
            };
            Ok((buf, mime))
        }
        Err(ureq::Error::Status(code, _)) => Err(status_message(code)),
        Err(e) => Err(format!("网络错误：{e}")),
    }
}

/// 下载要加入画布的图片字节（上限 64 MB；失败时由调用方换备用地址重试）。
pub fn fetch_image_bytes(source: &str, url: &str) -> Result<Vec<u8>, String> {
    let agent = agent(30);
    let default = if source.is_empty() { "generic" } else { source };
    let src = normalize_source(default);
    if !is_known_source(&src) {
        return Err("未知的搜索来源".into());
    }
    fetch_image(&agent, url, &src, MAX_IMAGE_BYTES).map(|(bytes, _)| bytes)
}