#!/usr/bin/env node
// Assembles `target/payload` — the installation payload embedded into ArtKitSetup.exe.
//
//   target/payload/
//     payload.json          build metadata (version, time, features)
//     core/                 always copied to <InstallDir>/  (ArtKit.exe only)
//     plugins/<folder>/     selectable feature packages (internal folder name kept as `plugins`)
//
// The installer only copies the feature packages the user ticks into `<InstallDir>/plugins/`.
// The console no longer installs features, so the installed copy does not carry a `store/`.

import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { dirSize, parseArgs, ROOT, sha256OfDir } from "./pack-plugins.mjs";

const args = parseArgs(process.argv.slice(2));
const profile = args.profile;
const storeDir = path.join(ROOT, "target", profile, "store");
const payloadDir = path.join(ROOT, "target", "payload");

if (!existsSync(path.join(storeDir, "catalog.json"))) {
  console.error(`未找到 ${path.join(storeDir, "catalog.json")}，请先运行 npm run pack:plugins`);
  process.exit(1);
}
const appExe = path.join(ROOT, "target", profile, "ArtKit.exe");
if (!existsSync(appExe)) {
  console.error(`未找到 ${appExe}，请先构建 artkit-app（--profile ${profile}）`);
  process.exit(1);
}

rmSync(payloadDir, { recursive: true, force: true });
const coreDir = path.join(payloadDir, "core");
mkdirSync(coreDir, { recursive: true });

// 1) Core: ArtKit.exe only. Features are copied from `plugins/` only when selected.
cpSync(appExe, path.join(coreDir, "ArtKit.exe"));

// 2) Installable plugins: stable packages with a backend executable
const pluginsDir = path.join(payloadDir, "plugins");
mkdirSync(pluginsDir, { recursive: true });
const catalog = JSON.parse(readFileSync(path.join(storeDir, "catalog.json"), "utf8"));
const plugins = [];
for (const folder of readdirSync(storeDir).sort()) {
  const dir = path.join(storeDir, folder);
  if (!statSync(dir).isDirectory()) continue;
  const manifestPath = path.join(dir, "manifest.json");
  if (!existsSync(manifestPath)) continue;
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  if ((manifest.stage ?? "stable") !== "stable") continue;
  const pluginJsonPath = path.join(dir, "plugin.json");
  if (!existsSync(pluginJsonPath)) continue;
  const meta = JSON.parse(readFileSync(pluginJsonPath, "utf8"));
  if (!meta.command || !existsSync(path.join(dir, meta.command))) {
    console.warn(`  ! 跳过 ${folder}：缺少后端可执行文件 ${meta.command ?? "(command 未声明)"}`);
    continue;
  }
  cpSync(dir, path.join(pluginsDir, folder), { recursive: true });
  plugins.push({
    id: manifest.id,
    folder,
    name: manifest.name,
    version: manifest.version,
    stage: "stable",
    sizeBytes: dirSize(dir),
    sha256: sha256OfDir(dir),
  });
}

// 3) payload.json
const tauriConf = JSON.parse(readFileSync(path.join(ROOT, "src-tauri", "tauri.conf.json"), "utf8"));
const payloadMeta = {
  schema: 1,
  version: tauriConf.version,
  builtAt: new Date().toISOString(),
  profile,
  coreBytes: dirSize(coreDir),
  plugins,
  catalogVersion: catalog.generatedAt,
};
writeFileSync(path.join(payloadDir, "payload.json"), JSON.stringify(payloadMeta, null, 2) + "\n", "utf8");

const total = dirSize(payloadDir);
console.log(`安装负载已生成：${payloadDir}`);
console.log(`  版本 ${payloadMeta.version} | 核心 ${(payloadMeta.coreBytes / 1048576).toFixed(2)} MB | 可安装插件 ${plugins.length} 个：${plugins.map((p) => p.folder).join(", ") || "无"}`);
console.log(`  负载总大小 ${(total / 1048576).toFixed(2)} MB`);