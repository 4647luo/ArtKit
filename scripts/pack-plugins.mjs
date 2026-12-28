#!/usr/bin/env node
// Computes the deterministic SHA-256 fingerprint of every plugin package in the
// build store and writes `catalog.json` so ArtKit can verify package integrity
// before installing from the store.
//
// The hash algorithm MUST stay byte-for-byte identical to
// `artkit_plugin_api::integrity::sha256_of_dir`:
//   for each file (sorted by relative path, forward slashes):
//     sha256.update(relPath); sha256.update(0x00);
//     sha256.update(uint64LE(fileLength)); sha256.update(fileBytes); sha256.update(0x00);

import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
export const ROOT = path.resolve(path.dirname(__filename), "..");

/**
 * 默认功能清单唯一数据源：`resources/default-features.json`。
 * 打包脚本、主程序 build.rs、安装器都从这里读取，避免新增功能时多处漏改。
 */
export const DEFAULT_FEATURES = JSON.parse(
  readFileSync(path.join(ROOT, "resources", "default-features.json"), "utf8"),
).features;
export const DEFAULT_PLUGIN_FOLDERS = DEFAULT_FEATURES.map((f) => f.folder);

export function parseArgs(argv = process.argv.slice(2)) {
  const args = { profile: "release", store: null };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--profile") args.profile = argv[++i];
    else if (a === "--store") args.store = argv[++i];
  }
  if (!args.store) args.store = path.join(ROOT, "target", args.profile, "store");
  return args;
}

export function listFiles(dir, base = dir, out = []) {
  for (const name of readdirSync(dir)) {
    const full = path.join(dir, name);
    const st = statSync(full);
    if (st.isDirectory()) listFiles(full, base, out);
    else if (st.isFile()) {
      const rel = path.relative(base, full).split(path.sep).join("/");
      out.push({ rel, full, size: st.size });
    }
  }
  return out;
}

export function sha256OfDir(dir) {
  const files = listFiles(dir).sort((a, b) => (a.rel < b.rel ? -1 : a.rel > b.rel ? 1 : 0));
  const h = createHash("sha256");
  const lenBuf = Buffer.alloc(8);
  for (const f of files) {
    h.update(Buffer.from(f.rel, "utf8"));
    h.update(Buffer.from([0]));
    lenBuf.writeBigUInt64LE(BigInt(statSync(f.full).size), 0);
    h.update(lenBuf);
    h.update(readFileSync(f.full));
    h.update(Buffer.from([0]));
  }
  return h.digest("hex");
}

export function dirSize(dir) {
  return listFiles(dir).reduce((a, f) => a + f.size, 0);
}

export function packPlugins({ profile = "release", store = null } = {}) {
  const storeDir = store ?? path.join(ROOT, "target", profile, "store");
  if (!existsSync(storeDir)) {
    throw new Error(`插件仓库目录不存在：${storeDir}（请先构建主程序与插件后端）`);
  }
  const packages = [];
  for (const folder of readdirSync(storeDir).sort()) {
    if (!DEFAULT_PLUGIN_FOLDERS.includes(folder)) continue;
    const dir = path.join(storeDir, folder);
    if (!statSync(dir).isDirectory()) continue;
    const manifestPath = path.join(dir, "manifest.json");
    if (!existsSync(manifestPath)) continue;
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
    const stage = manifest.stage ?? "stable";
    const sha256 = sha256OfDir(dir);
    const sizeBytes = dirSize(dir);
    if (stage === "stable") {
      const pluginJson = path.join(dir, "plugin.json");
      const entry = manifest.entry || "plugin.json";
      if (!existsSync(path.join(dir, entry))) {
        throw new Error(`正式插件 ${manifest.id} 缺少入口文件 ${entry}`);
      }
      const meta = existsSync(pluginJson) ? JSON.parse(readFileSync(pluginJson, "utf8")) : {};
      if (meta.command && !existsSync(path.join(dir, meta.command))) {
        throw new Error(`正式插件 ${manifest.id} 缺少后端可执行文件 ${meta.command}`);
      }
    }
    packages.push({
      id: manifest.id,
      folder,
      name: manifest.name,
      version: manifest.version,
      stage,
      sizeBytes,
      sha256,
    });
    console.log(`  ${stage === "stable" ? "✔" : "·"} ${folder.padEnd(22)} ${String(manifest.version).padEnd(7)} ${stage.padEnd(7)} ${sha256.slice(0, 16)}…  ${(sizeBytes / 1048576).toFixed(2)} MB`);
  }
  const catalog = {
    schema: 1,
    generatedAt: new Date().toISOString(),
    algorithm: "sha256(relpath\\0 + u64le(len) + bytes + \\0 | sorted)",
    packages: packages.map((p) => ({ id: p.id, version: p.version, sha256: p.sha256 })),
  };
  writeFileSync(path.join(storeDir, "catalog.json"), JSON.stringify(catalog, null, 2) + "\n", "utf8");
  console.log(`已写入 ${path.join(storeDir, "catalog.json")}（${packages.length} 个包，正式 ${packages.filter((p) => p.stage === "stable").length} 个）`);
  return packages;
}

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  try {
    const args = parseArgs();
    console.log(`打包插件仓库清单（${args.profile}）：${args.store}`);
    packPlugins(args);
  } catch (e) {
    console.error(`pack-plugins 失败：${e.message}`);
    process.exit(1);
  }
}