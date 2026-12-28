// 素材库图片处理：格式嗅探、尺寸读取与缩略图生成（纯函数，不访问数据库）。

use std::io::Cursor;

use super::THUMB_MAX_EDGE;

/// 识别图片格式，返回 (扩展名, MIME)。
pub(super) fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(("png", "image/png"));
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(("jpg", "image/jpeg"));
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some(("gif", "image/gif"));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("webp", "image/webp"));
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some(("bmp", "image/bmp"));
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
    let trimmed = head.trim_start_matches('\u{feff}').trim_start();
    let looks_xml = trimmed.starts_with("<svg") || trimmed.starts_with("<?xml") || trimmed.starts_with("<!doctype svg");
    if looks_xml && head.contains("<svg") {
        let tail_start = bytes.len().saturating_sub(2048);
        let tail = String::from_utf8_lossy(&bytes[tail_start..]).to_ascii_lowercase();
        if tail.contains("</svg>") || (head.contains("<svg") && head.contains("/>")) {
            return Some(("svg", "image/svg+xml"));
        }
    }
    None
}

pub(super) fn image_dimensions(bytes: &[u8], mime: &str) -> (u32, u32) {
    if mime == "image/svg+xml" {
        return (0, 0);
    }
    match image::ImageReader::new(Cursor::new(bytes)).with_guessed_format() {
        Ok(reader) => reader.into_dimensions().unwrap_or((0, 0)),
        Err(_) => (0, 0),
    }
}

/// 生成缩略图 JPEG 字节（最长边 480px，不修改原图；透明区域铺浅灰底，避免变黑）。
pub(super) fn thumbnail_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("无法解析图片：{e}"))?;
    let scaled = img.thumbnail(THUMB_MAX_EDGE, THUMB_MAX_EDGE).to_rgba8();
    let (w, h) = scaled.dimensions();
    let mut flat = image::RgbImage::new(w, h);
    for (x, y, px) in scaled.enumerate_pixels() {
        let a = px[3] as f32 / 255.0;
        let mix = |c: u8, bg: f32| -> u8 { ((c as f32) * a + bg * (1.0 - a)).round().clamp(0.0, 255.0) as u8 };
        flat.put_pixel(x, y, image::Rgb([mix(px[0], 243.0), mix(px[1], 244.0), mix(px[2], 246.0)]));
    }
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
    enc.encode_image(&flat).map_err(|e| format!("生成缩略图失败：{e}"))?;
    Ok(out)
}
