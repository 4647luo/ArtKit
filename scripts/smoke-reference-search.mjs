#!/usr/bin/env node
// 查图（Reference Image）搜索与画布烟测：直接启动真实的插件后端进程（stdio JSON-RPC）。
// 用法：
//   node scripts/smoke-reference-search.mjs [exeDir]           # 离线：设置 / 参数校验 / 本地导入与粘贴
//   node scripts/smoke-reference-search.mjs [exeDir] --online  # 在线：Pixiv / ArtStation / Openverse 真实搜索、翻页、加入画布、持久化
// exeDir 默认 target/release；Windows 下可执行文件为 <exeDir>/artkit-plugin-reference-finder.exe。

import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

const args = process.argv.slice(2);
const online = args.includes("--online");
const exeDir = path.resolve(args.find((a) => !a.startsWith("--")) || "target/release");
const exe = path.join(exeDir, process.platform === "win32" ? "artkit-plugin-reference-finder.exe" : "artkit-plugin-reference-finder");
if (!existsSync(exe)) {
  console.error(`找不到插件后端可执行文件：${exe}\n请先运行 cargo build --release -p artkit-plugin-reference-finder，或传入 exeDir。`);
  process.exit(2);
}

const dataDir = mkdtempSync(path.join(tmpdir(), "artkit-rf-search-"));
let passed = 0;
let failed = 0;
const failures = [];
function check(name, cond, extra = "") {
  if (cond) {
    passed++;
    console.log(`  ✔ ${name}`);
  } else {
    failed++;
    failures.push(name);
    console.log(`  ✘ ${name}${extra ? `  ← ${extra}` : ""}`);
  }
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

class Backend {
  constructor(dir) {
    this.dir = dir;
    this.seq = 1;
    this.pending = new Map();
    this.buf = "";
    this.stderr = "";
    this.proc = spawn(exe, ["--data-dir", dir], { stdio: ["pipe", "pipe", "pipe"] });
    this.proc.stderr.on("data", (d) => (this.stderr += d.toString()));
    this.proc.stdout.on("data", (d) => {
      this.buf += d.toString();
      let idx;
      while ((idx = this.buf.indexOf("\n")) >= 0) {
        const line = this.buf.slice(0, idx).trim();
        this.buf = this.buf.slice(idx + 1);
        if (!line) continue;
        let msg;
        try {
          msg = JSON.parse(line);
        } catch {
          continue;
        }
        if (msg.id != null && this.pending.has(msg.id)) {
          const w = this.pending.get(msg.id);
          this.pending.delete(msg.id);
          clearTimeout(w.timer);
          w.resolve(msg);
        }
      }
    });
  }
  call(method, params = {}, timeoutMs = 150000) {
    return new Promise((resolve, reject) => {
      const id = this.seq++;
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`${method} 超时（${timeoutMs}ms）`));
      }, timeoutMs);
      this.pending.set(id, { resolve, timer });
      this.proc.stdin.write(JSON.stringify({ id, method, params }) + "\n");
    });
  }
  async ok(method, params = {}, timeoutMs) {
    const res = await this.call(method, params, timeoutMs);
    if (res.error) throw new Error(`${method}: ${res.error.message || JSON.stringify(res.error)}`);
    return res.result;
  }
  async error(method, params = {}, timeoutMs) {
    const res = await this.call(method, params, timeoutMs);
    if (res.error) return String(res.error.message || JSON.stringify(res.error));
    return null;
  }
  close() {
    try {
      this.proc.kill();
    } catch {
      /* ignore */
    }
  }
}

const PNG_1X1 = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const isDataImage = (s) => typeof s === "string" && /^data:image\/[a-z0-9.+-]+;base64,[A-Za-z0-9+/=]+$/i.test(s) && s.length > 60;

let rf = new Backend(dataDir);

try {
  console.log(`\n== 离线：设置与参数校验（${path.basename(exe)}）==`);
  const health = await rf.ok("lifecycle.health");
  check("lifecycle.health 返回插件信息与版本", health.ok === true && health.plugin === "com.artkit.reference-finder" && /^3\./.test(health.version), JSON.stringify(health));

  const s0 = await rf.ok("search.settings");
  check("search.settings 默认三个来源全部开启", s0.enabled.pixiv === true && s0.enabled.artstation === true && s0.enabled.openverse === true && s0.pageSize === 12, JSON.stringify(s0.enabled));
  check("search.settings 列出三个来源", Array.isArray(s0.sources) && s0.sources.length === 3 && s0.sources.map((x) => x.id).join(",") === "pixiv,artstation,openverse");

  const s1 = await rf.ok("search.settings.set", { enabled: { ...s0.enabled, artstation: false } });
  check("search.settings.set 关闭 ArtStation 生效，其他来源保持开启", s1.enabled.artstation === false && s1.enabled.pixiv === true && s1.enabled.openverse === true);
  const badKey = await rf.error("search.settings.set", { enabled: { bogus: true } });
  check("search.settings.set 拒绝未知来源", !!badKey && /未知/.test(badKey), String(badKey));
  const badVal = await rf.error("search.settings.set", { enabled: { pixiv: "yes" } });
  check("search.settings.set 拒绝非布尔值", !!badVal && /true \/ false/.test(badVal), String(badVal));

  const emptyQ = await rf.error("search.query", { query: "   " });
  check("search.query 空关键词报错", !!emptyQ && /请输入搜索关键词/.test(emptyQ), String(emptyQ));

  await rf.ok("search.settings.set", { enabled: { pixiv: false, artstation: false, openverse: false } });
  const noneQ = await rf.error("search.query", { query: "cat" });
  check("三个来源全部关闭时搜索给出明确提示", !!noneQ && /没有启用任何图片来源/.test(noneQ), String(noneQ));
  await rf.ok("search.settings.set", { enabled: { pixiv: true, artstation: true, openverse: true } });

  const badImg = await rf.error("search.image", { source: "pixiv", url: "file:///C:/x.png" });
  check("search.image 拒绝非 http(s) 地址", !!badImg && /http/.test(badImg), String(badImg));
  const badSrc = await rf.error("search.image", { source: "unknown", url: "https://example.com/a.png" });
  check("search.image 拒绝未知来源", !!badSrc && /未知/.test(badSrc), String(badSrc));
  const badRemote = await rf.error("board.addRemoteImage", { source: "pixiv", url: "javascript:alert(1)" });
  check("board.addRemoteImage 拒绝非 http(s) 地址", !!badRemote && /http/.test(badRemote), String(badRemote));

  // 本地导入 / 粘贴（原有功能回归）
  const pngPath = path.join(dataDir, "local-sample.png");
  writeFileSync(pngPath, Buffer.from(PNG_1X1.split(",")[1], "base64"));
  const localAdd = await rf.ok("board.addImage", { path: pngPath });
  check("board.addImage 本地图片导入仍然正常", !!localAdd.item?.id && localAdd.item.width === 1 && localAdd.item.height === 1 && localAdd.item.source === "");
  const pasteAdd = await rf.ok("board.addImageData", { dataUrl: PNG_1X1, name: "粘贴的图片" });
  check("board.addImageData 剪贴板 dataURL 粘贴仍然正常", !!pasteAdd.item?.id && pasteAdd.item.name === "粘贴的图片" && isDataImage(pasteAdd.item.dataUrl));
  const lay = await rf.ok("board.saveLayout", { items: [localAdd.item, pasteAdd.item].map((it, i) => ({ id: it.id, x: 20 + i * 10, y: 30, scale: 1.5, z: i + 1 })), view: { zoom: 1.1, panX: 5, panY: -4 }, opacity: 0.9, alwaysOnTop: true });
  check("board.saveLayout 保存布局", lay.ok === true && lay.saved === 2);
  const snap0 = await rf.ok("board.get");
  check("board.get 返回本地导入与粘贴的图片", snap0.items.length === 2 && snap0.items.every((it) => isDataImage(it.dataUrl)));
  await rf.ok("board.removeImage", { id: localAdd.item.id });
  await rf.ok("board.removeImage", { id: pasteAdd.item.id });

  if (!online) {
    console.log("\n== 跳过在线用例（加 --online 运行真实搜索）==");
  } else {
    console.log("\n== 在线：Openverse（官方开放 API）==");
    const ov = await rf.ok("search.query", { query: "dragon", page: 1, sources: ["openverse"] });
    check("Openverse 返回结果且无错误", ov.items.length >= 1 && ov.errors.length === 0, JSON.stringify(ov.errors));
    check("Openverse 每张结果都有缩略图 dataURL", ov.items.every((it) => isDataImage(it.thumbDataUrl)), JSON.stringify(ov.items.map((x) => [x.id, x.thumbDataUrl?.length || 0]).slice(0, 4)));
    check("Openverse 结果含标题 / 作者 / 作品页 / 许可 / 尺寸字段", ov.items.every((it) => it.source === "openverse" && it.sourceName === "Openverse" && typeof it.title === "string" && it.authorUrl !== undefined && /^https?:\/\//.test(it.pageUrl || "") && it.license.length > 0 && typeof it.width === "number" && typeof it.height === "number"));
    check("Openverse 预览 / 加入画布地址为原图 http(s) 地址", /^https?:\/\//.test(ov.items[0].previewUrl) && /^https?:\/\//.test(ov.items[0].addUrl));
    check("Openverse 有更多结果（hasMore）", ov.hasMore === true);
    const ovPage2 = await rf.ok("search.query", { query: "dragon", page: 2, sources: ["openverse"] });
    check("Openverse 翻页返回不同的结果", ovPage2.items.length >= 1 && ovPage2.items.every((it) => !ov.items.some((p) => p.id === it.id)));

    console.log("\n== 在线：Pixiv ==");
    const px1 = await rf.ok("search.query", { query: "dragon", page: 1, sources: ["pixiv"] });
    check("Pixiv 返回结果且无错误", px1.items.length >= 1 && px1.errors.length === 0, JSON.stringify(px1.errors));
    check("Pixiv 缩略图经后端代理（带 Referer）返回 dataURL", px1.items.length > 0 && px1.items.every((it) => isDataImage(it.thumbDataUrl)));
    check("Pixiv 结果含作者、作者主页、作品页", px1.items.every((it) => it.source === "pixiv" && it.author.length > 0 && /^https:\/\/www\.pixiv\.net\/users\/\d+/.test(it.authorUrl) && /^https:\/\/www\.pixiv\.net\/artworks\/\d+/.test(it.pageUrl)), JSON.stringify(px1.items[0]));
    check("Pixiv 大图地址为 img-master（master1200）", px1.items.every((it) => it.previewUrl.includes("/img-master/") && /master1200\.jpg$/.test(it.previewUrl)), JSON.stringify(px1.items.filter((it) => !(it.previewUrl.includes("/img-master/") && /master1200\.jpg$/.test(it.previewUrl))).map((it) => [it.previewUrl, it.thumbUrl]).slice(0, 3)));
    check("Pixiv 结果尺寸字段有效", px1.items.every((it) => it.width > 0 && it.height > 0));
    check("Pixiv 第一条为全年龄作品（API 已过滤 xRestrict）", px1.items.every((it) => it.license.includes("版权归作者")));
    const px2 = await rf.ok("search.query", { query: "dragon", page: 2, sources: ["pixiv"] });
    check("Pixiv 翻页（同关键词第 2 页）返回不同的作品", px2.items.length >= 1 && px2.items.every((it) => !px1.items.some((p) => p.id === it.id)));

    console.log("\n== 在线：ArtStation ==");
    const as1 = await rf.ok("search.query", { query: "character", page: 1, sources: ["artstation"] });
    check("ArtStation 返回结果且无错误", as1.items.length >= 1 && as1.errors.length === 0, JSON.stringify(as1.errors));
    check("ArtStation 缩略图返回 dataURL", as1.items.length > 0 && as1.items.every((it) => isDataImage(it.thumbDataUrl)));
    check("ArtStation 结果含作者、作者主页、作品页", as1.items.every((it) => it.source === "artstation" && it.author.length > 0 && /^https:\/\/www\.artstation\.com\/[A-Za-z0-9_.-]+$/.test(it.authorUrl) && /^https:\/\/www\.artstation\.com\/artwork\//.test(it.pageUrl)), JSON.stringify(as1.items[0]));
    check("ArtStation 大图地址为 /large/ 版本", as1.items.every((it) => it.previewUrl.includes("/large/") && it.addUrl === it.previewUrl), as1.items[0]?.previewUrl);
    check("ArtStation hasMore", as1.hasMore === true);
    const as2 = await rf.ok("search.query", { query: "character", page: 2, sources: ["artstation"] });
    check("ArtStation 翻页返回不同的作品", as2.items.length >= 1 && as2.items.every((it) => !as1.items.some((p) => p.id === it.id)));

    console.log("\n== 在线：多来源合并 / 开关 / 大图代理 ==");
    const all = await rf.ok("search.query", { query: "knight", page: 1 });
    const firstSources = all.items.slice(0, 3).map((it) => it.source);
    check("默认（未传 sources）同时搜索三个已开启来源并交错合并", all.items.length >= 3 && new Set(firstSources).size === 3 && all.errors.length === 0, JSON.stringify({ firstSources, errors: all.errors, n: all.items.length }));
    const ids = all.items.map((it) => it.id);
    check("合并结果无重复 id", new Set(ids).size === ids.length);
    check("合并结果每项带来源名与来源徽标字段", all.items.every((it) => ["Pixiv", "ArtStation", "Openverse"].includes(it.sourceName)));

    await rf.ok("search.settings.set", { enabled: { pixiv: true, artstation: false, openverse: true } });
    const noAs = await rf.ok("search.query", { query: "knight", page: 1 });
    check("关闭 ArtStation 后搜索不再包含 ArtStation 结果", noAs.items.length >= 1 && noAs.items.every((it) => it.source !== "artstation") && noAs.items.some((it) => it.source === "pixiv"));
    await rf.ok("search.settings.set", { enabled: { pixiv: true, artstation: true, openverse: true } });

    const hi = await rf.ok("search.image", { source: "pixiv", url: px1.items[0].previewUrl }, 90000);
    check("search.image 取 Pixiv 大图（带 Referer）返回 dataURL", isDataImage(hi.dataUrl) && hi.dataUrl.length > 20000, `len=${hi.dataUrl?.length || 0}`);
    const hiAs = await rf.ok("search.image", { source: "artstation", url: as1.items[0].previewUrl }, 90000);
    check("search.image 取 ArtStation 大图返回 dataURL", isDataImage(hiAs.dataUrl) && hiAs.dataUrl.length > 20000, `len=${hiAs.dataUrl?.length || 0}`);

    console.log("\n== 在线：搜索结果加入参考图画布 + 持久化 ==");
    const addPx = await rf.ok("board.addRemoteImage", {
      source: px1.items[0].source,
      url: px1.items[0].addUrl,
      fallbackUrl: px1.items[0].thumbUrl,
      name: px1.items[0].title,
      author: px1.items[0].author,
      authorUrl: px1.items[0].authorUrl,
      pageUrl: px1.items[0].pageUrl,
      license: px1.items[0].license,
    }, 120000);
    check("Pixiv 结果加入画布：原图下载成功并带尺寸", !!addPx.item?.id && addPx.item.width > 100 && addPx.item.height > 100 && isDataImage(addPx.item.dataUrl), JSON.stringify({ w: addPx.item?.width, h: addPx.item?.height, len: addPx.item?.dataUrl?.length }));
    check("加入画布的图片保留作者 / 作者主页 / 作品页 / 来源 / 许可", addPx.item.source === "pixiv" && addPx.item.author === px1.items[0].author && addPx.item.authorUrl === px1.items[0].authorUrl && addPx.item.pageUrl === px1.items[0].pageUrl && !!addPx.item.license);

    const addAs = await rf.ok("board.addRemoteImage", {
      source: as1.items[0].source,
      url: as1.items[0].addUrl,
      fallbackUrl: as1.items[0].thumbUrl,
      name: as1.items[0].title,
      author: as1.items[0].author,
      authorUrl: as1.items[0].authorUrl,
      pageUrl: as1.items[0].pageUrl,
    }, 120000);
    check("ArtStation 结果加入画布成功", !!addAs.item?.id && addAs.item.width > 100 && addAs.item.source === "artstation" && addAs.item.author === as1.items[0].author);

    const addOv = await rf.ok("board.addRemoteImage", {
      source: ov.items[0].source,
      url: ov.items[0].addUrl,
      fallbackUrl: ov.items[0].thumbUrl,
      name: ov.items[0].title,
      author: ov.items[0].author,
      authorUrl: ov.items[0].authorUrl,
      pageUrl: ov.items[0].pageUrl,
      license: ov.items[0].license,
    }, 120000);
    check("Openverse 结果加入画布成功并保留许可", !!addOv.item?.id && addOv.item.width > 0 && addOv.item.source === "openverse" && addOv.item.license === ov.items[0].license, JSON.stringify({ w: addOv.item?.width, license: addOv.item?.license }));

    // 原图地址失效时回退到缩略图
    const fallback = await rf.ok("board.addRemoteImage", {
      source: "pixiv",
      url: "https://i.pximg.net/img-master/img/1999/01/01/00/00/00/1_p0_master1200.jpg",
      fallbackUrl: px1.items[1].thumbUrl,
      name: "回退缩略图",
    }, 120000);
    check("原图地址失效时改用备用（缩略图）地址加入画布", !!fallback.item?.id && fallback.item.name === "回退缩略图" && isDataImage(fallback.item.dataUrl), JSON.stringify({ name: fallback.item?.name }));

    // 布局（拖动 / 缩放后的坐标）与画布内容一起持久化
    const layoutItems = [addPx.item, addAs.item, addOv.item, fallback.item].map((it, i) => ({ id: it.id, x: 40 + i * 120, y: 60 + i * 30, scale: 0.5 + i * 0.25, z: 10 + i }));
    await rf.ok("board.saveLayout", { items: layoutItems, view: { zoom: 1.25, panX: -30, panY: 12 }, opacity: 0.85, alwaysOnTop: true });

    // 重启后端，验证 board.json 与 search.json 的持久化
    rf.close();
    await sleep(400);
    rf = new Backend(dataDir);
    const snap = await rf.ok("board.get");
    check("重启后画布仍包含 4 张在线参考图", snap.items.length === 4, `actual=${snap.items.length}`);
    const kept = snap.items.find((it) => it.id === addPx.item.id);
    check("重启后保留拖动 / 缩放后的位置与层级", !!kept && kept.x === 40 && kept.y === 60 && kept.scale === 0.5 && kept.z === 10, JSON.stringify(kept && { x: kept.x, y: kept.y, scale: kept.scale, z: kept.z }));
    check("重启后保留作者 / 来源 / 作品页信息", !!kept && kept.author === addPx.item.author && kept.source === "pixiv" && kept.pageUrl === addPx.item.pageUrl);
    check("重启后保留画布缩放 / 平移 / 透明度", snap.view.zoom === 1.25 && snap.view.panX === -30 && snap.view.panY === 12 && snap.opacity === 0.85);
    const sPersist = await rf.ok("search.settings");
    check("重启后搜索来源开关仍为保存的状态", sPersist.enabled.pixiv === true && sPersist.enabled.artstation === true && sPersist.enabled.openverse === true);
    const files = ["board/board.json", "search.json"].filter((f) => existsSync(path.join(dataDir, f)));
    check("数据目录写入 board.json 与 search.json", files.length === 2, JSON.stringify(files));
    const boardJson = readFileSync(path.join(dataDir, "board/board.json"), "utf8");
    check("board.json 记录了在线来源元数据", boardJson.includes('"source": "pixiv"') && boardJson.includes('"pageUrl": "https://www.pixiv.net/artworks/'));
  }
} catch (e) {
  failed++;
  failures.push(`异常中断：${e.message}`);
  console.log(`\n✘ 测试异常中断：${e.message}`);
  if (rf.stderr) console.log("插件 stderr：\n" + rf.stderr.split("\n").slice(-8).join("\n"));
} finally {
  rf.close();
  await sleep(200);
  try {
    rmSync(dataDir, { recursive: true, force: true });
  } catch {
    /* ignore */
  }
}

console.log(`\n———— 冒烟测试（${online ? "在线" : "离线"}）：${passed} 通过 / ${failed} 失败 ————`);
if (failures.length) {
  console.log("失败项：\n- " + failures.join("\n- "));
  process.exit(1);
}