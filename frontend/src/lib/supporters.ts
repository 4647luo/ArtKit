// 赞赏名单解析与本地缓存：支持「月度榜 + 总榜」两种排名。
// 数据可由表格维护后导出 CSV/TSV，或直接放 JSON；软件打开赞赏页时从 GitHub 同步一次。
//
// 推荐表格列（CSV / TSV）：
//   1) 流水表：昵称,金额,日期            → 自动汇总总榜；月度榜取数据中最近一个月的记录
//   2) 榜单表：榜单,排名,昵称,金额,月份    → 榜单填「月度」或「总榜」
// 同时兼容仅名字的 TXT / JSON 数组（总榜显示为感谢支持，不显示金额）。

export const SUPPORTERS_URL_KEY = "artkit.supporters.url";
export const SUPPORTERS_CACHE_KEY = "artkit.supporters.cache";
export const SUPPORTERS_MAX = 500;

export const DEFAULT_SUPPORTERS_URL = "https://cdn.jsdelivr.net/gh/4647luo/ArtKit@main/supporters.csv";
export const SUPPORTERS_FALLBACK_URL = "https://raw.githubusercontent.com/4647luo/ArtKit/main/supporters.csv";
// 国内可访问的镜像地址：按顺序尝试，任意一个成功即停止；自定义链接仍只用用户自己的地址。
export const SUPPORTERS_MIRROR_URLS = [
  "https://fastly.jsdelivr.net/gh/4647luo/ArtKit@main/supporters.csv",
  DEFAULT_SUPPORTERS_URL,
  "https://gcore.jsdelivr.net/gh/4647luo/ArtKit@main/supporters.csv",
  "https://testingcf.jsdelivr.net/gh/4647luo/ArtKit@main/supporters.csv",
  "https://gh-proxy.com/https://raw.githubusercontent.com/4647luo/ArtKit/main/supporters.csv",
  SUPPORTERS_FALLBACK_URL,
];

export type SupporterEntry = {
  name: string;
  /** 金额（元）；仅名单没有金额时为 null，显示为「感谢支持」。 */
  amount: number | null;
};

export type SupporterBoards = {
  /** 月度榜对应的月份 YYYY-MM；无月份信息时为 null。 */
  latestMonth: string | null;
  monthly: SupporterEntry[];
  total: SupporterEntry[];
};

export type SupporterCache = {
  url: string;
  names: string[];
  boards: SupporterBoards;
  updatedAt: number;
};

type BoardKind = "monthly" | "total" | "";

type RawRow = {
  name: string;
  amount: number | null;
  month: string | null;
  board: BoardKind;
  rank: number | null;
  order: number;
};

function cleanName(v: unknown): string {
  if (typeof v !== "string" && typeof v !== "number") return "";
  let s = String(v)
    .replace(/[\u0000-\u001f\u007f]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  if ((s.startsWith('"') && s.endsWith('"')) || (s.startsWith("'") && s.endsWith("'"))) {
    s = s.slice(1, -1).trim();
  }
  if (!s) return "";
  return s.length > 48 ? s.slice(0, 48) : s;
}

function isHeaderName(s: string): boolean {
  return /^(姓名|昵称|名字|名称|支持者|赞赏人|赞赏人员|赞赏者|捐赠人|捐赠者|赞助人|用户|用户名|序号|id|name|nickname|supporter|donor)$/i.test(s.trim());
}

function round2(n: number): number {
  return Math.round(n * 100) / 100;
}

export function emptyBoards(): SupporterBoards {
  return { latestMonth: null, monthly: [], total: [] };
}

export function boardsFromFlatNames(names: string[]): SupporterBoards {
  const clean: string[] = [];
  const seen = new Set<string>();
  for (const n of names) {
    const name = cleanName(n);
    const key = name.toLocaleLowerCase();
    if (!name || seen.has(key)) continue;
    seen.add(key);
    clean.push(name);
    if (clean.length >= SUPPORTERS_MAX) break;
  }
  return {
    latestMonth: null,
    monthly: [],
    total: clean.map((name) => ({ name, amount: null })),
  };
}

function parseAmount(raw: unknown): number | null {
  if (typeof raw === "number") return Number.isFinite(raw) && raw >= 0 ? round2(raw) : null;
  if (typeof raw !== "string") return null;
  let s = raw.trim();
  if (!s) return null;
  s = s
    .replace(/[¥￥,，\s]/g, "")
    .replace(/(人民币|RMB|CNY|元|rmb|cny)$/i, "");
  if (!s) return null;
  const m = s.match(/-?\d+(?:\.\d+)?/);
  if (!m) return null;
  const n = Number(m[0]);
  if (!Number.isFinite(n) || n < 0) return null;
  return round2(n);
}

function parseMonth(raw: unknown): string | null {
  if (typeof raw !== "string" && typeof raw !== "number") return null;
  const s = String(raw).trim();
  if (!s) return null;
  let m = s.match(/(\d{4})\s*[年\-/. ]\s*(\d{1,2})/);
  if (m) {
    const mo = Number(m[2]);
    if (mo >= 1 && mo <= 12) return `${m[1]}-${String(mo).padStart(2, "0")}`;
  }
  m = s.match(/^(\d{4})(\d{2})(?:\d{2})?$/);
  if (m) {
    const mo = Number(m[2]);
    if (mo >= 1 && mo <= 12) return `${m[1]}-${String(mo).padStart(2, "0")}`;
  }
  m = s.match(/^(\d{1,2})\s*月$/);
  if (m) {
    const mo = Number(m[1]);
    if (mo >= 1 && mo <= 12) {
      const y = new Date().getFullYear();
      return `${y}-${String(mo).padStart(2, "0")}`;
    }
  }
  return null;
}

function parseBoardKind(raw: unknown): BoardKind {
  if (typeof raw !== "string") return "";
  const s = raw.trim().toLowerCase();
  if (!s) return "";
  if (/月|month/.test(s)) return "monthly";
  if (/总|累计|all|total|overall/.test(s)) return "total";
  return "";
}

function parseRank(raw: unknown): number | null {
  if (typeof raw === "number" && Number.isFinite(raw)) return raw;
  if (typeof raw !== "string") return null;
  const m = raw.match(/\d+/);
  if (!m) return null;
  const n = Number(m[0]);
  return Number.isFinite(n) ? n : null;
}

function sortEntries(entries: SupporterEntry[]): SupporterEntry[] {
  // 赞赏榜直接按表格（或 JSON 数组）的原始顺序展示：表格本身已从高到低排列，
  // 不再按金额二次排序，也不使用排名列改写顺序。
  return entries;
}

function aggregateRows(rows: RawRow[]): SupporterEntry[] {
  const map = new Map<string, { name: string; sum: number; hasAmount: boolean; order: number }>();
  for (const row of rows) {
    const name = cleanName(row.name);
    if (!name) continue;
    const key = name.toLocaleLowerCase();
    const cur = map.get(key);
    if (!cur) {
      map.set(key, { name, sum: row.amount ?? 0, hasAmount: row.amount != null, order: row.order });
    } else if (row.amount != null) {
      cur.sum += row.amount;
      cur.hasAmount = true;
    }
  }
  const entries: SupporterEntry[] = [];
  for (const v of map.values()) {
    entries.push({ name: v.name, amount: v.hasAmount ? round2(v.sum) : null });
    if (entries.length >= SUPPORTERS_MAX) break;
  }
  return sortEntries(entries);
}

function buildBoardsFromRows(rows: RawRow[], forcedMonth?: string | null): SupporterBoards {
  if (rows.length === 0) return emptyBoards();
  const hasExplicitBoard = rows.some((r) => r.board === "monthly" || r.board === "total");

  if (hasExplicitBoard) {
    const monthlyRows = rows.filter((r) => r.board === "monthly");
    const totalRows = rows.filter((r) => r.board === "total" || r.board === "");
    let latestMonth = forcedMonth ?? null;
    if (!latestMonth && monthlyRows.length > 0) {
      const months = monthlyRows.map((r) => r.month).filter((m): m is string => !!m).sort();
      latestMonth = months.length ? months[months.length - 1] : null;
    }
    let pickedMonthly = monthlyRows;
    if (latestMonth) {
      const matched = monthlyRows.filter((r) => r.month === latestMonth);
      if (matched.length > 0) pickedMonthly = matched;
    }
    const total = aggregateRows(totalRows.length > 0 ? totalRows : rows.filter((r) => r.board !== "monthly"));
    return { latestMonth, monthly: aggregateRows(pickedMonthly), total };
  }

  const months = rows.map((r) => r.month).filter((m): m is string => !!m).sort();
  const latestMonth = forcedMonth ?? (months.length ? months[months.length - 1] : null);
  const monthlyRows = latestMonth ? rows.filter((r) => r.month === latestMonth) : [];
  return {
    latestMonth,
    monthly: aggregateRows(monthlyRows),
    total: aggregateRows(rows),
  };
}

function rowFromObject(
  item: Record<string, unknown>,
  order: number,
  forcedBoard: BoardKind = "",
): RawRow | null {
  let name = "";
  for (const key of ["name", "nickname", "nick", "displayName", "user", "title", "昵称", "姓名", "名字", "支持者", "捐赠人", "赞助人"]) {
    name = cleanName(item[key]);
    if (name) break;
  }
  if (!name) return null;
  let amount: number | null = null;
  for (const key of ["amount", "money", "price", "total", "value", "金额", "数额", "打赏金额", "捐赠金额", "赞助金额"]) {
    if (key in item) {
      amount = parseAmount(item[key]);
      if (amount != null) break;
    }
  }
  let month: string | null = null;
  for (const key of ["month", "period", "date", "time", "datetime", "月份", "日期", "时间", "捐赠日期", "捐赠时间", "赞赏日期"]) {
    if (key in item) {
      month = parseMonth(item[key]);
      if (month) break;
    }
  }
  let board: BoardKind = forcedBoard;
  if (!board) {
    for (const key of ["board", "group", "type", "category", "榜单", "类型", "分类", "类别"]) {
      const k = parseBoardKind(item[key]);
      if (k) {
        board = k;
        break;
      }
    }
  }
  let rank: number | null = null;
  for (const key of ["rank", "ranking", "no", "排名", "名次", "序号"]) {
    if (key in item) {
      rank = parseRank(item[key]);
      if (rank != null) break;
    }
  }
  return { name, amount, month, board, rank, order };
}

function rowsFromJsonArray(items: unknown[], forcedBoard: BoardKind = ""): RawRow[] {
  const rows: RawRow[] = [];
  let order = 0;
  for (const item of items) {
    if (typeof item === "string" || typeof item === "number") {
      const name = cleanName(item);
      if (name) rows.push({ name, amount: null, month: null, board: forcedBoard, rank: null, order: order++ });
    } else if (item && typeof item === "object") {
      const row = rowFromObject(item as Record<string, unknown>, order++, forcedBoard);
      if (row) rows.push(row);
    }
  }
  return rows;
}

function parseJsonBoards(raw: string): SupporterBoards | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith("[") && !trimmed.startsWith("{")) return null;
  let data: unknown;
  try {
    data = JSON.parse(trimmed);
  } catch {
    return null;
  }
  if (Array.isArray(data)) {
    return buildBoardsFromRows(rowsFromJsonArray(data));
  }
  if (!data || typeof data !== "object") return null;
  const obj = data as Record<string, unknown>;

  const findArray = (keys: string[]): unknown[] | null => {
    for (const k of keys) {
      if (Array.isArray(obj[k])) return obj[k] as unknown[];
    }
    // 大小写不敏感兜底
    for (const [key, value] of Object.entries(obj)) {
      if (!Array.isArray(value)) continue;
      const lower = key.toLowerCase();
      if (keys.some((k) => k.toLowerCase() === lower)) return value;
    }
    return null;
  };

  const monthlyArr = findArray(["monthly", "monthlyRanking", "monthRanking", "月度", "月度榜", "月榜"]);
  const totalArr = findArray(["total", "totalRanking", "allTime", "overall", "all", "总榜", "总计", "累计", "累计榜"]);
  if (monthlyArr || totalArr) {
    const monthlyRows = monthlyArr ? rowsFromJsonArray(monthlyArr, "monthly") : [];
    const totalRows = totalArr ? rowsFromJsonArray(totalArr, "total") : [];
    const monthValue = obj.month ?? obj.latestMonth ?? obj["月份"] ?? obj["月度"];
    const forcedMonth = typeof monthValue === "string" ? parseMonth(monthValue) : null;
    const monthly = aggregateRows(monthlyRows);
    const total = aggregateRows(totalRows);
    return {
      latestMonth: forcedMonth ?? (monthlyRows.map((r) => r.month).filter(Boolean).sort().pop() ?? null),
      monthly,
      total,
    };
  }

  for (const k of ["supporters", "names", "list", "data", "records", "items", "donations", "rows", "赞赏名单", "名单"]) {
    if (Array.isArray(obj[k])) return buildBoardsFromRows(rowsFromJsonArray(obj[k] as unknown[]));
  }
  if (obj.data && typeof obj.data === "object" && !Array.isArray(obj.data)) {
    return parseJsonBoards(JSON.stringify(obj.data));
  }
  // 兼容 {"张三": 10, "李四": 20} 这种简单映射：数字作为金额。
  const rows: RawRow[] = [];
  let order = 0;
  for (const [k, v] of Object.entries(obj)) {
    const name = cleanName(k);
    if (!name) continue;
    const amount = typeof v === "number" ? parseAmount(v) : null;
    rows.push({ name, amount, month: null, board: "", rank: null, order: order++ });
  }
  return rows.length ? buildBoardsFromRows(rows) : null;
}

function detectDelimiter(line: string): string {
  const candidates = ["\t", ",", "，", ";", "；"];
  let best = ",";
  let max = 0;
  for (const d of candidates) {
    let count = 0;
    let inQuotes = false;
    for (const ch of line) {
      if (ch === '"') inQuotes = !inQuotes;
      else if (!inQuotes && ch === d) count++;
    }
    if (count > max) {
      max = count;
      best = d;
    }
  }
  return best;
}

function splitTableLine(line: string, delim: string): string[] {
  const out: string[] = [];
  let cur = "";
  let inQuotes = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (inQuotes) {
      if (ch === '"') {
        if (line[i + 1] === '"') {
          cur += '"';
          i++;
        } else {
          inQuotes = false;
        }
      } else {
        cur += ch;
      }
    } else if (ch === '"') {
      inQuotes = true;
    } else if (ch === delim) {
      out.push(cur);
      cur = "";
    } else {
      cur += ch;
    }
  }
  out.push(cur);
  return out.map((c) => c.trim());
}

function findColumn(headers: string[], pattern: RegExp): number {
  return headers.findIndex((h) => pattern.test(h.trim()));
}

function parseTableBoards(raw: string): SupporterBoards | null {
  const lines = raw
    .replace(/^\uFEFF/, "")
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l && !l.startsWith("#") && !l.startsWith("//"));
  if (lines.length === 0) return null;

  const delim = detectDelimiter(lines[0]);
  const firstCells = splitTableLine(lines[0], delim);
  const namePattern = /昵称|姓名|名字|名称|支持者|赞赏人|赞赏者|捐赠人|捐赠者|赞助人|nickname|supporter|donor|^name$/i;
  const amountPattern = /金额|数额|打赏|赞赏金额|捐赠金额|赞助金额|amount|money|price/i;
  const datePattern = /日期|时间|date|time|datetime/i;
  const boardPattern = /榜单|类型|分类|类别|^榜$|board|group|type|category/i;
  const monthPattern = /月份|^月$|month|period/i;
  const rankPattern = /排名|名次|序号|rank|^no\.?$|^id$/i;

  let nameCol = findColumn(firstCells, namePattern);
  const amountCol = findColumn(firstCells, amountPattern);
  const dateCol = findColumn(firstCells, datePattern);
  const boardCol = findColumn(firstCells, boardPattern);
  const monthCol = findColumn(firstCells, monthPattern);
  const rankCol = findColumn(firstCells, rankPattern);
  const headerScore = [amountCol, dateCol, boardCol, monthCol, rankCol].filter((i) => i >= 0).length;
  const headerPresent = (nameCol >= 0 && headerScore >= 1) || (firstCells.length === 1 && isHeaderName(firstCells[0]));
  if (!headerPresent && nameCol < 0) nameCol = 0;

  const rows: RawRow[] = [];
  let order = 0;
  const start = headerPresent || firstCells.some((c) => isHeaderName(c)) ? 1 : 0;
  for (let li = start; li < lines.length; li++) {
    const cells = splitTableLine(lines[li], delim);
    if (cells.every((c) => !c)) continue;

    if (headerPresent) {
      const rawName = cells[nameCol] ?? "";
      if (!rawName || isHeaderName(rawName)) continue;
      const name = cleanName(rawName);
      if (!name) continue;
      const amount = amountCol >= 0 ? parseAmount(cells[amountCol] ?? "") : null;
      const month =
        (monthCol >= 0 ? parseMonth(cells[monthCol] ?? "") : null) ??
        (dateCol >= 0 ? parseMonth(cells[dateCol] ?? "") : null);
      const board = boardCol >= 0 ? parseBoardKind(cells[boardCol] ?? "") : "";
      const rank = rankCol >= 0 ? parseRank(cells[rankCol] ?? "") : null;
      rows.push({ name, amount, month, board, rank, order: order++ });
      continue;
    }

    // 没有表头的旧格式：每行一个名字；也兼容「1, 张三, 20, 2026-12-01」或「张三, 20」。
    const cellsClean = cells.map((c) => cleanName(c));
    let name = cellsClean[0] ?? "";
    let amount: number | null = null;
    let month: string | null = null;
    if (/^\d+$/.test(name) && cellsClean.length > 1) {
      name = cellsClean[1] ?? "";
      if (cellsClean.length > 2) amount = parseAmount(cellsClean[2]);
      if (cellsClean.length > 3) month = parseMonth(cellsClean[3]);
    } else if (cellsClean.length > 1) {
      const parsed = parseAmount(cellsClean[1]);
      if (parsed != null) {
        amount = parsed;
        if (cellsClean.length > 2) month = parseMonth(cellsClean[2]);
      }
    }
    if (!name || isHeaderName(name)) continue;
    rows.push({ name, amount, month, board: "", rank: null, order: order++ });
  }
  return buildBoardsFromRows(rows);
}

export function parseSupporterBoards(raw: string): SupporterBoards {
  const text = raw.replace(/^\uFEFF/, "").trim();
  if (!text) return emptyBoards();
  const boards = parseJsonBoards(text) ?? parseTableBoards(text);
  return boards ?? emptyBoards();
}

/** 兼容旧调用：返回所有榜单里的名字（总榜优先）。 */
export function parseSupporters(raw: string): string[] {
  const boards = parseSupporterBoards(raw);
  const out: string[] = [];
  const seen = new Set<string>();
  for (const e of [...boards.total, ...boards.monthly]) {
    const key = e.name.toLocaleLowerCase();
    if (!e.name || seen.has(key)) continue;
    seen.add(key);
    out.push(e.name);
    if (out.length >= SUPPORTERS_MAX) break;
  }
  return out;
}

export function formatSupporterMonth(month: string | null): string {
  if (!month) return "";
  const m = month.match(/^(\d{4})-(\d{2})$/);
  if (!m) return month;
  return `${m[1]}年${Number(m[2])}月`;
}

export function formatSupporterAmount(amount: number | null): string {
  if (amount == null) return "感谢支持";
  const rounded = round2(amount);
  const s = Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(2);
  return `¥${s}`;
}

export function isBuiltInSupporterUrl(url: string): boolean {
  const u = url.trim();
  return u === DEFAULT_SUPPORTERS_URL || u === SUPPORTERS_FALLBACK_URL || SUPPORTERS_MIRROR_URLS.includes(u);
}

export function supporterUrlCandidates(url: string): string[] {
  const u = url.trim();
  if (!u) return [];
  if (isBuiltInSupporterUrl(u)) return SUPPORTERS_MIRROR_URLS.slice();
  return [u];
}

export function loadSupporterUrl(): string {
  try {
    const saved = localStorage.getItem(SUPPORTERS_URL_KEY)?.trim() ?? "";
    return saved && !isBuiltInSupporterUrl(saved) ? saved : DEFAULT_SUPPORTERS_URL;
  } catch {
    return DEFAULT_SUPPORTERS_URL;
  }
}

export function saveSupporterUrl(url: string) {
  try {
    const u = url.trim();
    if (!u || isBuiltInSupporterUrl(u)) localStorage.removeItem(SUPPORTERS_URL_KEY);
    else localStorage.setItem(SUPPORTERS_URL_KEY, u);
  } catch {
    /* ignore */
  }
}

function normalizeEntryList(value: unknown): SupporterEntry[] {
  if (!Array.isArray(value)) return [];
  const out: SupporterEntry[] = [];
  for (const item of value) {
    if (!item || typeof item !== "object") continue;
    const obj = item as Record<string, unknown>;
    const name = cleanName(obj.name);
    if (!name) continue;
    const amount = typeof obj.amount === "number" && Number.isFinite(obj.amount) ? round2(obj.amount) : null;
    out.push({ name, amount });
    if (out.length >= SUPPORTERS_MAX) break;
  }
  return out;
}

export function loadSupporterCache(url: string): SupporterCache | null {
  try {
    const raw = localStorage.getItem(SUPPORTERS_CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<SupporterCache> & { names?: unknown; boards?: unknown };
    if (!parsed) return null;
    const cachedUrl = typeof parsed.url === "string" ? parsed.url : "";
    const sameSource =
      cachedUrl === url || (isBuiltInSupporterUrl(cachedUrl) && isBuiltInSupporterUrl(url));
    if (!sameSource) return null;
    let boards: SupporterBoards;
    if (parsed.boards && typeof parsed.boards === "object") {
      const b = parsed.boards as Record<string, unknown>;
      boards = {
        latestMonth: typeof b.latestMonth === "string" ? b.latestMonth : null,
        monthly: normalizeEntryList(b.monthly),
        total: normalizeEntryList(b.total),
      };
    } else if (Array.isArray(parsed.names)) {
      boards = boardsFromFlatNames(parsed.names as string[]);
    } else {
      return null;
    }
    const names = Array.isArray(parsed.names)
      ? parsed.names.map((n) => cleanName(n)).filter(Boolean).slice(0, SUPPORTERS_MAX)
      : parseSupporters(JSON.stringify(boards));
    if (boards.monthly.length === 0 && boards.total.length === 0 && names.length === 0) return null;
    return { url, names, boards, updatedAt: Number(parsed.updatedAt) || 0 };
  } catch {
    return null;
  }
}

export function saveSupporterCache(cache: SupporterCache) {
  try {
    localStorage.setItem(SUPPORTERS_CACHE_KEY, JSON.stringify(cache));
  } catch {
    /* ignore */
  }
}

export function mirrorSupportersUrl(url: string): string | null {
  const u = url.trim();
  return supporterUrlCandidates(u).find((candidate) => candidate !== u) ?? null;
}