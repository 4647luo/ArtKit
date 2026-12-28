// 在线搜图源适配：解析花瓣网 / Pinterest / Pixiv / 自定义网页结果，不做网络请求。

use super::*;

pub(super) fn normalize_source(source: &str) -> String {
    if source.starts_with("custom") {
        "custom".to_string()
    } else {
        source.to_string()
    }
}

pub(super) fn is_known_source(src: &str) -> bool {
    matches!(src, "huaban" | "pinterest" | "pixiv" | "custom" | "generic")
}

pub(super) fn sanitize_slug(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(32)
        .collect::<String>()
        .to_ascii_lowercase()
}

/* ---------------------------------- parsing ---------------------------------- */

pub(super) fn get_str(v: &Value, key: &str) -> String {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("").trim().to_string()
}
pub(super) fn get_u32(v: &Value, key: &str) -> u32 {
    v.get(key).and_then(|x| x.as_u64()).unwrap_or(0).min(u32::MAX as u64) as u32
}
pub(super) fn clip(s: String, max: usize) -> String {
    s.chars().take(max).collect()
}
pub(super) fn value_id(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// 花瓣网搜索 JSON：`pins[]`，每条包含 `pin_id`、`raw_text`、`file`、`user`。
pub(super) fn parse_huaban(v: &Value, page: u32, per: usize) -> Result<(Vec<RawHit>, bool), String> {
    let arr = v
        .get("pins")
        .and_then(|d| d.as_array())
        .cloned()
        .ok_or_else(|| "花瓣网返回的数据结构不符合预期（可能需要登录或接口已调整）".to_string())?;
    let received = arr.len();
    let mut hits: Vec<RawHit> = Vec::new();
    for it in arr.iter() {
        let file = it.get("file").cloned().unwrap_or(Value::Null);
        let key = get_str(&file, "key");
        let url = get_str(&file, "url");
        if key.is_empty() && url.is_empty() {
            continue;
        }
        let fallback = if key.is_empty() { String::new() } else { format!("https://gd-hbimg.huaban.com/{key}_fw236webp") };
        let img = if url.is_empty() { fallback } else { url };
        if img.is_empty() {
            continue;
        }
        // 缩略图尽量用 236 宽的小图，预览 / 加入画布仍用原图，减少首屏传输量。
        let thumb_img = img
            .replace("_fw658webp", "_fw236webp")
            .replace("_fw658", "_fw236");
        let id = value_id(it, "pin_id");
        if id.is_empty() {
            continue;
        }
        let user = it.get("user").cloned().unwrap_or(Value::Null);
        let author = get_str(&user, "username");
        let urlname = get_str(&user, "urlname");
        let raw_text = get_str(it, "raw_text");
        let tags: Vec<String> = it
            .get("tags")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).map(|s| s.to_string()).collect())
            .unwrap_or_default();
        let title = if raw_text.is_empty() {
            if tags.is_empty() {
                "花瓣采集".to_string()
            } else {
                tags.join(" · ")
            }
        } else {
            raw_text
        };
        hits.push(RawHit {
            id: id.clone(),
            title: clip(title, 160),
            author: clip(author, 80),
            author_url: if urlname.is_empty() { String::new() } else { format!("https://huaban.com/user/{urlname}") },
            page_url: format!("https://huaban.com/pins/{id}"),
            width: get_u32(&file, "width"),
            height: get_u32(&file, "height"),
            license: LICENSE_RESERVED.to_string(),
            thumb_url: thumb_img,
            preview_url: img.clone(),
            add_url: img,
            tags,
        });
        if hits.len() >= per {
            break;
        }
    }
    let has_more = received >= per && page < 50;
    Ok((hits, has_more))
}

pub(super) fn pinterest_image_url(images: &Value) -> String {
    for key in ["orig", "736x", "564x", "474x", "236x"] {
        if let Some(im) = images.get(key) {
            let u = get_str(im, "url");
            if !u.is_empty() {
                return u;
            }
            let s = get_str(im, "src");
            if !s.is_empty() {
                return s;
            }
        }
    }
    String::new()
}

/// Pinterest 搜索 JSON（BaseSearchResource）：`data.results[]` 或 `results[]`。
pub(super) fn parse_pinterest(v: &Value, per: usize) -> Result<(Vec<RawHit>, bool), String> {
    let arr = v
        .pointer("/resource_response/data/results")
        .or_else(|| v.pointer("/data/results"))
        .or_else(|| v.get("results"))
        .and_then(|d| d.as_array())
        .cloned()
        .ok_or_else(|| "Pinterest 返回的数据结构不符合预期".to_string())?;
    let received = arr.len();
    let mut hits: Vec<RawHit> = Vec::new();
    for it in arr.iter() {
        let images = it.get("images").cloned().unwrap_or(Value::Null);
        let orig = images.get("orig").cloned().unwrap_or(Value::Null);
        let full = pinterest_image_url(&images);
        if full.is_empty() {
            continue;
        }
        let id = value_id(it, "id");
        if id.is_empty() {
            continue;
        }
        let thumb = {
            let t = pinterest_image_url(&Value::Object(
                images.as_object().map(|m| {
                    m.iter()
                        .filter(|(k, _)| k.as_str() == "236x" || k.as_str() == "474x")
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                }).unwrap_or_default(),
            ));
            if t.is_empty() { full.clone() } else { t }
        };
        let pinner = it.get("pinner").cloned().unwrap_or(Value::Null);
        let username = get_str(&pinner, "username");
        let full_name = get_str(&pinner, "full_name");
        let description = get_str(it, "description");
        let alt_text = get_str(it, "auto_alt_text");
        let title = {
            let t = get_str(it, "title");
            if t.is_empty() {
                if description.is_empty() { "Pinterest 图片".to_string() } else { description.clone() }
            } else {
                t
            }
        };
        let mut tags = vec![description, alt_text];
        if let Some(rich) = it.get("rich_summary").and_then(|x| x.as_str()) {
            tags.push(rich.to_string());
        }
        hits.push(RawHit {
            id: id.clone(),
            title: clip(title, 160),
            author: clip(if full_name.is_empty() { username.clone() } else { full_name }, 80),
            author_url: if username.is_empty() { String::new() } else { format!("https://www.pinterest.com/{username}/") },
            page_url: format!("https://www.pinterest.com/pin/{id}/"),
            width: get_u32(&orig, "width"),
            height: get_u32(&orig, "height"),
            license: LICENSE_RESERVED.to_string(),
            thumb_url: thumb,
            preview_url: full.clone(),
            add_url: full,
            tags,
        });
        if hits.len() >= per {
            break;
        }
    }
    Ok((hits, received >= per))
}


pub(super) fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_entities(out.trim())
}

pub(super) fn pixiv_preview_url(thumb: &str) -> String {
    thumb
        .replace("/c/250x250_80_a2/", "/c/540x540_70/")
        .replace("/c/250x250_80_a2_webp/", "/c/540x540_70_webp/")
        .replace("_square1200.", "_master1200.")
}

/// Pixiv 搜索 JSON：`body.illustManga.data[]`（作品 id、标题、作者、缩略图）。
pub(super) fn parse_pixiv(v: &Value, q: &str, page: u32, per: usize) -> Result<(Vec<RawHit>, bool), String> {
    if let Some(err) = v.get("error").and_then(|x| x.as_bool()) {
        if err {
            let msg = get_str(v, "message");
            return Err(if msg.is_empty() { "Pixiv 拒绝了搜索请求".to_string() } else { format!("Pixiv：{msg}") });
        }
    }
    let arr = v
        .pointer("/body/illustManga/data")
        .and_then(|d| d.as_array())
        .cloned()
        .ok_or_else(|| "Pixiv 返回的数据结构不符合预期".to_string())?;
    let total = v.pointer("/body/illustManga/total").and_then(|x| x.as_u64()).unwrap_or(0);
    let mut hits: Vec<RawHit> = Vec::new();
    for it in arr.iter() {
        let id = value_id(it, "id");
        let thumb = get_str(it, "url");
        if id.is_empty() || thumb.is_empty() {
            continue;
        }
        let title = {
            let t = get_str(it, "title");
            if t.is_empty() { format!("Pixiv 作品 {id}") } else { strip_tags(&t) }
        };
        let user = it.get("userName").or_else(|| it.get("user_name")).map(|x| x.as_str().unwrap_or("").to_string()).unwrap_or_default();
        let uid = it.get("userId").or_else(|| it.get("user_id")).map(|x| match x {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        }).unwrap_or_default();
        let preview = pixiv_preview_url(&thumb);
        let mut tags: Vec<String> = it
            .get("tags")
            .and_then(|t| t.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        x.as_str().map(|s| s.to_string()).or_else(|| x.get("tag").and_then(|v| v.as_str()).map(|s| s.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let desc = get_str(it, "description");
        if !desc.is_empty() {
            tags.push(desc);
        }
        hits.push(RawHit {
            id: id.clone(),
            title: clip(title, 160),
            author: clip(user, 80),
            author_url: if uid.is_empty() { String::new() } else { format!("https://www.pixiv.net/users/{uid}") },
            page_url: format!("https://www.pixiv.net/artworks/{id}"),
            width: get_u32(it, "width"),
            height: get_u32(it, "height"),
            license: LICENSE_RESERVED.to_string(),
            thumb_url: thumb,
            preview_url: preview.clone(),
            add_url: preview,
            tags,
        });
        if hits.len() >= per {
            break;
        }
    }
    let has_more = !hits.is_empty() && (total == 0 || (page as u64) * (per as u64) < total) && page < 50;
    let _ = q;
    Ok((hits, has_more))
}

pub(super) fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'&' {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let rest = &s[i + 1..];
        let semi = rest.find(';').filter(|p| *p <= 10);
        let Some(semi) = semi else {
            out.push('&');
            i += 1;
            continue;
        };
        let ent = &rest[..semi];
        let replacement: Option<char> = match ent {
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "nbsp" => Some(' '),
            _ => {
                if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = ent.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        };
        if let Some(ch) = replacement {
            out.push(ch);
            i += 1 + semi + 1;
        } else {
            out.push('&');
            i += 1;
        }
    }
    out
}

/// 在单个 HTML 标签字符串里找属性值（大小写不敏感，支持双引号 / 单引号 / 无引号）。
pub(super) fn tag_attr(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let ab = attr.as_bytes();
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find(attr) {
        let pos = from + rel;
        from = pos + attr.len();
        let prev_ok = pos == 0 || matches!(lb.get(pos - 1), Some(b' ' | b'\t' | b'\n' | b'\r'));
        let after = pos + ab.len();
        let after_ok = matches!(lb.get(after), Some(b'=' | b' ' | b'\t' | b'\n' | b'\r'));
        if !prev_ok || !after_ok {
            continue;
        }
        let mut j = after;
        while j < lb.len() && matches!(lb[j], b' ' | b'\t' | b'\n' | b'\r') {
            j += 1;
        }
        if lb.get(j) != Some(&b'=') {
            continue;
        }
        j += 1;
        while j < lb.len() && matches!(lb[j], b' ' | b'\t' | b'\n' | b'\r') {
            j += 1;
        }
        if j >= tag.len() {
            return None;
        }
        let q = tag.as_bytes()[j];
        if q == b'"' || q == b'\'' {
            let start = j + 1;
            let end_rel = tag[start..].find(q as char)?;
            return Some(decode_entities(&tag[start..start + end_rel]));
        }
        let end = tag[j..].find(|c: char| c.is_whitespace() || c == '>').map(|x| j + x).unwrap_or(tag.len());
        return Some(decode_entities(&tag[j..end]));
    }
    None
}

pub(super) fn resolve_url(base_template: &str, raw: &str) -> Option<String> {
    let u = decode_entities(raw).trim().to_string();
    if u.is_empty() || u.starts_with("data:") || u.starts_with("javascript:") || u.starts_with("blob:") {
        return None;
    }
    if u.starts_with("http://") || u.starts_with("https://") {
        return Some(u);
    }
    if let Some(rest) = u.strip_prefix("//") {
        return Some(format!("https://{rest}"));
    }
    let scheme_end = base_template.find("://")?;
    let scheme = &base_template[..scheme_end];
    let after = &base_template[scheme_end + 3..];
    let host_end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let host = &after[..host_end];
    if host.is_empty() {
        return None;
    }
    let origin = format!("{scheme}://{host}");
    if let Some(p) = u.strip_prefix('/') {
        Some(format!("{origin}/{p}"))
    } else {
        Some(format!("{origin}/{u}"))
    }
}

pub(super) fn push_url(urls: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str, base: &str) {
    if let Some(u) = resolve_url(base, raw) {
        if !u.is_empty() && seen.insert(u.clone()) {
            urls.push(u);
        }
    }
}

pub(super) fn first_srcset(raw: &str) -> String {
    raw.split(',').next().unwrap_or("").trim().split_whitespace().next().unwrap_or("").to_string()
}

/// 从 HTML 中尽力提取图片：og:image / twitter:image 元信息 + img 标签的常见懒加载属性。
/// 失败（没有任何图片）时返回明确错误，不伪造结果。
pub(super) fn parse_custom_html(html: &str, q: &str, source_name: &str, page_url: &str, page: u32, per: usize) -> Result<(Vec<RawHit>, bool), String> {
    let mut urls: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let bytes = html.as_bytes();
    // 页面标题（失败时用关键词兜底）
    let page_title = {
        let lower = html.to_ascii_lowercase();
        let mut title = String::new();
        if let Some(start) = lower.find("<title") {
            if let Some(gt) = html[start..].find('>') {
                let body_start = start + gt + 1;
                if let Some(end_rel) = lower[body_start..].find("</title>") {
                    title = decode_entities(html[body_start..body_start + end_rel].trim()).trim().to_string();
                }
            }
        }
        clip(if title.is_empty() { format!("{q} · {source_name}") } else { title }, 160)
    };

    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(lt_rel) = html[pos..].find('<') else { break };
        let start = pos + lt_rel;
        let Some(gt_rel) = html[start..].find('>') else { break };
        let end = start + gt_rel;
        pos = end + 1;
        if end - start > 6000 {
            continue;
        }
        let tag = &html[start..=end];
        let lower_tag = tag.to_ascii_lowercase();
        if lower_tag.starts_with("<meta") {
            let key = tag_attr(tag, "property").or_else(|| tag_attr(tag, "name")).unwrap_or_default().to_ascii_lowercase();
            if key == "og:image" || key == "og:image:url" || key == "og:image:secure_url" || key == "twitter:image" || key == "twitter:image:src" {
                if let Some(content) = tag_attr(tag, "content") {
                    push_url(&mut urls, &mut seen, &content, page_url);
                }
            }
        } else if lower_tag.starts_with("<img") {
            for attr in ["src", "data-src", "data-original", "data-lazy-src", "data-lazy", "data-url", "data-actualsrc", "data-echo"] {
                if let Some(v) = tag_attr(tag, attr) {
                    if !v.trim().is_empty() {
                        push_url(&mut urls, &mut seen, &v, page_url);
                    }
                }
            }
            if let Some(ss) = tag_attr(tag, "srcset").or_else(|| tag_attr(tag, "data-srcset")) {
                let first = first_srcset(&ss);
                if !first.is_empty() {
                    push_url(&mut urls, &mut seen, &first, page_url);
                }
            }
        }
        if urls.len() >= per * 2 {
            break;
        }
    }

    if urls.is_empty() {
        return Err(format!(
            "未能从「{source_name}」页面解析到图片（该网站可能由脚本动态渲染、需要登录或改变了页面结构）。可点「在网页中搜索」用浏览器打开。"
        ));
    }

    let mut hits: Vec<RawHit> = Vec::new();
    for (i, u) in urls.into_iter().enumerate() {
        if hits.len() >= per {
            break;
        }
        hits.push(RawHit {
            id: format!("{}-{}", page, i + 1),
            title: page_title.clone(),
            author: clip(source_name.to_string(), 80),
            author_url: String::new(),
            page_url: page_url.to_string(),
            width: 0,
            height: 0,
            license: LICENSE_RESERVED.to_string(),
            thumb_url: u.clone(),
            preview_url: u.clone(),
            add_url: u,
            tags: Vec::new(),
        });
    }
    Ok((hits, false))
}

