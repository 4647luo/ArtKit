//! Minimal PE reader for adapter version checking (x64/x86 exe metadata + `.text` bytes).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct PeImage {
    pub path: String,
    pub file_len: u64,
    pub mtime_ms: u128,
    pub machine: u16,
    pub image_base: u64,
    pub size_of_image: u32,
    pub text_rva: u32,
    pub text: Vec<u8>,
}

fn u16le(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}
fn u32le(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn u64le(d: &[u8], o: usize) -> Option<u64> {
    d.get(o..o + 8).map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

impl PeImage {
    pub fn load(path: &Path) -> Result<Self, String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("读取文件失败: {e}"))?;
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let data = {
            // 只读 PE 头（最多 64 KiB）定位 .text，再按需读取 .text；避免把 80+MB 的
            // UDMPaintPRO.exe 整文件读入内存（那会额外制造 ~80MB 临时堆峰值）。
            let mut f = std::fs::File::open(path).map_err(|e| format!("读取文件失败: {e}"))?;
            let head_len = meta.len().min(0x10000) as usize;
            let mut head = vec![0u8; head_len];
            f.read_exact(&mut head).map_err(|e| format!("读取文件失败: {e}"))?;
            if head.len() < 0x40 || &head[0..2] != b"MZ" {
                return Err("不是 PE 文件".into());
            }
            let e_lfanew = u32le(&head, 0x3C).ok_or("PE 头损坏")? as usize;
            if head.get(e_lfanew..e_lfanew + 4) != Some(b"PE\0\0") {
                return Err("PE 签名缺失".into());
            }
            let machine = u16le(&head, e_lfanew + 4).ok_or("PE 头损坏")?;
            let nsec = u16le(&head, e_lfanew + 6).ok_or("PE 头损坏")? as usize;
            let opt_size = u16le(&head, e_lfanew + 20).ok_or("PE 头损坏")? as usize;
            let opt = e_lfanew + 24;
            let magic = u16le(&head, opt).ok_or("PE 可选头损坏")?;
            let (image_base, size_of_image) = match magic {
                0x20B => (u64le(&head, opt + 24).ok_or("PE 可选头损坏")?, u32le(&head, opt + 56).ok_or("PE 可选头损坏")?),
                0x10B => (u32le(&head, opt + 28).ok_or("PE 可选头损坏")? as u64, u32le(&head, opt + 56).ok_or("PE 可选头损坏")?),
                _ => return Err("未知的 PE 可选头".into()),
            };
            let sec_off = opt + opt_size;
            let mut text: Option<(u32, Vec<u8>)> = None;
            for i in 0..nsec {
                let s = sec_off + i * 40;
                let Some(name) = head.get(s..s + 8) else { break };
                let name = name.split(|&c| c == 0).next().unwrap_or(&[]);
                if name != b".text" {
                    continue;
                }
                let vsize = u32le(&head, s + 8).ok_or("节表损坏")? as usize;
                let vaddr = u32le(&head, s + 12).ok_or("节表损坏")?;
                let rawsize = u32le(&head, s + 16).ok_or("节表损坏")? as usize;
                let rawptr = u32le(&head, s + 20).ok_or("节表损坏")? as usize;
                let file_len = meta.len() as usize;
                let n = rawsize.min(vsize.max(1)).min(file_len.saturating_sub(rawptr));
                if rawptr >= file_len || n == 0 {
                    return Err(".text 节不可读".into());
                }
                let mut buf = vec![0u8; n];
                f.seek(SeekFrom::Start(rawptr as u64)).map_err(|e| format!("读取 .text 失败: {e}"))?;
                f.read_exact(&mut buf).map_err(|e| format!("读取 .text 失败: {e}"))?;
                text = Some((vaddr, buf));
                break;
            }
            let (text_rva, text) = text.ok_or("未找到 .text 节")?;
            (machine, image_base, size_of_image, text_rva, text)
        };
        let (machine, image_base, size_of_image, text_rva, text) = data;
        Ok(Self {
            path: path.to_string_lossy().to_string(),
            file_len: meta.len(),
            mtime_ms,
            machine,
            image_base,
            size_of_image,
            text_rva,
            text,
        })
    }

    pub fn is_x64(&self) -> bool {
        self.machine == 0x8664
    }

    pub fn arch(&self) -> &'static str {
        match self.machine {
            0x8664 => "x64",
            0x14C => "x86",
            0xAA64 => "arm64",
            _ => "unknown",
        }
    }

    /// RVA (in `.text`) for an offset inside `self.text`.
    pub fn rva_of(&self, text_offset: usize) -> u32 {
        self.text_rva + text_offset as u32
    }

    pub fn text_fnv1a64(&self) -> u64 {
        fnv1a64(&self.text)
    }

    pub fn text_sha256(&self) -> String {
        let mut h = Sha256::new();
        h.update(&self.text);
        hex::encode(h.finalize())
    }

    pub fn file_sha256(&self) -> String {
        let Ok(mut f) = std::fs::File::open(&self.path) else { return String::new() };
        let mut h = Sha256::new();
        let mut buf = [0u8; 256 * 1024];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => h.update(&buf[..n]),
                Err(_) => return String::new(),
            }
        }
        hex::encode(h.finalize())
    }
}

/// Machine type (e.g. 0x8664 x64) read from just the PE headers — cheap enough for
/// per-process detection lists without loading the whole executable.
pub fn pe_machine_of(path: &Path) -> Option<u16> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 0x400];
    let n = f.read(&mut head).ok()?;
    if n < 0x40 || &head[0..2] != b"MZ" {
        return None;
    }
    let lfanew = u32::from_le_bytes([head[0x3C], head[0x3D], head[0x3E], head[0x3F]]) as u64;
    let mut sig = [0u8; 6];
    f.seek(SeekFrom::Start(lfanew)).ok()?;
    f.read_exact(&mut sig).ok()?;
    if &sig[0..4] != b"PE\0\0" {
        return None;
    }
    Some(u16::from_le_bytes([sig[4], sig[5]]))
}

pub fn arch_name(machine: u16) -> &'static str {
    match machine {
        0x8664 => "x64",
        0x14C => "x86",
        0xAA64 => "arm64",
        _ => "unknown",
    }
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}