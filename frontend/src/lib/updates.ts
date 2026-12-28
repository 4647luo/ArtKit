// GitHub Release 版本更新检查：只读公开仓库的最新正式版信息，不后台常驻轮询。
// 由前端通过宿主 `fetch_public_text` 拉取 JSON（避免 CORS 与 WebView 限制）。

import { api, errText } from "@/lib/api";

export const GITHUB_OWNER = "4647luo";
export const GITHUB_REPO = "ArtKit";
export const GITHUB_REPO_URL = `https://github.com/${GITHUB_OWNER}/${GITHUB_REPO}`;
export const GITHUB_RELEASES_URL = `${GITHUB_REPO_URL}/releases`;
export const GITHUB_LATEST_RELEASE_API = `https://api.github.com/repos/${GITHUB_OWNER}/${GITHUB_REPO}/releases/latest`;
export const UPDATE_SKIP_KEY = "artkit.update.skippedVersion";

export interface UpdateRelease {
  /** 去掉前缀 v 的版本号，如 0.6.1 */
  version: string;
  tagName: string;
  title: string;
  notes: string;
  releaseUrl: string;
  publishedAt: string | null;
  /** 优先选择 Windows 安装包资源（.exe / .msi），没有则为 null */
  downloadUrl: string | null;
  assetName: string | null;
  prerelease: boolean;
}

export interface UpdateCheckResult {
  status: "available" | "latest" | "none" | "error";
  currentVersion: string;
  checkedAt: number;
  message: string;
  release?: UpdateRelease;
}

type ParsedVersion = {
  parts: number[];
  pre: string;
};

export function normalizeVersion(raw: string): string {
  const s = String(raw ?? "")
    .trim()
    .replace(/^v/i, "")
    .split("+")[0];
  return s || "0.0.0";
}

function parseVersion(raw: string): ParsedVersion {
  const cleaned = normalizeVersion(raw);
  const dash = cleaned.indexOf("-");
  const core = dash >= 0 ? cleaned.slice(0, dash) : cleaned;
  const pre = dash >= 0 ? cleaned.slice(dash + 1).toLowerCase() : "";
  const parts = core.split(".").map((piece) => {
    const n = parseInt(piece.replace(/[^\d].*$/, ""), 10);
    return Number.isFinite(n) ? n : 0;
  });
  while (parts.length < 3) parts.push(0);
  return { parts, pre };
}

/** 返回 >0 表示 a 比 b 新，0 相等，<0 表示 a 比 b 旧。 */
export function compareVersions(a: string, b: string): number {
  const va = parseVersion(a);
  const vb = parseVersion(b);
  const len = Math.max(va.parts.length, vb.parts.length);
  for (let i = 0; i < len; i++) {
    const x = va.parts[i] ?? 0;
    const y = vb.parts[i] ?? 0;
    if (x !== y) return x > y ? 1 : -1;
  }
  if (va.pre === vb.pre) return 0;
  // 正式版高于同号预发布版（0.6.1 > 0.6.1-beta）。
  if (!va.pre) return 1;
  if (!vb.pre) return -1;
  return va.pre > vb.pre ? 1 : -1;
}

export function isNewerVersion(candidate: string, current: string): boolean {
  return compareVersions(candidate, current) > 0;
}

function assetScore(name: string): number {
  const n = name.toLowerCase();
  const isInstaller = /setup|installer|install|安装/.test(n);
  if (n.endsWith(".exe")) return isInstaller ? 4 : 3;
  if (n.endsWith(".msi")) return isInstaller ? 2 : 1;
  return 0;
}

export function parseLatestRelease(raw: string): UpdateRelease | null {
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!data || typeof data !== "object") return null;
  const obj = data as Record<string, unknown>;
  if (obj.draft === true) return null;
  const tagName = typeof obj.tag_name === "string" ? obj.tag_name.trim() : "";
  const title = typeof obj.name === "string" ? obj.name.trim() : "";
  if (!tagName && !title) return null;
  const version = normalizeVersion(tagName || title);
  if (!version || version === "0.0.0") return null;

  const assets: Array<{ name: string; url: string; score: number }> = [];
  if (Array.isArray(obj.assets)) {
    for (const item of obj.assets) {
      if (!item || typeof item !== "object") continue;
      const a = item as Record<string, unknown>;
      const name = typeof a.name === "string" ? a.name : "";
      const url = typeof a.browser_download_url === "string" ? a.browser_download_url : "";
      const score = assetScore(name);
      if (name && url && score > 0) assets.push({ name, url, score });
    }
  }
  assets.sort((x, y) => y.score - x.score || x.name.localeCompare(y.name));
  const best = assets[0] ?? null;

  return {
    version,
    tagName: tagName || `v${version}`,
    title: title || `铜锣烧工具箱 v${version}`,
    notes: typeof obj.body === "string" ? obj.body.trim() : "",
    releaseUrl: typeof obj.html_url === "string" && obj.html_url ? obj.html_url : GITHUB_RELEASES_URL,
    publishedAt: typeof obj.published_at === "string" ? obj.published_at : null,
    downloadUrl: best?.url ?? null,
    assetName: best?.name ?? null,
    prerelease: obj.prerelease === true,
  };
}

export async function checkForUpdates(
  currentVersion: string,
  fetchText: (url: string) => Promise<string> = api.fetchPublicText,
): Promise<UpdateCheckResult> {
  const checkedAt = Date.now();
  try {
    const raw = await fetchText(GITHUB_LATEST_RELEASE_API);
    const release = parseLatestRelease(raw);
    if (!release) {
      return {
        status: "none",
        currentVersion: normalizeVersion(currentVersion),
        checkedAt,
        message: "GitHub 仓库还没有可用的正式版本",
      };
    }
    if (isNewerVersion(release.version, currentVersion)) {
      return {
        status: "available",
        currentVersion: normalizeVersion(currentVersion),
        checkedAt,
        message: `发现新版本 v${release.version}`,
        release,
      };
    }
    return {
      status: "latest",
      currentVersion: normalizeVersion(currentVersion),
      checkedAt,
      message: `当前已是最新版本 v${normalizeVersion(currentVersion)}`,
      release,
    };
  } catch (e) {
    const msg = errText(e);
    if (/404|not\s*found|没有发布/i.test(msg)) {
      return {
        status: "none",
        currentVersion: normalizeVersion(currentVersion),
        checkedAt,
        message: "GitHub 仓库还没有发布版本",
      };
    }
    return {
      status: "error",
      currentVersion: normalizeVersion(currentVersion),
      checkedAt,
      message: `检查更新失败：${msg}`,
    };
  }
}

export function loadSkippedVersion(): string {
  try {
    return (localStorage.getItem(UPDATE_SKIP_KEY) ?? "").trim();
  } catch {
    return "";
  }
}

export function saveSkippedVersion(version: string) {
  try {
    localStorage.setItem(UPDATE_SKIP_KEY, normalizeVersion(version));
  } catch {
    /* ignore */
  }
}

export function updateDownloadTarget(release: UpdateRelease): string {
  return release.downloadUrl || release.releaseUrl || GITHUB_RELEASES_URL;
}

export function formatReleaseDate(iso: string | null): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}