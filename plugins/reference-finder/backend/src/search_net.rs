// 在线搜图网络层：代理探测、HTTP 客户端、请求封装、图片下载与 dataURL 编码。

use super::*;

/* ----------------------------------- http ----------------------------------- */

/// 与浏览器 / PowerShell 一致的代理策略：优先环境变量（HTTPS_PROXY 等），
/// 未设置时在 Windows 上读取注册表 `Internet Settings` 的 ProxyEnable / ProxyServer。
/// 访问 Pinterest 等站点通常依赖系统代理；不支持 SOCKS 与 PAC 脚本。
pub(super) fn system_proxy() -> Option<ureq::Proxy> {
    static DETECTED: OnceLock<Option<String>> = OnceLock::new();
    let raw = DETECTED.get_or_init(detect_proxy_url);
    raw.as_ref().and_then(|url| ureq::Proxy::new(url).ok())
}

pub(super) fn detect_proxy_url() -> Option<String> {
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

pub(super) fn normalize_proxy(raw: &str) -> Option<String> {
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
pub(super) fn windows_system_proxy() -> Option<String> {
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
    // 形如 "host:port" 或 "http=host:port;https=host:port"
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

pub(super) fn agent(timeout_secs: u64) -> ureq::Agent {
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

/// 搜索页接口用的短超时客户端：连接 3 秒、读取 8 秒。
/// 不可达的来源会很快失败并给出简化提示，不再拖住整次搜索。
/// 按读取超时复用同一个 Agent，保留 ureq 的连接池 / TLS 会话，连续搜索不再反复握手。
pub(super) fn agent_fast(read_secs: u64) -> ureq::Agent {
    static FAST_8: OnceLock<ureq::Agent> = OnceLock::new();
    static FAST_20: OnceLock<ureq::Agent> = OnceLock::new();
    let build = || {
        let mut builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(3))
            .timeout_read(Duration::from_secs(read_secs))
            .timeout_write(Duration::from_secs(6))
            .user_agent(UA);
        if let Some(proxy) = system_proxy() {
            builder = builder.proxy(proxy);
        }
        builder.build()
    };
    match read_secs {
        8 => FAST_8.get_or_init(build).clone(),
        20 => FAST_20.get_or_init(build).clone(),
        _ => build(),
    }
}

pub(super) fn source_label(source: &str) -> &'static str {
    match source {
        "huaban" => "花瓣网",
        "pinterest" => "Pinterest",
        "pixiv" => "Pixiv",
        _ => "该网站",
    }
}

pub(super) fn source_unreachable(source: &str) -> String {
    if source == "custom" {
        "网站暂时无法连接，请稍后重试或在浏览器中打开".to_string()
    } else {
        format!("{} 暂时无法连接，请稍后重试或在浏览器中打开", source_label(source))
    }
}

pub(super) fn status_message(code: u16) -> String {
    match code {
        403 => "被目标网站拒绝（HTTP 403），可能需要登录或稍后重试".to_string(),
        404 => "接口不存在（HTTP 404），目标网站可能已调整".to_string(),
        429 => "请求过于频繁（HTTP 429），请稍后再试".to_string(),
        500..=599 => format!("目标网站暂时不可用（HTTP {code}）"),
        other => format!("请求失败（HTTP {other}）"),
    }
}

pub(super) fn call_json(agent: &ureq::Agent, url: &str, source: &str) -> Result<Value, String> {
    let mut last_err = String::new();
    // 网络抖动 / 限流 / 5xx 时等待 0.8 秒重试一次。
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(800));
        }
        let mut req = agent.get(url).set("Accept", "application/json, text/plain, */*");
        if source == "huaban" {
            req = req.set("Referer", "https://huaban.com/").set("Origin", "https://huaban.com");
        } else if source == "pinterest" {
            // 与 pinterest.com 网页端一致的请求头：缺少 PWS-Handler / 正确的搜索页 Referer 时，
            // 即使网络可达也会直接返回 HTTP 403（要求登录验证）。带上后可匿名搜索公开结果。
            req = req
                .set("Accept", "application/json")
                .set("Referer", "https://www.pinterest.com/search/pins/")
                .set("Origin", "https://www.pinterest.com")
                .set("X-Requested-With", "XMLHttpRequest")
                .set("X-Pinterest-AppState", "active")
                .set("X-Pinterest-PWS-Handler", "www/search/[scope].js");
        } else if source == "pixiv" {
            req = req.set("Referer", "https://www.pixiv.net/").set("Origin", "https://www.pixiv.net").set("Accept", "application/json");
        }
        match req.call() {
            Ok(resp) => {
                let text = match resp.into_string() {
                    Ok(t) => t,
                    Err(e) => {
                        last_err = format!("{} 返回内容读取失败，请稍后重试", source_label(source));
                        let _ = e;
                        continue;
                    }
                };
                return match serde_json::from_str::<Value>(&text) {
                    Ok(v) => Ok(v),
                    Err(e) => {
                        let head: String = text.chars().take(80).collect();
                        Err(format!("返回内容不是有效的 JSON（{e}）：{}", head.replace('\n', " ")))
                    }
                };
            }
            Err(ureq::Error::Status(code, _)) => {
                if source == "pinterest" && (code == 403 || code == 401) {
                    return Err("Pinterest 暂时拒绝访问（HTTP 403），可点「在网页中搜索」在浏览器打开".to_string());
                }
                last_err = status_message(code);
                if code == 429 || code >= 500 {
                    continue;
                }
                return Err(last_err);
            }
            Err(e) => {
                // 连接失败 / 超时不重试：避免一个不可达来源把整次搜索拖到几十秒。
                let _ = e;
                return Err(source_unreachable(source));
            }
        }
    }
    Err(last_err)
}

pub(super) fn referer_for(url: &str, source: &str) -> Option<String> {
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

pub(super) fn call_text(agent: &ureq::Agent, url: &str, source: &str) -> Result<String, String> {
    let mut last_err = String::new();
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(600));
        }
        let mut req = agent.get(url).set("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8");
        if let Some(r) = referer_for(url, source) {
            req = req.set("Referer", &r);
        }
        match req.call() {
            Ok(resp) => {
                let mut buf: Vec<u8> = Vec::new();
                let mut reader = resp.into_reader().take((MAX_HTML_BYTES + 1) as u64);
                if let Err(e) = reader.read_to_end(&mut buf) {
                    last_err = format!("读取页面失败：{e}");
                    continue;
                }
                if buf.len() > MAX_HTML_BYTES {
                    buf.truncate(MAX_HTML_BYTES);
                }
                return Ok(String::from_utf8_lossy(&buf).into_owned());
            }
            Err(ureq::Error::Status(code, _)) => {
                last_err = status_message(code);
                if code == 429 || code >= 500 {
                    continue;
                }
                return Err(last_err);
            }
            Err(e) => {
                let _ = e;
                return Err(source_unreachable(source));
            }
        }
    }
    Err(last_err)
}

pub(super) fn fetch_image(agent: &ureq::Agent, url: &str, source: &str, max: usize) -> Result<(Vec<u8>, String), String> {
    let u = url.trim();
    if !(u.starts_with("https://") || u.starts_with("http://")) {
        return Err("只允许 http / https 图片地址".into());
    }
    let mut req = agent.get(u).set("Accept", "image/webp,image/apng,image/*,*/*;q=0.8");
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
            let mime = match sniff_mime(&buf) {
                Some(m) => m.to_string(),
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

pub(super) fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("image/jpeg");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some("image/bmp");
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    if head.contains("<svg") {
        return Some("image/svg+xml");
    }
    None
}

pub(super) fn to_data_url(bytes: &[u8], mime: &str) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

