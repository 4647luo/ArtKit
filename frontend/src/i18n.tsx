// Lightweight UI localization for the nine installer/application languages.
// Native terminology follows common Windows and graphics-software conventions.
import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { AppSettings } from "@/types";
import { AUTO_UI_ZH, AUTO_UI_PATTERNS } from "@/uiAutoTranslations";

export type UiLanguage =
  | "zh-CN"
  | "zh-TW"
  | "en-US"
  | "ja-JP"
  | "ru-RU"
  | "ko-KR"
  | "es-ES"
  | "pt-BR"
  | "vi-VN";

export const UI_LANGUAGES: Array<{ id: UiLanguage; label: string; native: string }> = [
  { id: "zh-CN", label: "简体中文", native: "简体中文" },
  { id: "zh-TW", label: "繁體中文", native: "繁體中文" },
  { id: "en-US", label: "English", native: "English" },
  { id: "ja-JP", label: "日本語", native: "日本語" },
  { id: "ru-RU", label: "Русский", native: "Русский" },
  { id: "ko-KR", label: "한국어", native: "한국어" },
  { id: "es-ES", label: "Español", native: "Español" },
  { id: "pt-BR", label: "Português", native: "Português" },
  { id: "vi-VN", label: "Tiếng Việt", native: "Tiếng Việt" },
];

const STORAGE_KEY = "artkit.language";

const LANG_ALIASES: Record<string, UiLanguage> = {
  zh: "zh-CN",
  "zh-cn": "zh-CN",
  "zh-sg": "zh-CN",
  "zh-hans": "zh-CN",
  "zh-hans-cn": "zh-CN",
  "zh-tw": "zh-TW",
  "zh-hk": "zh-TW",
  "zh-mo": "zh-TW",
  "zh-hant": "zh-TW",
  "zh-hant-tw": "zh-TW",
  en: "en-US",
  "en-us": "en-US",
  "en-gb": "en-US",
  ja: "ja-JP",
  "ja-jp": "ja-JP",
  ru: "ru-RU",
  "ru-ru": "ru-RU",
  ko: "ko-KR",
  "ko-kr": "ko-KR",
  es: "es-ES",
  "es-es": "es-ES",
  "es-mx": "es-ES",
  "es-419": "es-ES",
  pt: "pt-BR",
  "pt-br": "pt-BR",
  "pt-pt": "pt-BR",
  vi: "vi-VN",
  "vi-vn": "vi-VN",
};

/** Map a stored value or OS locale to one of the nine supported languages. */
export function mapLocale(value: unknown, fallback: UiLanguage = "en-US"): UiLanguage {
  if (typeof value !== "string" || !value.trim()) return fallback;
  const raw = value.trim().replace(/_/g, "-").toLowerCase();
  if (LANG_ALIASES[raw]) return LANG_ALIASES[raw];
  const base = raw.split("-")[0];
  return LANG_ALIASES[base] ?? fallback;
}

/** Resolve the preferred OS/browser language list, falling back to English. */
export function detectSystemLanguage(): UiLanguage {
  try {
    const list = [
      ...(Array.isArray(navigator.languages) ? navigator.languages : []),
      navigator.language,
    ].filter((v): v is string => typeof v === "string" && v.length > 0);
    for (const candidate of list) {
      const normalized = candidate.trim().replace(/_/g, "-").toLowerCase();
      const direct = LANG_ALIASES[normalized];
      if (direct) return direct;
      const mapped = LANG_ALIASES[normalized.split("-")[0]];
      if (mapped && normalized.split("-")[0] !== "zh") return mapped;
      if (normalized.startsWith("zh")) {
        if (/(tw|hk|mo|hant)/.test(normalized)) return "zh-TW";
        return "zh-CN";
      }
    }
  } catch {
    /* ignore */
  }
  return "en-US";
}

export function normalizeLanguage(value: unknown): UiLanguage {
  if (typeof value === "string") {
    const exact = value.trim().replace(/_/g, "-").toLowerCase();
    const direct = LANG_ALIASES[exact];
    if (direct) return direct;
    const base = exact.split("-")[0];
    if (LANG_ALIASES[base]) return LANG_ALIASES[base];
  }
  return "zh-CN";
}

function readInitialLanguage(): UiLanguage {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (stored) return normalizeLanguage(stored);
  } catch {
    /* ignore */
  }
  return detectSystemLanguage();
}

let currentLanguage: UiLanguage = readInitialLanguage();
const listeners = new Set<() => void>();
let bridgeStarted = false;

function publish(lang: UiLanguage) {
  if (lang === currentLanguage) return;
  currentLanguage = lang;
  try {
    localStorage.setItem(STORAGE_KEY, lang);
  } catch {
    /* ignore */
  }
  document.documentElement.lang = lang;
  retranslateDocument();
  for (const fn of listeners) fn();
}

/* ----------------------- DOM fallback translator (plugins & host pages) -----------------------
 * Host shell strings use keys below. Plugin UI and older pages contain many inline Chinese
 * literals; instead of wrapping every literal we translate rendered text nodes/attributes with
 * the shared dictionary, including dynamic template patterns. React re-renders are picked up
 * by MutationObserver and language switches restore the original source before re-translating.
 */
const LANG_IDX: Record<Exclude<UiLanguage, "zh-CN">, number> = {
  "en-US": 0,
  "ja-JP": 1,
  "ru-RU": 2,
  "zh-TW": 3,
  "ko-KR": 4,
  "es-ES": 5,
  "pt-BR": 6,
  "vi-VN": 7,
};

function compilePattern(pattern: string): RegExp | null {
  const cleaned = pattern.replace(/\\([^\\^$.*+?()[\]{}|/])/g, "$1");
  try {
    return new RegExp(cleaned, "u");
  } catch {
    try {
      return new RegExp(cleaned);
    } catch {
      return null;
    }
  }
}

const AUTO_PATTERN_RULES: Array<{ re: RegExp; tr: [string, string, string, string, string, string, string, string] }> = [];
for (const [pattern, en, ja, ru, zhTW, ko, es, pt, vi] of AUTO_UI_PATTERNS) {
  const re = compilePattern(pattern);
  if (re) AUTO_PATTERN_RULES.push({ re, tr: [en, ja, ru, zhTW, ko, es, pt, vi] });
}
const autoCache = new Map<string, [string, string, string, string, string, string, string, string] | null>();
let domObserver: MutationObserver | null = null;
const originalText = new WeakMap<Text, string>();
const lastTextOutput = new WeakMap<Text, string>();
const originalAttrs = new WeakMap<Element, Map<string, { src: string; out: string }>>();
const TRANSLATABLE_ATTRS = ["title", "placeholder", "aria-label", "alt"] as const;
const HAS_ZH = /[\u4e00-\u9fff]/;

function autoTuple(trimmed: string): [string, string, string, string, string, string, string, string] | null {
  if (autoCache.has(trimmed)) return autoCache.get(trimmed) ?? null;
  let tuple: [string, string, string, string, string, string, string, string] | null = null;
  const direct = Object.prototype.hasOwnProperty.call(AUTO_UI_ZH, trimmed) ? AUTO_UI_ZH[trimmed] : undefined;
  if (direct) {
    tuple = direct;
  } else {
    for (const rule of AUTO_PATTERN_RULES) {
      const m = rule.re.exec(trimmed);
      if (!m) continue;
      const apply = (tpl: string) => tpl.replace(/\{(\d+)\}/g, (_all, n) => m[Number(n) + 1] ?? "");
      tuple = [
        apply(rule.tr[0]),
        apply(rule.tr[1]),
        apply(rule.tr[2]),
        apply(rule.tr[3]),
        apply(rule.tr[4]),
        apply(rule.tr[5]),
        apply(rule.tr[6]),
        apply(rule.tr[7]),
      ];
      break;
    }
  }
  autoCache.set(trimmed, tuple);
  return tuple;
}

function renderSourceText(src: string, lang: UiLanguage): string {
  if (lang === "zh-CN") return src;
  // Traditional Chinese strings are mostly understandable, but still run through the
  // dictionary so Simplified-only glyphs/terms are converted consistently.
  if (lang !== "zh-TW" && !HAS_ZH.test(src)) return src;
  if (lang === "zh-TW" && !HAS_ZH.test(src)) return src;
  const lead = src.match(/^\s*/)?.[0] ?? "";
  const trail = src.match(/\s*$/)?.[0] ?? "";
  const trimmed = src.trim();
  if (!trimmed) return src;
  const tuple = autoTuple(trimmed);
  if (!tuple) return src;
  return lead + tuple[LANG_IDX[lang as Exclude<UiLanguage, "zh-CN">]] + trail;
}

function translateTextNode(node: Text) {
  const cur = node.nodeValue ?? "";
  let src = originalText.get(node);
  const applied = lastTextOutput.get(node);
  if (src === undefined) {
    if (!HAS_ZH.test(cur)) return;
    src = cur;
    originalText.set(node, src);
  } else if (cur !== src && cur !== applied) {
    if (HAS_ZH.test(cur)) {
      src = cur;
      originalText.set(node, src);
    } else {
      // React replaced this node with a dynamic non-Chinese value (user data etc.).
      originalText.delete(node);
      lastTextOutput.delete(node);
      return;
    }
  }
  const out = renderSourceText(src, currentLanguage);
  if (out !== cur) {
    node.nodeValue = out;
  }
  lastTextOutput.set(node, out);
}

function translateElementAttrs(el: Element) {
  let map = originalAttrs.get(el);
  for (const attr of TRANSLATABLE_ATTRS) {
    const cur = el.getAttribute(attr);
    if (cur == null) continue;
    let rec = map?.get(attr);
    if (rec === undefined) {
      if (!HAS_ZH.test(cur)) continue;
      rec = { src: cur, out: cur };
      if (!map) {
        map = new Map();
        originalAttrs.set(el, map);
      }
      map.set(attr, rec);
    } else if (cur !== rec.src && cur !== rec.out) {
      if (HAS_ZH.test(cur)) {
        rec.src = cur;
      } else {
        map?.delete(attr);
        continue;
      }
    }
    const out = renderSourceText(rec.src, currentLanguage);
    if (out !== cur) el.setAttribute(attr, out);
    rec.out = out;
  }
}

function walkDom(root: Node) {
  if (root.nodeType === Node.TEXT_NODE) {
    const parent = root.parentElement;
    if (parent && parent.tagName !== "SCRIPT" && parent.tagName !== "STYLE" && !parent.isContentEditable) {
      translateTextNode(root as Text);
    }
    return;
  }
  if (root.nodeType !== Node.ELEMENT_NODE && root.nodeType !== Node.DOCUMENT_NODE) return;
  const el = root as Element;
  if (el.nodeType === Node.ELEMENT_NODE) {
    const tag = el.tagName;
    if (tag === "SCRIPT" || tag === "STYLE") return;
    translateElementAttrs(el);
  }
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
  let n: Node | null = walker.currentNode;
  while (n) {
    if (n.nodeType === Node.TEXT_NODE) {
      const parent = n.parentElement;
      if (parent && parent.tagName !== "SCRIPT" && parent.tagName !== "STYLE" && !parent.isContentEditable) {
        translateTextNode(n as Text);
      }
    } else if (n.nodeType === Node.ELEMENT_NODE) {
      const tag = (n as Element).tagName;
      if (tag === "SCRIPT" || tag === "STYLE") {
        // skip attributes of script/style tags; text children are filtered by parent tag below
      } else {
        translateElementAttrs(n as Element);
      }
    }
    n = walker.nextNode();
  }
}

function retranslateDocument() {
  if (typeof document === "undefined" || !document.body) return;
  walkDom(document.body);
}

function ensureDomTranslator() {
  if (domObserver || typeof document === "undefined" || typeof MutationObserver === "undefined") return;
  const start = () => {
    retranslateDocument();
    domObserver = new MutationObserver((mutations) => {
      for (const m of mutations) {
        if (m.type === "characterData") {
          walkDom(m.target);
        } else if (m.type === "attributes") {
          if (m.target.nodeType === Node.ELEMENT_NODE) translateElementAttrs(m.target as Element);
        } else {
          for (const n of Array.from(m.addedNodes)) walkDom(n);
        }
      }
    });
    domObserver.observe(document.documentElement, {
      subtree: true,
      childList: true,
      characterData: true,
      attributes: true,
      attributeFilter: [...TRANSLATABLE_ATTRS],
    });
  };
  if (document.body) start();
  else document.addEventListener("DOMContentLoaded", start, { once: true });
}

export function setLanguage(lang: UiLanguage) {
  publish(normalizeLanguage(lang));
}

export function getLanguage(): UiLanguage {
  return currentLanguage;
}

function ensureBridge() {
  if (bridgeStarted) return;
  bridgeStarted = true;
  document.documentElement.lang = currentLanguage;
  const onLocal = () => publish(normalizeLanguage(localStorage.getItem(STORAGE_KEY)));
  window.addEventListener("storage", onLocal);
  window.addEventListener("artkit-language", onLocal);
  void listen<AppSettings>("artkit://settings-changed", (e) => {
    const lang = e.payload?.general?.language;
    if (lang) publish(normalizeLanguage(lang));
  }).catch(() => undefined);
}

type Entry = [string, string, string, string, string, string, string, string, string, string];

// [key, 简体中文, English, 日本語, Русский, 繁體中文, 한국어, Español, Português, Tiếng Việt]
const ENTRIES: Entry[] = [
  ["app.name", "铜锣烧工具箱", "ArtKit", "ArtKit", "ArtKit", "ArtKit", "ArtKit", "ArtKit", "ArtKit", "ArtKit"],
  ["nav.home", "首页", "Home", "ホーム", "Главная", "首頁", "첫 페이지", "página delantera", "primeira página", "trang đầu"],
  ["nav.support", "赞赏", "Support", "サポート", "Поддержать", "讚賞", "고마워하다", "Agradecer", "Apreciar", "Đánh giá"],
  ["nav.settings", "设置", "Settings", "設定", "Настройки", "設定", "설정", "Configuración", "Configurações", "Cài đặt"],
  ["nav.collapse", "收起侧栏", "Collapse sidebar", "サイドバーを折りたたむ", "Свернуть боковую панель", "收起側欄", "사이드바 접기", "Contraer barra lateral", "Recolher barra lateral", "Thu gọn thanh bên"],
  ["nav.expand", "展开侧栏", "Expand sidebar", "サイドバーを展開", "Развернуть боковую панель", "展開側欄", "사이드바 확장", "Expandir barra lateral", "Expandir barra lateral", "Mở rộng thanh bên"],
  ["settings.title", "设置", "Settings", "設定", "Настройки", "設定", "설정", "Configuración", "Configurações", "Cài đặt"],
  ["settings.search", "搜索", "Search", "検索", "Поиск", "搜尋", "검색", "Buscar", "Pesquisar", "Tìm kiếm"],
  ["settings.searchAria", "搜索设置", "Search settings", "設定を検索", "Поиск по настройкам", "搜尋設定", "검색 설정", "Configuración de búsqueda", "Configurações de pesquisa", "Cài đặt tìm kiếm"],
  ["settings.clearSearch", "清空搜索", "Clear search", "検索をクリア", "Очистить поиск", "清空搜尋", "검색 지우기", "Borrar búsqueda", "Limpar pesquisa", "Xóa tìm kiếm"],
  ["settings.categories", "设置分类", "Categories", "設定カテゴリ", "Разделы настроек", "設定分類", "카테고리 설정", "Establecer categorías", "Definir categorias", "Đặt danh mục"],
  ["settings.noResults", "没有找到相关设置", "No matching settings", "該当する設定が見つかりません", "Ничего не найдено", "沒有找到相關設置", "관련 설정을 찾을 수 없습니다.", "No se encontraron configuraciones relevantes", "Nenhuma configuração relevante encontrada", "Không tìm thấy cài đặt liên quan"],
  ["settings.close", "关闭设置", "Close settings", "設定を閉じる", "Закрыть настройки", "關閉設定", "설정 닫기", "Cerrar configuración", "Fechar configurações", "Đóng cài đặt"],
  ["settings.installedSummary", "已安装 {count} 个功能；功能的选择与安装由铜锣烧工具箱安装程序负责。", "{count} feature(s) installed. Use the ArtKit installer to add or remove features.", "{count} 個の機能がインストールされています。機能の追加・削除は ArtKit インストーラーで行います。", "Установлено функций: {count}. Добавление и удаление функций выполняется в установщике ArtKit.", "已安裝 {count} 個功能；功能的選擇與安裝由ArtKit 安裝程式負責。", "{count} 기능이 설치되었습니다. 기능 선택 및 설치는 ArtKit 설치 프로그램의 책임입니다.", "Se han instalado las funciones {count}; La selección e instalación de funciones es responsabilidad de instalador de ArtKit.", "As funções {count} foram instaladas; a seleção e instalação das funções são de responsabilidade do instalador do ArtKit.", "Các chức năng {count} đã được cài đặt; Việc lựa chọn và cài đặt các chức năng là trách nhiệm của trình cài đặt ArtKit."],
  ["section.general", "通用", "General", "一般", "Общие", "一般", "만능인", "Universal", "Universal", "Phổ quát"],
  ["section.features", "功能", "Features", "機能", "Функции", "功能", "기능", "Función", "Função", "Chức năng"],
  ["features.selectTool", "选择工具", "Select a tool", "ツールを選択", "Выберите инструмент", "選擇工具", "도구 선택", "Seleccionar herramienta", "Selecione a ferramenta", "Chọn công cụ"],
  ["features.enabled", "已启用", "Enabled", "有効", "Включено", "已啟用", "활성화됨", "Activado", "Habilitado", "Đã bật"],
  ["features.disabled", "已禁用", "Disabled", "無効", "Отключено", "已停用", "장애가 있는", "Desactivado", "Desabilitado", "Tàn tật"],
  ["features.empty", "当前没有已安装的工具功能，请重新运行安装程序并勾选需要的功能。", "No tools are installed. Run the installer again and select the features you need.", "インストール済みのツールがありません。インストーラーを再実行して必要な機能を選択してください。", "Установленные инструменты отсутствуют. Снова запустите установщик и выберите нужные функции.", "目前沒有已安裝的工具功能，請重新執行安裝程式並勾選需要的功能。", "현재 설치된 도구 기능이 없습니다. 설치 프로그램을 다시 실행하여 필요한 기능을 확인하세요.", "Actualmente no hay funciones de herramientas instaladas; vuelva a ejecutar el instalador y verifique las funciones requeridas.", "Atualmente não há funções de ferramenta instaladas, execute novamente o instalador e verifique as funções necessárias.", "Hiện tại không có chức năng công cụ nào được cài đặt, vui lòng chạy lại trình cài đặt và kiểm tra các chức năng cần thiết."],
  ["section.support", "赞赏", "Support", "サポート", "Поддержать", "讚賞", "고마워하다", "Agradecer", "Apreciar", "Đánh giá"],
  ["section.about", "关于", "About", "このアプリについて", "О приложении", "關於", "~에 대한", "acerca de", "sobre", "Về"],
  ["home.installed", "已安装的功能", "Installed features", "インストール済みの機能", "Установленные функции", "已安裝的功能", "설치된 기능", "Funciones instaladas", "Recursos instalados", "Các tính năng được cài đặt"],
  ["home.emptyTitle", "还没有已安装的功能", "No features installed yet", "インストールされている機能はありません", "Функции пока не установлены", "還沒有已安裝的功能", "아직 설치된 기능이 없습니다.", "Aún no hay funciones instaladas", "Nenhum recurso instalado ainda", "Chưa cài đặt tính năng nào"],
  ["home.emptyDesc", "请重新运行 铜锣烧工具箱安装程序，勾选需要的功能后完成安装；安装完成后回到这里即可使用。", "Run the ArtKit installer again, select the features you need, and finish installing. They will appear here when installation completes.", "ArtKit インストーラーをもう一度実行し、必要な機能を選択してインストールを完了してください。完了後、ここに表示されます。", "Снова запустите установщик ArtKit, выберите нужные функции и завершите установку. После этого они появятся здесь.", "請重新執行 ArtKit 安裝程式，勾選所需的功能後完成安裝；安裝完成後再回到這裡即可使用。", "ArtKit 설치 프로그램를 다시 실행하고 필요한 기능을 확인한 후 설치를 완료하십시오. 설치가 완료된 후 여기로 돌아와서 사용할 수 있습니다.", "Vuelva a ejecutar instalador de ArtKit, verifique las funciones requeridas y complete la instalación; Una vez completada la instalación, puede regresar aquí para usarlo.", "Execute novamente o instalador do ArtKit, verifique as funções necessárias e conclua a instalação; após a conclusão da instalação, você pode retornar aqui para usá-lo.", "Vui lòng chạy lại trình cài đặt ArtKit, kiểm tra các chức năng cần thiết và hoàn tất cài đặt; sau khi cài đặt xong bạn có thể quay lại đây để sử dụng."],
  ["pluginRow.open", "打开", "Open", "開く", "Открыть", "打開", "열려 있는", "Abierto", "Abrir", "Mở"],
  ["pluginRow.enable", "启用", "Enable", "有効にする", "Включить", "啟用", "~할 수 있게 하다", "permitir", "habilitar", "cho phép"],
  ["pluginRow.disable", "禁用", "Disable", "無効にする", "Отключить", "停用", "장애를 입히다", "Desactivar", "Desativar", "Vô hiệu hóa"],
  ["pluginRow.uninstall", "卸载", "Uninstall", "アンインストール", "Удалить", "解除安裝", "제거", "desinstalar", "desinstalar", "gỡ cài đặt"],
  ["pluginRow.installed", "已安装", "Installed", "インストール済み", "Установлено", "已安裝", "설치됨", "Instalado", "Instalado", "Đã cài đặt"],
  ["pluginRow.update", "更新", "Update", "更新", "Обновить", "更新", "고쳐 쓰다", "renovar", "renovar", "gia hạn"],
  ["pluginRow.notInstalled", "未安装", "Not installed", "未インストール", "Не установлено", "未安裝", "설치되지 않음", "No instalado", "Não instalado", "Chưa được cài đặt"],
  ["pluginRow.running", "运行中", "Running", "実行中", "Запущено", "運作中", "달리기", "Correr", "Correndo", "Đang chạy"],
  ["pluginRow.enabledIdle", "已启用 · 未运行", "Enabled · Not running", "有効 · 停止中", "Включено · Не запущено", "已啟用 · 未運行", "활성화됨 · 실행되지 않음", "Habilitado · No en ejecución", "Ativado · Não está em execução", "Đã bật · Không chạy"],
  ["pluginRow.disabled", "已禁用", "Disabled", "無効", "Отключено", "已停用", "장애가 있는", "Desactivado", "Desabilitado", "Tàn tật"],
  ["pluginRow.settings", "功能设置", "Feature settings", "機能設定", "Настройки функции", "功能設定", "기능 설정", "Configuración de funciones", "Configurações de função", "Cài đặt chức năng"],
  ["pluginRow.disableAction", "禁用功能", "Disable feature", "機能を無効にする", "Отключить функцию", "停用功能", "비활성화 기능", "Desactivar función", "Desativar função", "Tắt chức năng"],
  ["pluginRow.uninstallAction", "卸载功能", "Uninstall feature", "機能をアンインストール", "Удалить функцию", "解除安裝功能", "제거 기능", "Función de desinstalación", "Função de desinstalação", "Chức năng gỡ cài đặt"],
  ["pluginRow.uninstallTitle", "卸载「{name}」？", "Uninstall “{name}”?", "「{name}」をアンインストールしますか？", "Удалить «{name}»?", "卸載“{name}”？", "\"{name}\"를 제거하시겠습니까?", "¿Desinstalar \"{name}\"?", "Desinstalar \"{name}\"?", "Gỡ cài đặt \"{name}\"?"],
  ["pluginRow.uninstallMessage", "卸载会停止该功能进程、移除程序文件并清理登记信息。默认保留用户数据与配置，重新安装后仍可继续使用。以后如需重新安装，请重新运行安装程序并重新勾选「{name}」。", "Uninstalling stops the feature process, removes its program files, and clears its registration. User data and configuration are kept by default for the next installation. To reinstall later, run the ArtKit installer again and select “{name}”.", "アンインストールすると、機能のプロセスを停止し、プログラムファイルを削除して登録情報を解除します。ユーザーデータと設定は既定で保持され、再インストール後も使用できます。後で再インストールする場合は、ArtKit インストーラーを再実行して「{name}」を選択してください。", "При удалении процесс функции останавливается, файлы программы удаляются, а регистрация очищается. Данные пользователя и настройки по умолчанию сохраняются для следующей установки. Чтобы установить функцию снова, запустите установщик ArtKit и выберите «{name}».", "卸載會停止該功能進程、移除程式檔案並清理登記資訊。預設保留使用者資料與配置，重新安裝後仍可繼續使用。以後如需重新安裝，請重新執行安裝程式並重新勾選「{name}」。", "제거하면 기능 프로세스가 중지되고, 프로그램 파일이 제거되고, 등록 정보가 지워집니다. 사용자 데이터 및 구성은 기본적으로 유지되며 재설치 후에도 계속 사용할 수 있습니다. 추후 재설치가 필요하신 경우, 설치 프로그램을 다시 실행하신 후 \"{name}\"를 다시 확인해 주시기 바랍니다.", "La desinstalación detiene el proceso de la función, elimina archivos de programa y borra la información de registro. Los datos y la configuración del usuario se conservan de forma predeterminada y aún se pueden utilizar después de la reinstalación. Si necesita realizar una reinstalación en el futuro, vuelva a ejecutar el programa de instalación y vuelva a verificar \"{name}\".", "A desinstalação interrompe o processo do recurso, remove arquivos de programa e limpa informações de registro. Os dados e a configuração do usuário são retidos por padrão e ainda podem ser usados ​​após a reinstalação. Se precisar reinstalar no futuro, execute novamente o programa de instalação e verifique novamente \"{name}\".", "Việc gỡ cài đặt sẽ dừng quá trình tính năng, xóa tệp chương trình và xóa thông tin đăng ký. Dữ liệu người dùng và cấu hình được giữ lại theo mặc định và vẫn có thể được sử dụng sau khi cài đặt lại. Nếu bạn cần cài đặt lại trong tương lai, vui lòng chạy lại chương trình cài đặt và kiểm tra lại \"{name}\"."],
  ["pluginRow.removeData", "同时删除该功能的用户数据（不可恢复）", "Also delete this feature's user data (cannot be undone)", "この機能のユーザーデータも削除（復元不可）", "Также удалить данные этой функции (нельзя восстановить)", "同時刪除該功能的使用者資料（不可恢復）", "이 기능에 대한 사용자 데이터도 삭제합니다(복구 불가능).", "También elimina los datos del usuario para esta función (no recuperable)", "Também exclui dados do usuário para este recurso (não recuperável)", "Đồng thời xóa dữ liệu người dùng cho tính năng này (không thể khôi phục)"],
  ["pluginRow.uninstallFailed", "卸载失败：{error}", "Uninstall failed: {error}", "アンインストールに失敗しました：{error}", "Ошибка удаления: {error}", "卸載失敗：{error}", "제거 실패: {error}", "Error de desinstalación: {error}", "Falha na desinstalação: {error}", "Gỡ cài đặt không thành công: {error}"],
  ["general.preferences", "偏好设置", "Preferences", "環境設定", "Предпочтения", "偏好設定", "환경설정", "Preferencias", "Preferências", "Tùy chọn"],
  ["general.theme", "外观主题", "Theme", "外観テーマ", "Оформление", "外觀主題", "외관 테마", "tema de apariencia", "tema de aparência", "chủ đề xuất hiện"],
  ["general.themeDesc", "深色、浅色，或跟随系统。", "Dark, light, or match the system.", "ダーク・ライト、またはシステムに従います。", "Тёмная, светлая или как в системе.", "深色、淺色，或跟隨系統。", "어둡거나 밝거나 시스템을 따릅니다.", "Oscuro, claro o sigue el sistema.", "Escuro, claro ou siga o sistema.", "Tối, sáng hoặc theo hệ thống."],
  ["general.themeSystem", "跟随系统", "System", "システムに従う", "Как в системе", "跟隨系統", "시스템을 따르세요", "Sigue el sistema", "Siga o sistema", "Theo dõi hệ thống"],
  ["general.themeLight", "浅色", "Light", "ライト", "Светлая", "淺色", "연한 색", "color claro", "cor clara", "màu sáng"],
  ["general.themeDark", "深色", "Dark", "ダーク", "Тёмная", "深色", "어두운", "Oscuro", "Escuro", "Tối tăm"],
  ["general.startup", "开机自启动", "Launch at startup", "スタートアップ時に起動", "Запускать при входе", "開機自啟動", "부팅 시 자동으로 시작", "Iniciar automáticamente al arrancar", "Iniciar automaticamente na inicialização", "Tự động khởi động khi khởi động"],
  ["general.startupDesc", "登录 Windows 后自动启动铜锣烧工具箱。", "Start ArtKit automatically after signing in to Windows.", "Windows へのサインイン時に ArtKit を自動起動します。", "Автоматически запускать ArtKit после входа в Windows.", "登入 Windows 後自動啟動ArtKit。", "ArtKit는 Windows에 로그인한 후 자동으로 시작됩니다.", "ArtKit se inicia automáticamente después de iniciar sesión en Windows.", "ArtKit inicia automaticamente após fazer login no Windows.", "ArtKit tự động khởi động sau khi đăng nhập vào Windows."],
  ["general.tray", "显示托盘图标", "Show tray icon", "トレイアイコンを表示", "Показывать значок в трее", "顯示托盤圖標", "트레이 아이콘 표시", "Mostrar icono de bandeja", "Mostrar ícone da bandeja", "Hiển thị biểu tượng khay"],
  ["general.trayDesc", "关闭窗口后可留在系统托盘，随时呼出。", "Keep ArtKit in the system tray after closing the window.", "ウィンドウを閉じた後もタスクトレイに常駐します。", "Оставлять ArtKit в системном трее после закрытия окна.", "關閉視窗後可留在系統托盤，隨時呼出。", "창을 닫은 후에도 시스템 트레이에 남아 언제든지 호출할 수 있습니다.", "Después de cerrar la ventana, puede permanecer en la bandeja del sistema y ser llamado en cualquier momento.", "Após fechar a janela, ela pode permanecer na bandeja do sistema e ser acessada a qualquer momento.", "Sau khi đóng cửa sổ, nó có thể ở lại khay hệ thống và được gọi ra bất cứ lúc nào."],
  ["general.minimizeTray", "关闭时最小化到托盘", "Minimize to tray when closed", "閉じるときにトレイへ最小化", "Сворачивать в трей при закрытии", "關閉時最小化到托盤", "닫을 때 트레이로 최소화", "Minimizar a bandeja al cerrar", "Minimizar para a bandeja ao fechar", "Thu nhỏ vào khay khi đóng"],
  ["general.minimizeTrayDesc", "需要先启用托盘图标。", "Requires the tray icon to be enabled.", "トレイアイコンの表示を先に有効にしてください。", "Сначала включите значок в трее.", "需要先啟用托盤圖示。", "먼저 트레이 아이콘을 활성화해야 합니다.", "Primero debes habilitar el ícono de la bandeja.", "Você precisa primeiro ativar o ícone da bandeja.", "Trước tiên, bạn cần bật biểu tượng khay."],
  ["general.perf", "性能模式", "Performance mode", "パフォーマンスモード", "Режим производительности", "性能模式", "성능 모드", "Modo de rendimiento", "Modo de desempenho", "Chế độ hiệu suất"],
  ["general.perfDesc", "关闭界面动画、毛玻璃背景与多余阴影，减少渲染占用；取色与颜色同步不受影响。", "Disable interface animations, frosted-glass backgrounds, and extra shadows to reduce rendering load. Color picking and color sync are unaffected.", "UI アニメーション、すりガラス背景、余分な影を無効にして描画負荷を下げます。色の取得と同期には影響しません。", "Отключить анимацию интерфейса, полупрозрачные фоны и лишние тени, чтобы снизить нагрузку. На выбор и синхронизацию цвета это не влияет.", "關閉介面動畫、毛玻璃背景與多餘陰影，減少渲染佔用；取色與顏色同步不受影響。", "렌더링 사용량을 줄이려면 인터페이스 애니메이션, 반투명 유리 배경 및 중복 그림자를 끄십시오. 색상 선택 및 색상 동기화는 영향을 받지 않습니다.", "Desactive la animación de la interfaz, el fondo de vidrio esmerilado y las sombras redundantes para reducir el uso de renderizado; La selección de color y la sincronización de colores no se ven afectadas.", "Desligue a animação da interface, fundo de vidro fosco e sombras redundantes para reduzir o uso de renderização; a seleção de cores e a sincronização de cores não são afetadas.", "Tắt hoạt ảnh giao diện, nền kính mờ và bóng thừa để giảm mức sử dụng kết xuất; việc chọn màu và đồng bộ màu không bị ảnh hưởng."],
  ["general.language", "界面语言", "Interface language", "表示言語", "Язык интерфейса", "介面語言", "인터페이스 언어", "idioma de la interfaz", "linguagem de interface", "ngôn ngữ giao diện"],
  ["general.languageDesc", "安装时可选择语言，也可在这里随时切换。", "Choose a language during setup or change it here at any time.", "インストール時に言語を選択でき、ここからいつでも変更できます。", "Язык можно выбрать при установке или изменить здесь в любое время.", "安裝時可選擇語言，也可在這裡隨時切換。", "설치 중에 언어를 선택할 수 있으며 여기에서 언제든지 전환할 수 있습니다.", "Puede seleccionar el idioma durante la instalación y cambiarlo en cualquier momento aquí.", "Você pode selecionar o idioma durante a instalação e alterá-lo a qualquer momento aqui.", "Bạn có thể chọn ngôn ngữ trong khi cài đặt và có thể chuyển đổi ngôn ngữ đó bất kỳ lúc nào tại đây."],
  ["general.files", "文件与目录", "Files and folders", "ファイルとフォルダー", "Файлы и папки", "檔案與目錄", "파일 및 디렉터리", "Archivos y directorios", "Arquivos e diretórios", "Tập tin và thư mục"],
  ["general.dataDir", "数据目录", "Data folder", "データフォルダー", "Папка данных", "數據目錄", "데이터 디렉토리", "directorio de datos", "diretório de dados", "thư mục dữ liệu"],
  ["general.dataDirDesc", "存放设置、素材库与取色记录", "Stores settings, asset libraries, and color history", "設定、素材ライブラリ、色履歴を保存します", "Хранит настройки, библиотеки материалов и историю цветов", "存放設定、素材庫與取色記錄", "매장 설정, 재료 라이브러리 및 색상 선택 기록", "Configuración de la tienda, biblioteca de materiales y registros de selección de colores.", "Configurações de armazenamento, biblioteca de materiais e registros de seleção de cores", "Cài đặt cửa hàng, thư viện vật liệu và hồ sơ chọn màu"],
  ["general.exeDir", "程序目录", "Program folder", "プログラムフォルダー", "Папка программы", "程式目錄", "프로그램 디렉토리", "directorio de programas", "diretório do programa", "thư mục chương trình"],
  ["general.exeDirDesc", "铜锣烧工具箱程序与已安装功能的位置", "Location of ArtKit and installed features", "ArtKit 本体とインストール済み機能の場所", "Расположение ArtKit и установленных функций", "ArtKit程式與已安裝功能的位置", "ArtKit 프로그램 위치 및 설치된 기능", "Ubicación de los programas ArtKit y funciones instaladas", "Localização dos programas ArtKit e recursos instalados", "Vị trí của các chương trình ArtKit và các tính năng được cài đặt"],
  ["general.logsDir", "日志目录", "Logs folder", "ログフォルダー", "Папка журналов", "日誌目錄", "로그 디렉터리", "Directorio de registro", "Diretório de registros", "Thư mục nhật ký"],
  ["general.logsDirDesc", "排查问题时可查看运行日志", "View runtime logs when troubleshooting", "問題の調査時に実行ログを確認できます", "Журналы работы для диагностики проблем", "排查問題時可查看運行日誌", "문제 해결 시 실행 로그를 볼 수 있습니다.", "Puede ver el registro de ejecución al solucionar problemas", "Você pode visualizar o log de execução ao solucionar problemas", "Bạn có thể xem nhật ký chạy khi khắc phục sự cố"],
  ["general.featuresUpdates", "功能与更新", "Features and updates", "機能と更新", "Функции и обновления", "功能與更新", "기능 및 업데이트", "Funciones y actualizaciones", "Recursos e atualizações", "Tính năng và cập nhật"],
  ["general.enabledFeatures", "已启用功能", "Enabled features", "有効な機能", "Включённые функции", "已啟用功能", "기능 활성화됨", "Funciones habilitadas", "Recursos ativados", "Đã bật tính năng"],
  ["general.enabledFeaturesDesc", "首页和侧栏只显示已安装且启用的功能。", "Home and the sidebar only show installed and enabled features.", "ホームとサイドバーにはインストール済みで有効な機能のみ表示されます。", "На главной странице и в боковой панели отображаются только установленные и включённые функции.", "首頁和側邊欄只顯示已安裝且啟用的功能。", "홈페이지와 사이드바에는 설치되어 활성화된 기능만 표시됩니다.", "La página de inicio y la barra lateral solo muestran las funciones instaladas y habilitadas.", "A página inicial e a barra lateral mostram apenas recursos instalados e habilitados.", "Trang chủ và thanh bên chỉ hiển thị các tính năng đã cài đặt và kích hoạt."],
  ["general.manageFeatures", "管理已安装功能", "Manage installed features", "インストール済み機能を管理", "Управление установленными функциями", "管理已安裝功能", "설치된 기능 관리", "Administrar funciones instaladas", "Gerenciar recursos instalados", "Quản lý các tính năng đã cài đặt"],
  ["general.manageFeaturesDesc", "前往首页查看、启用、禁用或卸载功能。", "Go to Home to view, enable, disable, or uninstall features.", "ホームで機能の確認、有効化、無効化、アンインストールができます。", "Перейдите на главную, чтобы просматривать, включать, отключать или удалять функции.", "前往首頁查看、啟用、停用或解除安裝功能。", "기능을 확인, 활성화, 비활성화 또는 제거하려면 홈 페이지로 이동하세요.", "Vaya a la página de inicio para ver, habilitar, deshabilitar o desinstalar funciones.", "Vá para a página inicial para visualizar, ativar, desativar ou desinstalar recursos.", "Đi tới trang chủ để xem, bật, tắt hoặc gỡ cài đặt các tính năng."],
  ["general.openHome", "打开首页 ›", "Open Home ›", "ホームを開く ›", "Открыть главную ›", "開啟首頁 ›", "홈페이지 열기 ›", "Abrir página de inicio ›", "Abrir página inicial ›", "Mở trang chủ >"],
  ["general.removeApp", "删除应用", "Uninstall app", "アプリを削除", "Удалить приложение", "刪除應用", "앱 삭제", "Eliminar aplicación", "Excluir aplicativo", "Xóa ứng dụng"],
  ["general.removeAppDesc", "退出后删除主程序与已安装功能；默认保留设置、历史与素材。", "Remove ArtKit and its installed features. Settings, history, and assets are kept by default.", "ArtKit 本体とインストール済み機能を削除します。設定、履歴、素材は既定で保持されます。", "Удалить ArtKit и установленные функции. Настройки, история и материалы по умолчанию сохраняются.", "退出後刪除主程式與已安裝功能；預設保留設定、歷史與素材。", "종료 후에는 기본 프로그램과 설치된 기능이 삭제됩니다. 설정, 기록 및 재료는 기본적으로 유지됩니다.", "Después de salir, se eliminarán el programa principal y las funciones instaladas; La configuración, el historial y los materiales se conservarán de forma predeterminada.", "Após sair, o programa principal e as funções instaladas serão excluídos; configurações, histórico e materiais serão mantidos por padrão.", "Sau khi thoát, chương trình chính và các chức năng đã cài đặt sẽ bị xóa; cài đặt, lịch sử và tài liệu sẽ được giữ lại theo mặc định."],
  ["delete.title", "删除应用", "Uninstall app", "アプリを削除", "Удалить приложение", "刪除應用", "앱 삭제", "Eliminar aplicación", "Excluir aplicativo", "Xóa ứng dụng"],
  ["delete.cancel", "取消", "Cancel", "キャンセル", "Отмена", "取消", "취소", "Cancelar", "Cancelar", "Hủy"],
  ["delete.confirm", "确认删除应用", "Uninstall", "削除する", "Удалить", "確認刪除應用", "앱 삭제 확인", "Confirmar la eliminación de la aplicación", "Confirmar exclusão do aplicativo", "Xác nhận xóa ứng dụng"],
  ["delete.deleting", "正在删除…", "Uninstalling…", "削除中…", "Удаление…", "正在刪除…", "삭제 중…", "Eliminando…", "Excluindo…", "Đang xóa…"],
  ["delete.desc", "删除后，铜锣烧工具箱主程序和已安装功能会被移除，开始菜单 / 桌面快捷方式与系统卸载项一并清理；之后需要重新运行安装程序才能再次使用。", "ArtKit and its installed features will be removed, along with Start menu shortcuts, desktop shortcuts, and the Windows uninstall entry. Run the installer again to use it later.", "ArtKit 本体とインストール済み機能、スタートメニュー／デスクトップのショートカット、Windows のアンインストール項目が削除されます。再び使用するにはインストーラーを再実行してください。", "ArtKit и установленные функции будут удалены вместе с ярлыками в меню «Пуск», на рабочем столе и записью об удалении в Windows. Для дальнейшего использования снова запустите установщик.", "刪除後，ArtKit主程式和已安裝功能會被移除，開始功能表 / 桌面捷徑與系統卸載項目一併清理；之後需要重新執行安裝程式才能再次使用。", "삭제 후에는 ArtKit 기본 프로그램과 설치된 기능이 제거되고 시작 메뉴/바탕 화면 바로 가기 및 시스템 제거 항목이 정리됩니다. 다시 사용하려면 먼저 설치 프로그램을 다시 실행해야 합니다.", "Después de la eliminación, se eliminarán el programa principal ArtKit y las funciones instaladas, y se limpiarán los accesos directos del menú de inicio/escritorio y los elementos de desinstalación del sistema; deberá volver a ejecutar el programa de instalación antes de poder utilizarlo nuevamente.", "Após a exclusão, o programa principal do ArtKit e as funções instaladas serão removidos, e os atalhos do menu iniciar/área de trabalho e os itens de desinstalação do sistema serão limpos; você precisará executar novamente o programa de instalação antes de poder usá-lo novamente.", "Sau khi xóa, chương trình chính ArtKit và các chức năng đã cài đặt sẽ bị xóa, đồng thời các phím tắt trên menu bắt đầu/màn hình nền và các mục gỡ cài đặt hệ thống sẽ được dọn sạch; bạn sẽ cần phải chạy lại chương trình cài đặt trước khi có thể sử dụng lại."],
  ["delete.userData", "同时删除用户数据", "Also delete user data", "ユーザーデータも削除", "Также удалить данные пользователя", "同時刪除用戶數據", "사용자 데이터도 삭제", "Eliminar también los datos del usuario.", "Exclua também os dados do usuário", "Đồng thời xóa dữ liệu người dùng"],
  ["delete.userDataDesc", "包括设置、取色历史、参考图库与素材库；不勾选则保留，重新安装后可继续使用。", "Includes settings, color history, reference library, and asset library. Leave unchecked to keep them for the next installation.", "設定、色履歴、参考画像、素材ライブラリが含まれます。チェックしない場合は保持され、再インストール後に引き続き使用できます。", "Включает настройки, историю цветов, библиотеку референсов и материалов. Если не отмечать, данные сохранятся для следующей установки.", "包括設定、取色歷史、參考圖庫與素材庫；不勾選則保留，重新安裝後可繼續使用。", "설정, 색상 선택 내역, 참조 갤러리 및 재료 라이브러리를 포함합니다. 체크하지 않으면 유지되며 재설치 후에도 계속 사용할 수 있습니다.", "Incluyendo configuraciones, historial de selección de colores, galería de referencia y biblioteca de materiales; si no se marca, se conservará y se podrá seguir utilizando después de la reinstalación.", "Incluindo configurações, histórico de seleção de cores, galeria de referência e biblioteca de materiais; se não for marcado, ele será mantido e poderá continuar a ser usado após a reinstalação.", "Bao gồm cài đặt, lịch sử lựa chọn màu sắc, thư viện tham khảo và thư viện tài liệu; nếu không được chọn, nó sẽ được giữ lại và có thể tiếp tục sử dụng sau khi cài đặt lại."],
  ["palette.cangse", "藏色盘", "Color Mixer", "カラー調合", "Смешивание цветов", "混色盤", "색상 믹서", "Mezclador de color", "Misturador de cores", "Pha màu"],
  ["palette.swatches", "色板", "Swatches", "スウォッチ", "Образцы", "色板", "견본", "Muestras", "Amostras", "mẫu màu"],
  ["palette.history", "历史颜色", "Color History", "色履歴", "История цветов", "歷史顏色", "역사적인 색", "color historico", "cor histórica", "màu sắc lịch sử"],
  ["palette.tones", "明度", "Value", "明度", "Яркость", "明度", "명도", "brillo", "brilho", "độ sáng"],
  ["palette.gradient", "渐变", "Gradients", "グラデーション", "Градиенты", "漸變", "구배", "Gradiente", "Gradiente", "Độ dốc"],
  ["palette.sliders", "滑块", "Sliders", "スライダー", "Ползунки", "滑桿", "슬라이더", "control deslizante", "controle deslizante", "thanh trượt"],
  ["plugin.color-picker.name", "取色器", "Color Picker", "スポイト", "Пипетка", "取色器", "색상 추출기", "Selector de color", "Conta-gotas", "Bộ chọn màu"],
  ["plugin.color-picker.summary", "屏幕取色、调色面板与绘画软件实时同步，设置统一在「设置 → 功能 → 取色器」。", "Screen color picking, palette panel, and real-time painting-software sync. Configure under Settings → Features → Color Picker.", "画面からの色取得、カラーパネル、絵描きソフトとのリアルタイム同期。設定は「設定 → 機能 → スポイト」から行います。", "Пипетка с экрана, палитра и синхронизация с программами для рисования в реальном времени. Настраивается в разделе «Настройки → Функции → Пипетка».", "螢幕取色、調色面板與繪畫軟體即時同步，設定統一在「設定 → 功能 → 取色器」。", "화면 색상 선택기, 색상 조정 패널 및 페인팅 소프트웨어가 실시간으로 동기화되며 설정은 \"설정 → 기능 → 색상 선택기\"에서 통일됩니다.", "El selector de color de la pantalla, el panel de ajuste de color y el software de pintura se sincronizan en tiempo real y las configuraciones se unifican en \"Configuración → Función → Selector de color\".", "O seletor de cores da tela, o painel de ajuste de cores e o software de pintura são sincronizados em tempo real e as configurações são unificadas em “Configurações → Função → Seletor de cores”.", "Bộ chọn màu màn hình, bảng điều chỉnh màu và phần mềm vẽ được đồng bộ hóa theo thời gian thực và các cài đặt được thống nhất trong \"Cài đặt → Chức năng → Bộ chọn màu\"."],
  ["plugin.reference-finder.name", "找参考", "Reference Search", "参考画像検索", "Поиск референсов", "找參考", "레퍼런스 검색", "Buscar referencias", "Buscar referências", "Tìm tham khảo"],
  ["plugin.reference-finder.summary", "多来源搜图，支持减少 AI 图与中英日关键词翻译。", "Search references across multiple sources, with AI-image filtering and Chinese/English/Japanese keyword translation.", "複数の検索元から参考画像を検索。AI 画像の除外や中英日のキーワード翻訳に対応します。", "Поиск референсов из нескольких источников с фильтрацией ИИ-изображений и переводом ключевых слов на китайский, английский и японский.", "多來源搜圖，支援減少 AI 圖與中英日關鍵字翻譯。", "다양한 소스에서 이미지를 검색하고, AI 이미지 축소와 중국어, 영어, 일본어 키워드 번역을 지원합니다.", "Busque imágenes de múltiples fuentes, admita la reducción de imágenes de IA y la traducción de palabras clave en chino, inglés y japonés.", "Pesquise imagens de várias fontes, suporte à redução de imagens de IA e tradução de palavras-chave em chinês, inglês e japonês.", "Tìm kiếm hình ảnh từ nhiều nguồn, hỗ trợ giảm thiểu hình ảnh AI và dịch từ khóa tiếng Trung, tiếng Anh, tiếng Nhật."],
  ["plugin.reference-board.name", "参考画布", "Reference Board", "参考ボード", "Доска референсов", "參考畫布", "레퍼런스 보드", "Tablero de referencias", "Quadro de referências", "Bảng tham khảo"],
  ["plugin.reference-board.summary", "多画布整理参考图，支持单图 / 多图浮窗。", "Organize references on multiple boards, with single-image and multi-image floating windows.", "複数のボードで参考画像を整理。単一画像・複数画像のフローティング表示に対応します。", "Организация референсов на нескольких досках с плавающими окнами для одного или нескольких изображений.", "多畫布整理參考圖，支援單圖 / 多圖浮窗。", "여러 캔버스에 참조 사진을 구성하고 단일 사진/여러 사진 부동 창을 지원합니다.", "Organice imágenes de referencia en múltiples lienzos y admita ventanas flotantes de una o varias imágenes.", "Organize imagens de referência em várias telas e suporte janelas flutuantes de imagem única/várias imagens.", "Sắp xếp các hình ảnh tham chiếu trên nhiều khung vẽ và hỗ trợ các cửa sổ nổi hình ảnh đơn/nhiều hình ảnh."],
  ["plugin.asset-library.name", "素材库", "Asset Library", "素材ライブラリ", "Библиотека материалов", "素材庫", "소재 라이브러리", "Biblioteca de recursos", "Biblioteca de ativos", "Thư viện tư liệu"],
  ["plugin.asset-library.summary", "整理、收藏本地绘画参考素材。", "Organize and collect local painting reference assets.", "ローカルの絵画用参考素材を整理・保存します。", "Упорядочивайте и храните локальные справочные материалы для рисования.", "整理、收藏本地繪畫參考。", "지역 그림 참고 자료를 정리하고 수집합니다.", "Organizar y recopilar materiales de referencia de pintura local.", "Organize e colete materiais de referência de pintura local.", "Tổ chức và thu thập tài liệu tham khảo hội họa địa phương."],
  ["plugin.auto-save.name", "自动保存", "Auto Save", "自動保存", "Автосохранение", "自動儲存", "자동 저장", "Guardado automático", "Salvamento automático", "Tự động lưu"],
  ["plugin.auto-save.summary", "识别六款绘画软件与自定义程序，定时模拟 Ctrl+S 保存。", "Detects six painting programs and custom apps, then sends Ctrl+S on a schedule.", "6 種類の絵描きソフトとカスタムアプリを認識し、定期的に Ctrl+S で保存します。", "Распознаёт шесть программ для рисования и пользовательские приложения и периодически отправляет Ctrl+S.", "辨識六款繪畫軟體與自訂程序，定時模擬 Ctrl+S 保存。", "6개의 페인팅 소프트웨어와 사용자 정의 프로그램을 식별하고 Ctrl+S를 시뮬레이션하여 일정한 간격으로 저장합니다.", "Identifique seis software de pintura y programas personalizados, y simule Ctrl+S para guardar a intervalos regulares.", "Identifique seis softwares de pintura e programas personalizados e simule Ctrl+S para salvar em intervalos regulares.", "Xác định sáu phần mềm vẽ tranh và chương trình tùy chỉnh, đồng thời mô phỏng Ctrl+S để lưu đều đặn."],
  ["plugin.brush-boost.name", "性能优化", "Performance Boost", "パフォーマンス最適化", "Оптимизация производительности", "效能最佳化", "성능 최적화", "Optimización de rendimiento", "Otimização de desempenho", "Tối ưu hiệu suất"],
  ["plugin.brush-boost.summary", "适配 CSP 和优动漫的笔刷优化，当前为测试阶段，有概率出现 bug，不建议安装。", "Brush performance optimization for CSP and U-Download PAINT. Still in testing and may contain bugs; not recommended.", "CSP と U-Download PAINT 向けのブラシ最適化。テスト段階のため不具合が発生する場合があり、インストールはおすすめしません。", "Оптимизация кистей для CSP и U-Download PAINT. Находится в тестировании, возможны ошибки; устанавливать не рекомендуется.", "適配 CSP 和優動漫的筆刷最佳化，目前為測試階段，有機率出現 bug，不建議安裝。", "CSP 및 You Animation에 적합한 브러시 최적화. 현재 테스트 단계이므로 버그가 발생할 가능성이 있습니다. 설치를 권장하지 않습니다.", "Optimización de pinceles adaptados a CSP y You Animation. Actualmente se encuentra en la fase de prueba y existe la posibilidad de que haya errores. No se recomienda la instalación.", "Otimização de pincel adaptada para CSP e You Animation. Atualmente está em fase de testes e há possibilidade de bugs. A instalação não é recomendada.", "Tối ưu hóa cọ vẽ phù hợp với CSP và You Animation. Nó hiện đang trong giai đoạn thử nghiệm và có khả năng xảy ra lỗi. Cài đặt không được khuyến khích."],
];

const DICTS: Record<UiLanguage, Map<string, string>> = {
  "zh-CN": new Map(ENTRIES.map(([k, zh]) => [k, zh])),
  "en-US": new Map(ENTRIES.map(([k, , en]) => [k, en])),
  "ja-JP": new Map(ENTRIES.map(([k, , , ja]) => [k, ja])),
  "ru-RU": new Map(ENTRIES.map(([k, , , , ru]) => [k, ru])),
  "zh-TW": new Map(ENTRIES.map(([k, , , , , zhTW]) => [k, zhTW])),
  "ko-KR": new Map(ENTRIES.map(([k, , , , , , ko]) => [k, ko])),
  "es-ES": new Map(ENTRIES.map(([k, , , , , , , es]) => [k, es])),
  "pt-BR": new Map(ENTRIES.map(([k, , , , , , , , pt]) => [k, pt])),
  "vi-VN": new Map(ENTRIES.map(([k, , , , , , , , , vi]) => [k, vi])),
};

export function translate(lang: UiLanguage, key: string, vars?: Record<string, string | number>): string {
  let text = DICTS[lang].get(key) ?? DICTS["zh-CN"].get(key) ?? key;
  if (vars) {
    for (const [name, value] of Object.entries(vars)) text = text.replaceAll(`{${name}}`, String(value));
  }
  return text;
}

export function useI18n() {
  ensureBridge();
  const [lang, setLang] = useState<UiLanguage>(currentLanguage);
  useEffect(() => {
    const fn = () => setLang(currentLanguage);
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  }, []);
  return {
    lang,
    setLang: (next: UiLanguage) => setLanguage(next),
    t: (key: string, vars?: Record<string, string | number>) => translate(lang, key, vars),
    pluginName: (id: string, fallback: string) => {
      const key = `plugin.${id.replace(/^com\.artkit\./, "")}.name`;
      const value = translate(lang, key);
      return value === key ? fallback : value;
    },
    pluginSummary: (id: string, fallback: string) => {
      const key = `plugin.${id.replace(/^com\.artkit\./, "")}.summary`;
      const value = translate(lang, key);
      return value === key ? fallback : value;
    },
  };
}

/** Keep the shared language store in sync with persisted application settings. */
export function useLanguageSetting(language: string | undefined | null) {
  useEffect(() => {
    if (language) setLanguage(normalizeLanguage(language));
  }, [language]);
}

// Start DOM translation immediately for every webview (host shell and plugin windows).
ensureDomTranslator();