//! Access to the installation payload embedded at build time.
//!
//! Layout of `target/payload` (built by `scripts/stage-payload.mjs`):
//!
//! ```text
//! payload/
//!   payload.json                 # { version, builtAt, ... }
//!   core/                        # copied to <InstallDir>/ (ArtKit.exe only)
//!     ArtKit.exe
//!   plugins/                     # one folder per selectable feature package
//!     color-picker/{manifest.json,plugin.json,bin/...}
//! ```
//! The installed copy has no `store/`: unselected feature packages never touch disk
//! and the console only manages features copied into `<InstallDir>/plugins/`.
//!
//! At build time (`build.rs`) every payload file is encrypted with ChaCha20 and only the
//! ciphertext is linked into the setup executable; `decrypt()` restores a file in memory
//! right before it is written to the install directory.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use artkit_plugin_api::manifest::{PluginManifest, PluginStage};
use serde::Serialize;

include!(concat!(env!("OUT_DIR"), "/payload_embed.rs"));

const KEY_XOR: u8 = 0x5A;

#[inline]
fn qr(x: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    x[a] = x[a].wrapping_add(x[b]);
    x[d] ^= x[a];
    x[d] = x[d].rotate_left(16);
    x[c] = x[c].wrapping_add(x[d]);
    x[b] ^= x[c];
    x[b] = x[b].rotate_left(12);
    x[a] = x[a].wrapping_add(x[b]);
    x[d] ^= x[a];
    x[d] = x[d].rotate_left(8);
    x[c] = x[c].wrapping_add(x[d]);
    x[b] ^= x[c];
    x[b] = x[b].rotate_left(7);
}

fn chacha_block(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u8; 64] {
    const CONSTS: [u32; 4] = [0x61707865, 0x3320646e, 0x79622d32, 0x6b206574];
    let mut st = [0u32; 16];
    st[..4].copy_from_slice(&CONSTS);
    for i in 0..8 {
        st[4 + i] = u32::from_le_bytes([key[i * 4], key[i * 4 + 1], key[i * 4 + 2], key[i * 4 + 3]]);
    }
    st[12] = counter;
    for i in 0..3 {
        st[13 + i] = u32::from_le_bytes([nonce[i * 4], nonce[i * 4 + 1], nonce[i * 4 + 2], nonce[i * 4 + 3]]);
    }
    let mut w = st;
    for _ in 0..10 {
        qr(&mut w, 0, 4, 8, 12);
        qr(&mut w, 1, 5, 9, 13);
        qr(&mut w, 2, 6, 10, 14);
        qr(&mut w, 3, 7, 11, 15);
        qr(&mut w, 0, 5, 10, 15);
        qr(&mut w, 1, 6, 11, 12);
        qr(&mut w, 2, 7, 8, 13);
        qr(&mut w, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let v = w[i].wrapping_add(st[i]);
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

fn payload_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(|| {
        let mut k = [0u8; 32];
        for i in 0..32 {
            k[i] = PAYLOAD_KEY_A[i] ^ PAYLOAD_KEY_B[i] ^ KEY_XOR;
        }
        k
    })
}

/// Decrypt one embedded payload file (format: 12-byte nonce || ChaCha20 ciphertext).
pub fn decrypt(enc: &[u8]) -> Vec<u8> {
    if enc.len() <= 12 {
        return Vec::new();
    }
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&enc[..12]);
    let mut out = enc[12..].to_vec();
    let key = payload_key();
    let mut ctr = 1u32;
    for chunk in out.chunks_mut(64) {
        let ks = chacha_block(key, &nonce, ctr);
        ctr = ctr.wrapping_add(1);
        for (b, k) in chunk.iter_mut().zip(ks.iter()) {
            *b ^= *k;
        }
    }
    out
}

/// One plugin package available in the installer.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayloadPlugin {
    /// Folder name under `payload/plugins/`.
    pub folder: String,
    pub manifest: PluginManifest,
    /// Sum of the embedded file sizes of this package.
    pub size_bytes: u64,
}

pub fn is_ready() -> bool {
    !PAYLOAD_FILES.is_empty()
}

pub fn payload_json() -> Option<serde_json::Value> {
    let (_, enc, _) = PAYLOAD_FILES.iter().find(|(rel, _, _)| *rel == "payload.json")?;
    serde_json::from_slice(&decrypt(enc)).ok()
}

/// Total bytes of everything that is always installed (the `core/` tree).
pub fn core_bytes() -> u64 {
    PAYLOAD_FILES
        .iter()
        .filter(|(rel, _, _)| rel.starts_with("core/"))
        .map(|(_, _, len)| *len as u64)
        .sum()
}

/// All plugin packages found in the payload, keyed by folder name.
pub fn plugins() -> Vec<PayloadPlugin> {
    let mut sizes: BTreeMap<&str, u64> = BTreeMap::new();
    for (rel, _, len) in PAYLOAD_FILES {
        if let Some(rest) = rel.strip_prefix("plugins/") {
            if let Some((folder, _)) = rest.split_once('/') {
                *sizes.entry(folder).or_insert(0) += *len as u64;
            }
        }
    }
    let mut out = Vec::new();
    for (folder, size) in sizes {
        let manifest_rel = format!("plugins/{folder}/manifest.json");
        let Some((_, enc, _)) = PAYLOAD_FILES.iter().find(|(rel, _, _)| *rel == manifest_rel) else { continue };
        let raw = decrypt(enc);
        match serde_json::from_slice::<PluginManifest>(&raw) {
            Ok(manifest) => out.push(PayloadPlugin { folder: folder.to_string(), manifest, size_bytes: size }),
            Err(e) => {
                // Surface the problem in the UI instead of silently dropping a package.
                log_line(&format!("payload: 忽略无效清单 {manifest_rel}: {e}"));
            }
        }
    }
    out
}

pub fn find_plugin_by_id(id: &str) -> Option<PayloadPlugin> {
    plugins().into_iter().find(|p| p.manifest.id == id && p.manifest.stage == PluginStage::Stable)
}

/// Bytes of the `core/` tree plus the selected feature packages and their
/// transitive declared dependencies.
pub fn required_bytes(selected_ids: &[String]) -> u64 {
    let stable: Vec<PayloadPlugin> = plugins()
        .into_iter()
        .filter(|p| p.manifest.stage == PluginStage::Stable)
        .collect();
    let mut total = core_bytes();
    let mut queue: Vec<String> = selected_ids.to_vec();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    while let Some(id) = queue.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(p) = stable.iter().find(|p| p.manifest.id == id) else { continue };
        total += p.size_bytes;
        for dep in &p.manifest.dependencies {
            if !seen.contains(&dep.id) {
                queue.push(dep.id.clone());
            }
        }
    }
    total
}

pub fn log_line(msg: &str) {
    eprintln!("[artkit-setup] {msg}");
}