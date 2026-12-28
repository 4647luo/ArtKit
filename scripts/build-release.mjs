#!/usr/bin/env node
// One-shot release pipeline for ArtKit:
//   1. frontend  → vite production bundle (frontend/dist)
//   2. plugin    → release backend executable
//   3. app       → release ArtKit.exe (embeds frontend/dist)
//   4. store     → catalog.json + SHA-256 of every plugin package
//   5. payload   → target/payload (ArtKit.exe + store + installable plugins)
//   6. installer → release ArtKitSetup.exe (UI built + payload embedded)
//   7. dist      → dist/ArtKit-Setup-<version>.exe
//
// Usage: node scripts/build-release.mjs [--skip-frontend] [--skip-installer-ui]

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, utimesSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const argv = process.argv.slice(2);
const skipFrontend = argv.includes("--skip-frontend");
const skipInstallerUi = argv.includes("--skip-installer-ui");
const isWin = process.platform === "win32";
// 把构建机用户目录从编译器生成的 panic 位置/源路径中重映射掉，避免发布产物夹带本机用户名路径。
const rustFlags = [process.env.RUSTFLAGS, `--remap-path-prefix=${homedir()}=C:\\artkit-build`]
  .filter(Boolean)
  .join(" ");

function run(label, cmd, args, opts = {}) {
  console.log(`\n━━━ ${label} ━━━`);
  console.log(`$ ${cmd} ${args.join(" ")}`);
  const started = Date.now();
  const res = spawnSync(cmd, args, {
    cwd: opts.cwd ?? ROOT,
    stdio: "inherit",
    shell: isWin, // npm/npx are .cmd shims on Windows
    env: {
      ...process.env,
      ...(opts.env ?? {}),
      ...(cmd === "cargo" ? { RUSTFLAGS: rustFlags } : {}),
    },
  });
  if (res.status !== 0) {
    console.error(`\n✗ ${label} 失败（退出码 ${res.status}）`);
    process.exit(res.status ?? 1);
  }
  console.log(`✓ ${label} 完成（${((Date.now() - started) / 1000).toFixed(1)}s）`);
}

// UPX（https://github.com/upx/upx）开源加壳：把 PE 压缩并在运行时自解压到内存，
// 配合 strip + LTO 去掉符号，隐藏字符串/导入表与原始指令布局，增加静态反编译成本。
// 注意：任何本地可执行文件都不存在绝对不可逆的加密，壳用于防止直接反编译与随手提取。
const upxExe = path.join(ROOT, "tools", "upx", "upx.exe");
// 默认不再对程序加壳：UPX 自解压壳是安全软件（360 / 火绒 / Defender）误报的主要来源之一。
// 只有显式设置 ARTKIT_UPX=1 时才启用；正常发布保持裸 PE，降低误报概率。
const useUpx = process.env.ARTKIT_UPX === "1";
function isUpxPacked(file) {
  return existsSync(upxExe) && spawnSync(upxExe, ["-t", file], { stdio: "ignore" }).status === 0;
}
function dropPackedArtifact(file, label) {
  if (!existsSync(file) || useUpx) return;
  if (isUpxPacked(file)) {
    rmSync(file, { force: true });
    console.log(`↷ 移除旧的加壳产物，稍后重新链接为未加壳版本：${label}`);
  }
}
function packExe(file, label) {
  if (!existsSync(file)) {
    console.error(`✗ 找不到待加壳文件：${file}`);
    process.exit(1);
  }
  if (!useUpx) {
    console.log(`↷ 未加壳发布（降低杀毒误报）：${label}`);
    return;
  }
  if (!existsSync(upxExe)) {
    console.error(`✗ 未找到 UPX：${upxExe}（请从 https://github.com/upx/upx/releases 下载 win64 版并放到该位置）`);
    process.exit(1);
  }
  // cargo 在源码未变化时不会重新生成 exe，此时目标文件可能已经是加壳状态，跳过即可。
  if (isUpxPacked(file)) {
    console.log(`↷ 已加壳，跳过：${label}`);
    return;
  }
  const before = statSync(file).size;
  run(`UPX 加壳：${label}`, upxExe, ["--best", "--lzma", file]);
  const after = statSync(file).size;
  console.log(`  ${label}：${(before / 1048576).toFixed(2)} MB → ${(after / 1048576).toFixed(2)} MB`);
}

const t0 = Date.now();

// 若旧产物是加壳版本，先删除，让后面的 cargo 构建重新链接出未加壳的裸 PE。
if (!useUpx) {
  for (const [label, bin] of [
    ["取色器", "artkit-plugin-color-picker.exe"],
    ["找参考", "artkit-plugin-reference-finder.exe"],
    ["参考画布", "artkit-plugin-reference-board.exe"],
    ["素材库", "artkit-plugin-asset-library.exe"],
    ["自动保存", "artkit-plugin-auto-save.exe"],
    ["性能优化", "artkit-plugin-brush-boost.exe"],
  ]) {
    dropPackedArtifact(path.join(ROOT, "target", "release", bin), label);
  }
  dropPackedArtifact(path.join(ROOT, "target", "release", "ArtKit.exe"), "铜锣烧工具箱主程序");
  dropPackedArtifact(path.join(ROOT, "target", "release", "ArtKitSetup.exe"), "安装程序");
}

if (!skipFrontend) {
  run("1/6 构建前端（主程序 UI）", "npm", ["run", "build", "--workspace", "frontend"]);
} else {
  console.log("↷ 跳过前端构建（--skip-frontend）");
  if (!existsSync(path.join(ROOT, "frontend", "dist", "index.html"))) {
    console.error("frontend/dist 不存在，无法跳过前端构建");
    process.exit(1);
  }
}

// Plugin backends first: artkit-app's build script copies the built plugin executables
// into `<target>/<profile>/store/<plugin>/bin/`, so they must already exist when the
// app build runs (separate cargo invocations guarantee that ordering).
// 默认组合：构建并分发「取色器」「找参考」「参考画布」「素材库」五个插件后端（其余源码保留，不进默认发布包）。
run("2/6a 构建插件后端（release）：取色器", "cargo", ["build", "--release", "-p", "artkit-plugin-color-picker"]);
run("2/6b 构建插件后端（release）：找参考", "cargo", ["build", "--release", "-p", "artkit-plugin-reference-finder"]);
run("2/6c 构建插件后端（release）：参考画布", "cargo", ["build", "--release", "-p", "artkit-plugin-reference-board"]);
run("2/6d 构建插件后端（release）：素材库", "cargo", ["build", "--release", "-p", "artkit-plugin-asset-library"]);
run("2/6d2 构建插件后端（release）：自动保存", "cargo", ["build", "--release", "-p", "artkit-plugin-auto-save"]);
run("2/6d3 构建插件后端（release）：性能优化", "cargo", ["build", "--release", "-p", "artkit-plugin-brush-boost"]);
// 所有功能后端默认不加壳（如需旧行为可设 ARTKIT_UPX=1，但会增加杀毒误报）。
for (const [label, bin] of [
  ["取色器", "artkit-plugin-color-picker.exe"],
  ["找参考", "artkit-plugin-reference-finder.exe"],
  ["参考画布", "artkit-plugin-reference-board.exe"],
  ["素材库", "artkit-plugin-asset-library.exe"],
  ["自动保存", "artkit-plugin-auto-save.exe"],
  ["性能优化", "artkit-plugin-brush-boost.exe"],
]) {
  const p = path.join(ROOT, "target", "release", bin);
  if (existsSync(p)) packExe(p, label);
}
// 清空旧商店目录，避免上一版遗留的非默认插件混入发布负载（构建脚本会按默认组合重新填充）。
rmSync(path.join(ROOT, "target", "release", "store"), { recursive: true, force: true });
// Touch build.rs so Cargo always re-runs the app build script and repopulates the store
// (Cargo otherwise skips it when only plugin binaries changed, leaving the store missing).
const buildScript = path.join(ROOT, "src-tauri", "build.rs");
if (existsSync(buildScript)) {
  const now = new Date();
  utimesSync(buildScript, now, now);
}
// `tauri/custom-protocol` embeds frontend/dist (the plain `tauri build` CLI enables it
// automatically; when invoking cargo directly we must request it explicitly, otherwise
// the executable keeps pointing at the Vite dev server).
run("2/6e 构建主程序（release）", "cargo", ["build", "--release", "-p", "artkit-app", "--features", "tauri/custom-protocol"]);
// 默认不加壳（降低杀毒软件误报）；如需加壳请显式设置 ARTKIT_UPX=1。
packExe(path.join(ROOT, "target", "release", "ArtKit.exe"), "铜锣烧工具箱主程序");

run("3/6 打包插件仓库清单（SHA-256）", "node", ["scripts/pack-plugins.mjs", "--profile", "release"]);

run("4/6 生成安装负载（target/payload）", "node", ["scripts/stage-payload.mjs", "--profile", "release"]);

if (!skipInstallerUi) {
  run("5/6 构建安装程序 UI", "npm", ["run", "build", "--workspace", "installer"]);
} else {
  console.log("↷ 跳过安装程序 UI 构建（--skip-installer-ui）");
}

run("6/6 构建安装程序（内嵌负载）", "cargo", ["build", "--release", "-p", "artkit-installer", "--features", "tauri/custom-protocol"]);
// 安装程序内嵌的负载已用 ChaCha20 加密（installer build.rs）；默认不再额外加壳，避免杀毒误报。
const setupExe = path.join(ROOT, "target", "release", "ArtKitSetup.exe");
packExe(setupExe, "安装程序（加密负载）");

const version = JSON.parse(readFileSync(path.join(ROOT, "src-tauri", "tauri.conf.json"), "utf8")).version;
if (!existsSync(setupExe)) {
  console.error(`未找到安装程序产物：${setupExe}`);
  process.exit(1);
}
const distDir = path.join(ROOT, "dist");
mkdirSync(distDir, { recursive: true });
const outExe = path.join(distDir, `ArtKit-Setup-${version}.exe`);
copyFileSync(setupExe, outExe);
const bytes = statSync(outExe).size;
const sha = createHash("sha256").update(readFileSync(outExe)).digest("hex");

console.log("\n══════════════════════════════════════════════");
console.log(`ArtKit ${version} 发布包已生成`);
console.log(`  安装程序：${outExe}`);
console.log(`  文件大小：${(bytes / 1048576).toFixed(2)} MB`);
console.log(`  SHA-256 ：${sha}`);
console.log(`  总耗时  ：${((Date.now() - t0) / 1000).toFixed(1)}s`);
console.log("══════════════════════════════════════════════");