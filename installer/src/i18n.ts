// Installer / uninstaller localization (nine languages, system-language auto detection).
import { useEffect, useState } from "react";

export type InstallerLang =
  | "zh-CN"
  | "zh-TW"
  | "en-US"
  | "ja-JP"
  | "ru-RU"
  | "ko-KR"
  | "es-ES"
  | "pt-BR"
  | "vi-VN";

export const INSTALLER_LANGS: Array<{ id: InstallerLang; label: string }> = [
  { id: "zh-CN", label: "简体中文" },
  { id: "zh-TW", label: "繁體中文" },
  { id: "en-US", label: "English" },
  { id: "ja-JP", label: "日本語" },
  { id: "ru-RU", label: "Русский" },
  { id: "ko-KR", label: "한국어" },
  { id: "es-ES", label: "Español" },
  { id: "pt-BR", label: "Português" },
  { id: "vi-VN", label: "Tiếng Việt" },
];

const VALID_LANGS = new Set<string>(INSTALLER_LANGS.map((l) => l.id));
const KEY = "artkit.installer.language";

export function normalizeLang(v: unknown): InstallerLang {
  if (typeof v === "string") {
    const raw = v.trim().replace(/_/g, "-").toLowerCase();
    if (VALID_LANGS.has(v)) return v as InstallerLang;
    if (raw.startsWith("zh")) return /(tw|hk|mo|hant)/.test(raw) ? "zh-TW" : "zh-CN";
    if (raw.startsWith("ja")) return "ja-JP";
    if (raw.startsWith("ru")) return "ru-RU";
    if (raw.startsWith("ko")) return "ko-KR";
    if (raw.startsWith("es")) return "es-ES";
    if (raw.startsWith("pt")) return "pt-BR";
    if (raw.startsWith("vi")) return "vi-VN";
    if (raw.startsWith("en")) return "en-US";
  }
  return "en-US";
}

/** Map an OS locale (e.g. "zh-Hant-TW", "pt-PT", "fr-FR") to an installer language. */
export function mapSystemLocale(locale: string | null | undefined): InstallerLang {
  if (!locale) return "en-US";
  const raw = locale.trim().replace(/_/g, "-").toLowerCase();
  if (raw.startsWith("zh")) {
    if (/(tw|hk|mo|hant)/.test(raw)) return "zh-TW";
    if (/(cn|sg|hans)/.test(raw)) return "zh-CN";
    return "zh-CN";
  }
  if (raw.startsWith("ja")) return "ja-JP";
  if (raw.startsWith("ru")) return "ru-RU";
  if (raw.startsWith("ko")) return "ko-KR";
  if (raw.startsWith("es")) return "es-ES";
  if (raw.startsWith("pt")) return "pt-BR";
  if (raw.startsWith("vi")) return "vi-VN";
  if (raw.startsWith("en")) return "en-US";
  return "en-US";
}

/** Best-effort synchronous fallback using the WebView's own locale list. */
export function detectSystemLang(): InstallerLang {
  try {
    const list = [
      ...(Array.isArray(navigator.languages) ? navigator.languages : []),
      navigator.language,
    ].filter((v): v is string => typeof v === "string" && v.length > 0);
    for (const candidate of list) {
      const mapped = mapSystemLocale(candidate);
      if (mapped !== "en-US" || candidate.trim().toLowerCase().startsWith("en")) return mapped;
    }
  } catch {
    /* ignore */
  }
  return "en-US";
}

export function hasSavedInstallerLang(): boolean {
  try {
    return !!localStorage.getItem(KEY);
  } catch {
    return false;
  }
}

export function loadInstallerLang(): InstallerLang {
  try {
    const stored = localStorage.getItem(KEY);
    if (stored && VALID_LANGS.has(stored)) return stored as InstallerLang;
    if (stored) return normalizeLang(stored);
  } catch {
    /* ignore */
  }
  return detectSystemLang();
}

/** Apply the locale reported by Windows (used once on first launch before any saved choice). */
export function applySystemLocale(locale: string | null | undefined): InstallerLang {
  const next = mapSystemLocale(locale);
  if (!hasSavedInstallerLang()) {
    currentLang = next;
    for (const fn of langListeners) fn(next);
  }
  return next;
}

export function saveInstallerLang(lang: InstallerLang) {
  try {
    localStorage.setItem(KEY, lang);
  } catch {
    /* ignore */
  }
}

type Entry = [string, string, string, string, string, string, string, string, string, string];
const ENTRIES: Entry[] = [
  ["app.name", "铜锣烧工具箱", "ArtKit", "ArtKit", "ArtKit", "ArtKit", "ArtKit", "ArtKit", "ArtKit", "ArtKit"],
  ["app.tagline", "专业绘画辅助工具箱", "Professional painting toolkit", "絵描きのためのプロ向けツールキット", "Профессиональный набор инструментов для рисования", "專業繪畫輔助工具箱", "전문 페인팅 보조 도구 상자", "Caja de herramientas de ayuda para pintura profesional.", "Caixa de ferramentas de auxílio para pintura profissional", "Hộp dụng cụ hỗ trợ vẽ tranh chuyên nghiệp"],
  ["app.desc", "为你的创作工作流提供更高效的辅助工具。一个主程序，多个独立功能 —— 按需勾选安装，随时管理。", "Efficient helpers for your creative workflow. One main app with independent features — install only what you need and manage them anytime.", "創作ワークフローを効率化するツール。1 つのメインアプリと複数の独立した機能を、必要なものだけ選んでインストールし、いつでも管理できます。", "Удобные помощники для творческого процесса. Одно основное приложение и независимые функции — устанавливайте только нужное и управляйте в любое время.", "為你的創作工作流程提供更有效率的輔助工具。一個主程序，多個獨立功能 —— 按需勾選安裝，隨時管理。", "창의적인 작업 흐름을 위한 보다 효율적인 보조 도구를 제공하세요. 하나의 기본 프로그램, 여러 개의 독립적인 기능 - 필요에 따라 확인 및 설치하고 언제든지 관리할 수 있습니다.", "Proporcione herramientas auxiliares más eficientes para su flujo de trabajo creativo. Un programa principal, múltiples funciones independientes: verifique e instale según sea necesario, administre en cualquier momento.", "Forneça ferramentas auxiliares mais eficientes para seu fluxo de trabalho criativo. Um programa principal, múltiplas funções independentes - verifique e instale conforme necessário, gerencie a qualquer momento.", "Cung cấp các công cụ phụ trợ hiệu quả hơn cho quy trình làm việc sáng tạo của bạn. Một chương trình chính, nhiều chức năng độc lập - kiểm tra và cài đặt khi cần, quản lý bất cứ lúc nào."],
  ["step.welcome", "欢迎", "Welcome", "ようこそ", "Добро пожаловать", "歡迎", "환영", "bienvenido", "Bem-vindo", "Chào mừng"],
  ["step.plugins", "选择功能", "Features", "機能を選択", "Компоненты", "選擇功能", "기능 선택", "Seleccionar función", "Selecione a função", "Chọn chức năng"],
  ["step.location", "安装位置", "Location", "インストール先", "Папка установки", "安裝位置", "설치 위치", "Ubicación de instalación", "Local de instalação", "Vị trí lắp đặt"],
  ["step.done", "完成", "Finish", "完了", "Готово", "完成", "완료", "Finalizar", "Concluir", "Hoàn tất"],
  ["common.minimize", "最小化", "Minimize", "最小化", "Свернуть", "最小化", "최소화하다", "minimizar", "minimizar", "giảm thiểu"],
  ["common.close", "关闭", "Close", "閉じる", "Закрыть", "關閉", "닫기", "Cerrar", "Fechar", "Đóng"],
  ["common.cancel", "取消", "Cancel", "キャンセル", "Отмена", "取消", "취소", "Cancelar", "Cancelar", "Hủy"],
  ["common.browse", "浏览…", "Browse…", "参照…", "Обзор…", "瀏覽…", "찾아보기…", "Examinar…", "Procurar…", "Duyệt…"],
  ["common.pleaseWait", "请稍候…", "Please wait…", "しばらくお待ちください…", "Подождите…", "請稍候…", "잠시 기다려 주세요…", "Espere un momento…", "Aguarde…", "Vui lòng chờ…"],
  ["boot.failed", "安装程序启动失败", "Setup could not start", "インストーラーを起動できませんでした", "Не удалось запустить установщик", "安裝程式啟動失敗", "설치 프로그램을 시작하지 못했습니다.", "El instalador no pudo iniciar", "O instalador não conseguiu iniciar", "Trình cài đặt không khởi động được"],
  ["boot.init", "正在初始化安装程序…", "Initializing setup…", "インストーラーを初期化しています…", "Инициализация установщика…", "正在初始化安裝程式…", "설치 프로그램 초기화 중...", "Inicializando el instalador...", "Inicializando o instalador...", "Đang khởi chạy trình cài đặt..."],
  ["welcome.update", "检测到已安装 {name} v{old}，本次将更新到 v{new}；已安装功能的程序文件也会一并升级到安装包内版本（用户数据和素材不会丢失）。", "Detected {name} v{old}. This setup will update it to v{new} and upgrade installed features to the bundled versions. Your user data and assets will be kept.", "{name} v{old} がインストールされています。今回 v{new} に更新し、インストール済み機能も同梱バージョンへ更新します（ユーザーデータと素材は保持されます）。", "Обнаружена версия {name} v{old}. Установщик обновит её до v{new}, а также обновит установленные функции до версий из пакета. Ваши данные и материалы сохранятся.", "偵測到已安裝 {name} v{old}，本次將更新至 v{new}；已安裝功能的程式檔案也會一併升級至安裝包內版本（使用者資料和素材不會遺失）。", "{name} v{old}가 설치된 것으로 감지되었습니다. 이번에는 v{new}로 업데이트됩니다. 설치된 기능의 프로그램 파일도 설치 패키지의 버전으로 업그레이드됩니다(사용자 데이터 및 자료는 손실되지 않습니다).", "Se detecta que se ha instalado {name} v{old}. Esta vez se actualizará a v{new}; Los archivos de programa de las funciones instaladas también se actualizarán a la versión del paquete de instalación (los datos del usuario y los materiales no se perderán).", "É detectado que {name} v{old} foi instalado. Desta vez será atualizado para v{new}; os arquivos de programa das funções instaladas também serão atualizados para a versão do pacote de instalação (os dados e materiais do usuário não serão perdidos).", "Phát hiện thấy {name} v{old} đã được cài đặt. Lần này nó sẽ được cập nhật lên v{new}; các tập tin chương trình của các chức năng đã cài đặt cũng sẽ được nâng cấp lên phiên bản trong gói cài đặt (dữ liệu và tài liệu người dùng sẽ không bị mất)."],
  ["welcome.av", "如果 360 安全卫士 / 火绒等弹出“阻止修改系统重要文件”，请选择“允许本次操作”，或先把安装程序加入安全软件信任区。安装程序只会更新你选择的 ArtKit 安装目录，不会修改 Windows 系统文件。", "If your security software (such as 360 Total Security or Huorong) asks whether to block changes to system files, choose “Allow this operation” or add the setup to its trusted list. Setup only updates the ArtKit folder you selected and does not modify Windows system files.", "セキュリティソフト（360 セーフティや火绒など）が「重要なシステムファイルの変更をブロック」と表示した場合は、「今回の操作を許可」を選ぶか、インストーラーを信頼済みに追加してください。インストーラーは選択した ArtKit フォルダーのみを更新し、Windows のシステムファイルは変更しません。", "Если антивирус (например, 360 Total Security или Huorong) предложит заблокировать изменение системных файлов, выберите «Разрешить эту операцию» или добавьте установщик в список доверенных. Установщик обновляет только выбранную папку ArtKit и не изменяет системные файлы Windows.", "如果 360 安全衛士 / 火絨等彈出“阻止修改系統重要文件”，請選擇“允許本次操作”，或先把安裝程序加入安全軟體信任區。安裝程式只會更新你選擇的 ArtKit 安裝目錄，不會修改 Windows 系統檔案。", "360 보안 가드/틴더 등에서 \"중요한 시스템 파일 수정 방지\" 팝업이 뜰 경우, \"이 작업 허용\"을 선택하시거나, 먼저 보안 소프트웨어 신뢰 영역에 설치 프로그램을 추가해 주시기 바랍니다. 설치 프로그램은 선택한 ArtKit 설치 디렉터리만 업데이트하며 Windows 시스템 파일은 수정하지 않습니다.", "Si aparece \"Evitar la modificación de archivos importantes del sistema\" en 360 Security Guard/Tinder, etc., seleccione \"Permitir esta operación\" o agregue primero el programa de instalación a la zona de confianza del software de seguridad. El instalador solo actualizará el directorio de instalación de ArtKit que seleccionó y no modificará los archivos del sistema de Windows.", "Se 360 ​​Security Guard/Tinder, etc. aparecer \"Impedir modificação de arquivos importantes do sistema\", selecione \"Permitir esta operação\" ou adicione o programa de instalação à zona confiável do software de segurança primeiro. O instalador atualizará apenas o diretório de instalação do ArtKit selecionado e não modificará os arquivos de sistema do Windows.", "Nếu 360 Security Guard/Tinder, v.v. bật lên \"Ngăn chặn sửa đổi các tệp hệ thống quan trọng\", vui lòng chọn \"Cho phép thao tác này\" hoặc thêm chương trình cài đặt vào vùng tin cậy của phần mềm bảo mật trước. Trình cài đặt sẽ chỉ cập nhật thư mục cài đặt ArtKit mà bạn đã chọn và sẽ không sửa đổi các tệp hệ thống Windows."],
  ["welcome.noPayload", "当前安装程序未内嵌安装负载，无法执行安装。请使用 `npm run build:release` 重新构建。", "This setup does not contain the installation payload. Rebuild it with `npm run build:release`.", "このインストーラーにはインストール用データが含まれていません。`npm run build:release` で再ビルドしてください。", "Установщик не содержит данные для установки. Пересоберите его командой `npm run build:release`.", "目前安裝程式未內嵌安裝負載，無法執行安裝。請使用 `npm run build:release` 重新建構。", "현재 설치 프로그램은 설치 페이로드를 포함하지 않으며 설치를 수행할 수 없습니다. 다시 빌드하려면 `npm run build:release`를 사용하세요.", "El instalador actual no incorpora la carga útil de instalación y no puede realizar la instalación. Utilice `npm run build:release` para reconstruir.", "O instalador atual não incorpora a carga de instalação e não pode executar a instalação. Por favor, use `npm run build:release` para reconstruir.", "Trình cài đặt hiện tại không nhúng tải trọng cài đặt và không thể thực hiện cài đặt. Vui lòng sử dụng `npm run build:release` để xây dựng lại."],
  ["plugins.title", "选择要安装的功能", "Choose features to install", "インストールする機能を選択", "Выберите устанавливаемые функции", "選擇要安裝的功能", "설치할 기능 선택", "Seleccionar funciones para instalar", "Selecione recursos para instalar", "Chọn tính năng để cài đặt"],
  ["plugins.desc", "只安装你勾选的功能及其必要依赖。已安装的功能会锁定勾选，并自动升级到安装包内的新版本；卸载某个功能后如需重新安装，再次运行本安装程序并重新勾选即可。", "Only selected features and their required dependencies are installed. Already installed features stay selected and are upgraded to the bundled version. To reinstall a removed feature, run setup again and select it.", "選択した機能と必要な依存関係のみをインストールします。インストール済みの機能は選択済みで固定され、同梱の新しいバージョンへ自動更新されます。削除した機能を再インストールするには、もう一度インストーラーを実行して選択してください。", "Устанавливаются только выбранные функции и необходимые зависимости. Уже установленные функции отмечены и обновляются до версии из пакета. Чтобы вернуть удалённую функцию, снова запустите установщик и отметьте её.", "只安裝你勾選的功能及其必要依賴。已安裝的功能會鎖定勾選，並自動升級至安裝套件內的新版本；解除安裝某個功能後如需重新安裝，再次執行本安裝程式並重新勾選即可。", "확인한 기능과 필요한 종속성만 설치하세요. 설치된 기능은 잠기고 확인되며 설치 패키지의 새 버전으로 자동 업그레이드됩니다. 기능을 제거한 후 다시 설치해야 하는 경우 설치 프로그램을 다시 실행하고 다시 확인하면 됩니다.", "Instale únicamente las funciones que marcó y sus dependencias necesarias. Las funciones instaladas se bloquearán, comprobarán y se actualizarán automáticamente a la nueva versión en el paquete de instalación; Si necesita reinstalar una función después de desinstalarla, simplemente ejecute el programa de instalación nuevamente y vuelva a verificarlo.", "Instale apenas os recursos que você verificou e suas dependências necessárias. Os recursos instalados serão bloqueados e verificados e atualizados automaticamente para a nova versão no pacote de instalação; se você precisar reinstalar um recurso após desinstalá-lo, basta executar o programa de instalação novamente e verificá-lo novamente.", "Chỉ cài đặt các tính năng bạn đã kiểm tra và các tính năng phụ thuộc cần thiết của chúng. Các tính năng cài đặt sẽ bị khóa, kiểm tra và tự động nâng cấp lên phiên bản mới trong gói cài đặt; nếu bạn cần cài đặt lại một tính năng sau khi gỡ cài đặt nó, chỉ cần chạy lại chương trình cài đặt và kiểm tra lại."],
  ["plugins.detected", "已检测到 {count} 个已安装功能（{names}）。", "{count} installed feature(s) detected ({names}).", "インストール済みの機能が {count} 個見つかりました（{names}）。", "Обнаружено установленных функций: {count} ({names}).", "已偵測到 {count} 個已安裝功能（{names}）。", "{count} 설치된 기능({names})이 감지되었습니다.", "Se han detectado funciones instaladas de {count} ({names}).", "Os recursos instalados do {count} ({names}) foram detectados.", "Các tính năng được cài đặt {count} ({names}) đã được phát hiện."],
  ["plugins.updatable", "其中 {count} 个有新版本可更新：{names}，本次安装会自动升级。", "{count} of them have updates: {names}. They will be upgraded automatically.", "うち {count} 個に更新があります：{names}。今回のインストールで自動更新されます。", "Для {count} из них есть обновления: {names}. Они будут обновлены автоматически.", "其中 {count} 個有新版本可更新：{names}，本次安裝會自動升級。", "그중 {count}에는 업데이트할 수 있는 새 버전인 {names}가 있습니다. 이 설치는 자동으로 업그레이드됩니다.", "Entre ellos, {count} tiene una nueva versión actualizable: {names}. Esta instalación se actualizará automáticamente.", "Entre eles, o {count} possui uma nova versão que pode ser atualizada: {names}. Esta instalação será atualizada automaticamente.", "Trong số đó, {count} có phiên bản mới có thể cập nhật: {names}. Cài đặt này sẽ tự động nâng cấp."],
  ["plugins.latest", "都已是最新版本，将自动保留且不会重复占用空间。", "All are up to date and will be kept without using extra space.", "すべて最新版です。そのまま保持され、追加の容量は使用しません。", "Все уже обновлены и будут сохранены без дополнительного места.", "都已是最新版本，將自動保留且不會重複佔用空間。", "모두 최신 버전이므로 자동으로 유지되며 다시 공간을 차지하지 않습니다.", "Todas son las últimas versiones y se conservarán automáticamente y no volverán a ocupar espacio.", "Todas são as versões mais recentes e serão retidas automaticamente e não ocuparão espaço novamente.", "Chúng đều là những phiên bản mới nhất và sẽ được tự động giữ lại và sẽ không chiếm dung lượng nữa."],
  ["plugins.newer", "另有 {names} 已比安装包内版本更新，将保留不降级。", "{names} are newer than the bundled versions and will be kept unchanged.", "{names} は同梱バージョンより新しいため、ダウングレードせず保持します。", "{names} новее версий из пакета и будут сохранены без отката.", "另有 {names} 已比安裝包內版本更新，將保留不降級。", "또한 {names}는 설치 패키지의 버전보다 최신 버전이므로 다운그레이드되지 않습니다.", "Además, {names} es más reciente que la versión del paquete de instalación y no se degradará.", "Além disso, {names} é mais recente que a versão do pacote de instalação e não será rebaixado.", "Ngoài ra, {names} mới hơn phiên bản trong gói cài đặt và sẽ không bị hạ cấp."],
  ["plugins.updateBadge", "可更新 v{old} → v{new}", "Update v{old} → v{new}", "更新可能 v{old} → v{new}", "Доступно обновление v{old} → v{new}", "可更新 v{old} → v{new}", "업데이트 가능 v{old} → v{new}", "Actualizable v{old} → v{new}", "Atualizável v{old} → v{new}", "Có thể cập nhật v{old} → v{new}"],
  ["plugins.keepNewer", "已安装 v{ver} · 保留不降级", "Installed v{ver} · kept newer", "インストール済み v{ver} · ダウングレードせず保持", "Установлено v{ver} · сохранено без отката", "已安裝 v{ver} · 保留不降級", "v{ver} 설치됨 · 다운그레이드 없이 유지", "v{ver} instalado · Mantener sin degradar", "v{ver} instalado · Manter sem fazer downgrade", "Đã cài đặt v{ver} · Giữ nguyên mà không cần hạ cấp"],
  ["plugins.installedLatest", "已安装 v{ver} · 已是最新", "Installed v{ver} · up to date", "インストール済み v{ver} · 最新", "Установлено v{ver} · актуально", "已安裝 v{ver} · 已是最新", "v{ver} 설치됨 · 이미 최신 버전", "v{ver} instalado · Ya es el último", "v{ver} instalado · Já é o mais recente", "Đã cài đặt v{ver} · Đã là bản mới nhất"],
  ["plugins.recommended", "推荐", "Recommended", "おすすめ", "Рекомендуется", "推薦", "추천하다", "recomendar", "recomendar", "gợi ý"],
  ["plugins.shortcut", "快捷键 {key}", "Shortcut {key}", "ショートカット {key}", "Горячая клавиша {key}", "快捷鍵 {key}", "바로가기 키 {key}", "Tecla de acceso directo {key}", "Tecla de atalho {key}", "Phím tắt {key}"],
  ["plugins.lockedUpdateTip", "已安装 v{old}，将自动更新到 v{new}；如需卸载，请在 {name} 首页中操作", "Installed v{old}; will update automatically to v{new}. To uninstall, open {name} Home.", "v{old} がインストール済みです。v{new} へ自動更新されます。削除するには {name} のホームで操作してください。", "Установлено v{old}; будет обновлено до v{new}. Чтобы удалить, откройте главную {name}.", "已安裝 v{old}，將自動更新至 v{new}；如需卸載，請在 {name} 首頁操作", "v{old}가 설치되었으며 v{new}로 자동 업데이트됩니다. 제거해야 하는 경우 {name} 홈페이지에서 작업하세요.", "v{old} se ha instalado y se actualizará automáticamente a v{new}; Si necesita desinstalar, opere en la página de inicio de {name}.", "v{old} foi instalado e será atualizado automaticamente para v{new}; se precisar desinstalar, opere na página inicial do {name}", "v{old} đã được cài đặt và sẽ được tự động cập nhật lên v{new}; nếu bạn cần gỡ cài đặt, vui lòng thao tác trên trang chủ {name}"],
  ["plugins.lockedNewerTip", "已安装 v{old} 比安装包内版本更新，将保留不降级", "Installed v{old} is newer than the bundled version and will be kept.", "インストール済みの v{old} は同梱バージョンより新しいため、そのまま保持します。", "Установленная v{old} новее версии из пакета и будет сохранена.", "已安裝 v{old} 比安裝包內版本更新，將保留不降級", "설치된 v{old}는 설치 패키지의 버전보다 최신 버전이므로 다운그레이드하지 않고도 유지됩니다.", "El v{old} instalado es más reciente que la versión del paquete de instalación y se conservará sin degradarlo.", "O v{old} instalado é mais recente que a versão no pacote de instalação e será mantido sem downgrade.", "v{old} đã cài đặt mới hơn phiên bản trong gói cài đặt và sẽ được giữ lại mà không hạ cấp."],
  ["plugins.lockedKeepTip", "已安装功能会自动保留；如需卸载，请在 {name} 首页中操作", "Installed features are kept automatically. To uninstall, open {name} Home.", "インストール済み機能は自動的に保持されます。削除するには {name} のホームで操作してください。", "Установленные функции сохраняются автоматически. Чтобы удалить, откройте главную {name}.", "已安裝功能會自動保留；如需卸載，請在 {name} 首頁操作", "설치된 기능은 자동으로 유지됩니다. 제거해야 하는 경우 {name} 홈페이지에서 작업하세요.", "Las funciones instaladas se conservarán automáticamente; Si necesita desinstalar, opere en la página de inicio de {name}.", "As funções instaladas serão mantidas automaticamente; se precisar desinstalar, opere na página inicial do {name}", "Các chức năng đã cài đặt sẽ tự động được giữ lại; nếu bạn cần gỡ cài đặt, vui lòng thao tác trên trang chủ {name}"],
  ["perms.screen_capture", "屏幕捕获", "Screen capture", "画面キャプチャ", "Захват экрана", "螢幕捕獲", "화면 캡처", "captura de pantalla", "captura de tela", "chụp màn hình"],
  ["perms.clipboard", "剪贴板", "Clipboard", "クリップボード", "Буфер обмена", "剪貼簿", "클립보드", "portapapeles", "área de transferência", "bìa kẹp hồ sơ"],
  ["perms.global_shortcut", "全局快捷键", "Global shortcuts", "グローバルショートカット", "Глобальные горячие клавиши", "全域快速鍵", "전역 단축키", "Teclas de acceso directo globales", "Teclas de atalho globais", "Phím tắt chung"],
  ["perms.storage", "本地存储", "Local storage", "ローカルストレージ", "Локальное хранилище", "本地儲存", "로컬 저장소", "almacenamiento local", "armazenamento local", "lưu trữ cục bộ"],
  ["perms.overlay_window", "遮罩窗口", "Overlay window", "オーバーレイウィンドウ", "Оверлейное окно", "遮罩窗口", "마스크 창", "Ventana de máscara", "Janela de máscara", "Cửa sổ mặt nạ"],
  ["perms.file_dialog", "文件对话框", "File dialog", "ファイルダイアログ", "Диалог файлов", "文件對話框", "파일 대화상자", "diálogo de archivo", "caixa de diálogo de arquivo", "hộp thoại tập tin"],
  ["perms.file_write", "下载与保存", "Download and save", "ダウンロードと保存", "Загрузка и сохранение", "下載與儲存", "다운로드 및 저장", "Descargar y guardar", "Baixe e salve", "Tải xuống và lưu"],
  ["perms.network", "联网访问", "Internet access", "ネットワークアクセス", "Доступ к сети", "聯網存取", "인터넷 접속", "acceso a Internet", "acesso à Internet", "truy cập Internet"],
  ["perms.floating_window", "悬浮窗口", "Floating window", "フローティングウィンドウ", "Плавающее окно", "懸浮窗口", "부동 창", "ventana flotante", "janela flutuante", "cửa sổ nổi"],
  ["perms.click_through", "鼠标穿透", "Click-through", "クリック透過", "Прозрачность для кликов", "滑鼠穿透", "마우스 침투", "penetración del ratón", "penetração do rato", "sự xâm nhập của chuột"],
  ["perms.plugin_comm", "功能通信", "Feature communication", "機能間通信", "Обмен данными между функциями", "功能通訊", "기능적 의사소통", "comunicación funcional", "comunicação funcional", "giao tiếp chức năng"],
  ["location.title", "选择安装位置", "Choose install location", "インストール先を選択", "Выберите папку установки", "選擇安裝位置", "설치 위치 선택", "Seleccione la ubicación de instalación", "Selecione o local de instalação", "Chọn vị trí cài đặt"],
  ["location.dir", "安装目录", "Install folder", "インストール先フォルダー", "Папка установки", "安裝目錄", "설치 디렉터리", "Directorio de instalación", "Diretório de instalação", "Thư mục cài đặt"],
  ["location.placeholder", "例如 D:\\Software\\ArtKit", "e.g. D:\\Software\\ArtKit", "例：D:\\Software\\ArtKit", "Например, D:\\Software\\ArtKit", "例如 D:\\Software\\ArtKit", "예를 들어 D:\\Software\\ArtKit", "Por ejemplo D:\\Software\\ArtKit", "Por exemplo D:\\Software\\ArtKit", "Ví dụ D:\\Software\\ArtKit"],
  ["location.checking", "正在检查目录…", "Checking folder…", "フォルダーを確認しています…", "Проверка папки…", "正在檢查目錄…", "디렉터리 확인 중…", "Comprobando directorio…", "Verificando diretório…", "Đang kiểm tra thư mục…"],
  ["location.noSpace", "磁盘空间不足：需要约 {need}（含 32 MB 预留），该磁盘可用 {free}。请更换安装目录或清理磁盘。", "Not enough disk space: about {need} required (including 32 MB reserve), {free} available. Choose another folder or free up space.", "ディスク容量が不足しています：約 {need}（32 MB の予備を含む）が必要ですが、空き容量は {free} です。別のフォルダーを選ぶか、容量を空けてください。", "Недостаточно места на диске: требуется около {need} (включая резерв 32 МБ), доступно {free}. Выберите другую папку или освободите место.", "磁碟空間不足：需要約 {need}（含 32 MB 預留），該磁碟可用 {free}。請更換安裝目錄或清理磁碟。", "디스크 공간 부족: 약 {need} 필요(32MB 예약), 이 디스크에서 {free} 사용 가능. 설치 디렉터리를 변경하거나 디스크를 정리하세요.", "Espacio en disco insuficiente: se requiere aproximadamente {need} (con 32 MB reservados), {free} disponible en este disco. Cambie el directorio de instalación o limpie el disco.", "Espaço em disco insuficiente: aproximadamente {need} necessário (com 32 MB reservados), {free} disponível neste disco. Altere o diretório de instalação ou limpe o disco.", "Dung lượng đĩa không đủ: cần khoảng {need} (dành riêng 32 MB), {free} có sẵn trên đĩa này. Vui lòng thay đổi thư mục cài đặt hoặc dọn dẹp đĩa."],
  ["location.upgrade", "将升级", "Upgrade", "アップグレード", "Обновление", "將升級", "업그레이드됩니다", "será actualizado", "será atualizado", "sẽ được nâng cấp"],
  ["location.install", "将安装", "Install", "インストール", "Установка", "將安裝", "설치할 것이다", "instalará", "irá instalar", "sẽ cài đặt"],
  ["location.appLine", "ArtKit {ver}{old} + {count} 个功能", "ArtKit {ver}{old} + {count} feature(s)", "ArtKit {ver}{old} + {count} 個の機能", "ArtKit {ver}{old} + функций: {count}", "ArtKit {ver}{old} + {count} 個功能", "ArtKit {ver}{old} + {count} 기능", "Funciones ArtKit {ver}{old} + {count}", "Funções ArtKit {ver}{old} + {count}", "Các chức năng ArtKit {ver}{old} + {count}"],
  ["location.prevVersion", "（原 v{ver}）", " (was v{ver})", "（以前 v{ver}）", " (ранее v{ver})", "（原 v{ver}）", "(이전 v{ver})", "(anteriormente v{ver})", "(anteriormente v{ver})", "(trước đây là v{ver})"],
  ["location.spaceLabel", "程序占用空间（含必要依赖）", "Disk space required (including dependencies)", "必要なディスク容量（依存関係を含む）", "Требуется места на диске (с зависимостями)", "程式佔用空間（含必要依賴）", "프로그램이 차지하는 공간(필요한 종속성 포함)", "El espacio ocupado por el programa (incluidas las dependencias necesarias)", "O espaço ocupado pelo programa (incluindo dependências necessárias)", "Không gian bị chiếm bởi chương trình (bao gồm cả các phần phụ thuộc cần thiết)"],
  ["location.approx", "约 {size}", "About {size}", "約 {size}", "Около {size}", "約 {size}", "{size} 소개", "Acerca de {size}", "Sobre {size}", "Giới thiệu về {size}"],
  ["location.desktop", "创建桌面快捷方式", "Create desktop shortcut", "デスクトップにショートカットを作成", "Создать ярлык на рабочем столе", "建立桌面快捷方式", "바탕화면 바로가기 만들기", "Crear acceso directo en el escritorio", "Criar atalho na área de trabalho", "Tạo lối tắt trên màn hình"],
  ["location.launch", "安装完成后启动 {name}", "Launch {name} after installation", "インストール完了後に {name} を起動", "Запустить {name} после установки", "安裝完成後啟動 {name}", "설치가 완료되면 {name}를 시작하세요.", "Una vez completada la instalación, inicie {name}", "Após a conclusão da instalação, inicie {name}", "Sau khi cài đặt hoàn tất, hãy khởi động {name}"],
  ["installing.title", "正在安装 {name}", "Installing {name}", "{name} をインストールしています", "Установка {name}", "正在安裝 {name}", "{name} 설치", "Instalación de {name}", "Instalando {name}", "Cài đặt {name}"],
  ["installing.keepOpen", "安装过程中请勿关闭此窗口…", "Do not close this window during installation…", "インストール中はこのウィンドウを閉じないでください…", "Не закрывайте это окно во время установки…", "安裝過程中請勿關閉此視窗…", "설치 중에는 이 창을 닫지 마십시오...", "No cierre esta ventana durante la instalación...", "Não feche esta janela durante a instalação...", "Không đóng cửa sổ này trong khi cài đặt..."],
  ["installing.action", "正在安装", "Installing", "インストール中", "Установка", "正在安裝", "설치 중", "Instalación", "Instalando", "Đang cài đặt"],
  ["done.updated", "更新完成", "Update complete", "更新が完了しました", "Обновление завершено", "更新完成", "업데이트 완료", "Actualización completada", "Atualização concluída", "Cập nhật hoàn tất"],
  ["done.installed", "安装完成", "Installation complete", "インストールが完了しました", "Установка завершена", "安裝完成", "설치 완료", "Instalación completada", "Instalação concluída", "Cài đặt hoàn tất"],
  ["done.summary", "{name} {ver} 已{action}到 {dir}", "{name} {ver} has been {action} to {dir}", "{name} {ver} を {dir} に{action}しました", "{name} {ver} {action} в {dir}", "{name} {ver} 已{action}到 {dir}", "{name} {ver}는 {action}에서 {dir}로 변경되었습니다.", "{name} {ver} ha sido {action} a {dir}", "{name} {ver} foi {action} para {dir}", "{name} {ver} đã được {action} thành {dir}"],
  ["done.actionUpdated", "更新", "updated", "更新", "обновлён", "更新", "고쳐 쓰다", "renovar", "renovar", "gia hạn"],
  ["done.actionInstalled", "安装", "installed", "インストール", "установлен", "安裝", "설치하다", "Instalar", "Instalar", "Cài đặt"],
  ["done.upgradedFeatures", "已升级 {count} 个功能：{names}", "Upgraded {count} feature(s): {names}", "{count} 個の機能を更新しました：{names}", "Обновлено функций: {count} — {names}", "已升級 {count} 功能：{names}", "{count} 기능 업그레이드: {names}", "Características de {count} actualizadas: {names}", "Recursos {count} atualizados: {names}", "Tính năng {count} được nâng cấp: {names}"],
  ["done.noFeatures", "仅安装了主程序，未安装任何功能", "Only the main app was installed; no features selected", "メインアプリのみインストールされ、機能は選択されていません", "Установлено только основное приложение, функции не выбраны", "僅安裝了主程序，未安裝任何功能", "기본 프로그램만 설치되고 기능은 설치되지 않습니다.", "Solo está instalado el programa principal, no hay funciones instaladas.", "Apenas o programa principal está instalado, nenhum recurso está instalado", "Chỉ cài đặt chương trình chính, không cài đặt tính năng nào"],
  ["done.updatedTag", "已更新", "Updated", "更新済み", "Обновлено", "已更新", "업데이트됨", "actualizado", "atualizado", "đã cập nhật"],
  ["done.elapsed", "耗时 {value}", "Elapsed {value}", "所要時間 {value}", "Затрачено {value}", "耗時 {value}", "시간이 많이 걸리는 {value}", "Consume mucho tiempo {value}", "{value} demorado", "Tốn thời gian {value}"],
  ["done.written", "写入 {value}", "Written {value}", "書き込み {value}", "Записано {value}", "寫入 {value}", "{value} 쓰기", "Escribe {value}", "Escreva {value}", "Viết {value}"],
  ["done.launched", "{name}已启动", "{name} has started", "{name} を起動しました", "{name} запущен", "{name}已啟動", "{name}가 시작되었습니다", "{name} ha comenzado", "{name} começou", "{name} đã bắt đầu"],
  ["done.manualLaunch", "请手动启动 {name}", "Please launch {name} manually", "{name} を手動で起動してください", "Запустите {name} вручную", "請手動啟動 {name}", "{name}를 수동으로 시작하십시오", "Inicie {name} manualmente", "Por favor, inicie o {name} manualmente", "Vui lòng khởi động {name} theo cách thủ công"],
  ["done.notLaunched", "未自动启动 {name}", "{name} was not launched automatically", "{name} は自動起動されませんでした", "{name} не был запущен автоматически", "未自動啟動 {name}", "{name}가 자동으로 시작되지 않습니다.", "{name} no se inicia automáticamente", "{name} não é iniciado automaticamente", "{name} không được khởi động tự động"],
  ["done.uninstaller", "卸载程序：{path}", "Uninstaller: {path}", "アンインストーラー：{path}", "Деинсталлятор: {path}", "卸載程式：{path}", "제거 프로그램: {path}", "Desinstalador: {path}", "Desinstalador: {path}", "Trình gỡ cài đặt: {path}"],
  ["done.seconds", "{n} 秒", "{n} s", "{n} 秒", "{n} с", "{n} 秒", "{n}초", "{n} segundos", "{n} segundos", "{n} giây"],
  ["footer.select", "选择功能并安装", "Select features and install", "機能を選んでインストール", "Выбрать функции и установить", "選擇功能並安裝", "기능 선택 및 설치", "Seleccionar funciones e instalar", "Selecione recursos e instale", "Chọn tính năng và cài đặt"],
  ["footer.selected", "已选 {sel} / {total} 个可用功能", "{sel} of {total} available features selected", "利用可能な機能 {total} 個中 {sel} 個を選択", "Выбрано {sel} из {total} доступных функций", "已選 {sel} / {total} 個可用功能", "{sel} / {total} 사용 가능한 기능 선택됨", "Funciones disponibles {sel} / {total} seleccionadas", "Funções disponíveis {sel} / {total} selecionadas", "Đã chọn các chức năng có sẵn của {sel} / {total}"],
  ["footer.selectedInstalled", "· 其中 {count} 个已安装{updates}", "· {count} already installed{updates}", "· うち {count} 個はインストール済み{updates}", "· уже установлено: {count}{updates}", "· 其中 {count} 個已安裝{updates}", "· 그 중 {count}에는 {updates}가 설치되어 있습니다.", "· {count} de ellos tienen instalado {updates}", "· {count} deles têm {updates} instalado", "· {count} trong số họ đã cài đặt {updates}"],
  ["footer.updates", "（{count} 个将更新）", " ({count} will update)", "（{count} 個を更新）", " (обновится: {count})", "（{count} 個將更新）", "({count}가 업데이트됩니다)", "({count} se actualizará)", "({count} será atualizado)", "({count} sẽ được cập nhật)"],
  ["footer.kept", "将保留", "will be kept", "保持されます", "будут сохранены", "將保留", "유지됩니다", "será retenido", "será retido", "sẽ được giữ lại"],
  ["footer.approx", "· 约 {size}", "· about {size}", "· 約 {size}", "· около {size}", "· 約 {size}", "· {size} 소개", "· Acerca de {size}", "· Sobre {size}", "· Giới thiệu về {size}"],
  ["footer.prev", "上一步", "Back", "戻る", "Назад", "上一步", "이전", "Atrás", "Voltar", "Quay lại"],
  ["footer.next", "下一步", "Next", "次へ", "Далее", "下一步", "다음", "Siguiente", "Avançar", "Tiếp theo"],
  ["footer.start", "开始安装", "Install", "インストール開始", "Установить", "開始安裝", "설치 시작", "Iniciar instalación", "Iniciar instalação", "Bắt đầu cài đặt"],
  ["footer.launch", "启动 {name}", "Launch {name}", "{name} を起動", "Запустить {name}", "啟動 {name}", "{name} 시작", "Iniciar {name}", "Iniciar {name}", "Bắt đầu {name}"],
  ["footer.finish", "完成", "Finish", "完了", "Готово", "完成", "완료", "Finalizar", "Concluir", "Hoàn tất"],
  ["stage.prepare", "准备安装目录", "Preparing install folder", "インストール先を準備中", "Подготовка папки", "準備安裝目錄", "설치 디렉터리 준비", "Preparar directorio de instalación", "Preparar diretório de instalação", "Chuẩn bị thư mục cài đặt"],
  ["stage.core", "写入主程序", "Writing main app", "メインアプリを書き込み中", "Запись основного приложения", "寫入主程式", "메인 프로그램 작성", "escribir el programa principal", "Escrever programa principal", "Viết chương trình chính"],
  ["stage.features", "安装所选功能", "Installing selected features", "選択した機能をインストール中", "Установка выбранных функций", "安裝所選功能", "선택한 기능 설치", "Instalar funciones seleccionadas", "Instalar recursos selecionados", "Cài đặt các tính năng đã chọn"],
  ["stage.shortcuts", "创建快捷方式", "Creating shortcuts", "ショートカットを作成中", "Создание ярлыков", "建立快捷方式", "바로가기 만들기", "Crear acceso directo", "Criar atalho", "Tạo lối tắt"],
  ["stage.register", "注册卸载信息", "Registering uninstaller", "アンインストール情報を登録中", "Регистрация деинсталлятора", "註冊卸載訊息", "제거 정보 등록", "Registrar información de desinstalación", "Registrar informações de desinstalação", "Đăng ký thông tin gỡ cài đặt"],
  ["stage.launch", "启动 {name}", "Launching {name}", "{name} を起動中", "Запуск {name}", "啟動 {name}", "{name} 시작", "Iniciar {name}", "Iniciar {name}", "Bắt đầu {name}"],
  ["stage.done", "完成", "Done", "完了", "Готово", "完成", "완료", "Finalizar", "Concluir", "Hoàn tất"],
  ["stage.wait", "准备中", "Preparing", "準備中", "Подготовка", "準備中", "준비중", "En preparación", "Em preparação", "Đang chuẩn bị"],
  ["uninstall.title", "卸载 {name}", "Uninstall {name}", "{name} をアンインストール", "Удаление {name}", "卸載 {name}", "{name} 제거", "Desinstalar {name}", "Desinstalar {name}", "Gỡ cài đặt {name}"],
  ["uninstall.desc", "将从以下位置移除 ArtKit 主程序、已安装功能、快捷方式以及卸载注册表项{ver}：", "ArtKit, installed features, shortcuts, and the Windows uninstall entry will be removed from{ver}:", "次の場所から ArtKit 本体、インストール済み機能、ショートカット、アンインストール登録情報{ver}を削除します：", "Из следующей папки будут удалены ArtKit, установленные функции, ярлыки и запись об удалении{ver}:", "將從下列位置移除 ArtKit 主程式、已安裝功能、捷徑以及卸載登錄機碼{ver}：", "기본 ArtKit 프로그램, 설치된 기능, 바로 가기 및 제거 레지스트리 키 {ver}가 다음에서 제거됩니다.", "El programa principal ArtKit, las funciones instaladas, los accesos directos y la clave de registro de desinstalación {ver} se eliminarán de:", "O programa ArtKit principal, recursos instalados, atalhos e chave de registro de desinstalação {ver} serão removidos de:", "Chương trình ArtKit chính, các tính năng đã cài đặt, phím tắt và khóa đăng ký gỡ cài đặt {ver} sẽ bị xóa khỏi:"],
  ["uninstall.curVer", "（当前版本 v{ver}）", " (current version v{ver})", "（現在のバージョン v{ver}）", " (текущая версия v{ver})", "（目前版本 v{ver}）", "(현재 버전 v{ver})", "(versión actual v{ver})", "(versão atual v{ver})", "(phiên bản hiện tại v{ver})"],
  ["uninstall.notFound", "未检测到安装目录", "Install folder not found", "インストール先が見つかりません", "Папка установки не найдена", "未偵測到安裝目錄", "설치 디렉터리가 감지되지 않음", "Directorio de instalación no detectado", "Diretório de instalação não detectado", "Thư mục cài đặt không được phát hiện"],
  ["uninstall.userData", "同时删除我的用户数据", "Also delete my user data", "ユーザーデータも削除", "Также удалить мои данные", "同時刪除我的用戶數據", "내 사용자 데이터도 삭제하세요.", "Eliminar también mis datos de usuario", "Excluir também meus dados de usuário", "Đồng thời xóa dữ liệu người dùng của tôi"],
  ["uninstall.userDataDesc", "将永久删除取色历史、参考图库、素材库、收藏夹与软件设置（{dir}{missing}）。不勾选则保留这些数据，重新安装 ArtKit 并勾选相应功能后仍可继续使用。", "Permanently deletes color history, reference library, asset library, favorites, and app settings ({dir}{missing}). If unchecked, this data is kept and will still be available after reinstalling ArtKit and selecting the features.", "色履歴、参考画像、素材ライブラリ、お気に入り、アプリ設定（{dir}{missing}）を完全に削除します。チェックしない場合は保持され、ArtKit を再インストールして機能を選択すれば引き続き使用できます。", "Будут безвозвратно удалены история цветов, библиотека референсов, материалы, избранное и настройки ({dir}{missing}). Если не отмечать, данные сохранятся и будут доступны после переустановки ArtKit.", "將永久刪除取色歷史、參考圖庫、素材庫、收藏夾與軟體設定（{dir}{missing}）。不勾選則保留這些數據，重新安裝 ArtKit 並勾選對應功能後仍可繼續使用。", "색상 선택 내역, 참조 라이브러리, 재료 라이브러리, 즐겨찾기 및 소프트웨어 설정({dir}{missing})이 영구적으로 삭제됩니다. 선택을 취소하면 데이터가 유지됩니다. ArtKit을 재설치하고 해당 기능을 확인한 후 계속 사용하실 수 있습니다.", "El historial de selección de colores, la biblioteca de referencia, la biblioteca de materiales, los favoritos y la configuración del software ({dir}{missing}) se eliminarán permanentemente. Si no se marca, los datos se conservarán. Puede continuar usándolo después de reinstalar ArtKit y verificar las funciones correspondientes.", "O histórico de seleção de cores, biblioteca de referência, biblioteca de materiais, favoritos e configurações de software ({dir}{missing}) serão excluídos permanentemente. Se desmarcado, os dados serão retidos. Você pode continuar a usá-lo após reinstalar o ArtKit e verificar as funções correspondentes.", "Lịch sử lựa chọn màu sắc, thư viện tham khảo, thư viện tài liệu, mục yêu thích và cài đặt phần mềm ({dir}{missing}) sẽ bị xóa vĩnh viễn. Nếu bỏ chọn, dữ liệu sẽ được giữ lại. Bạn có thể tiếp tục sử dụng nó sau khi cài đặt lại ArtKit và kiểm tra các chức năng tương ứng."],
  ["uninstall.missing", "，当前未检测到数据", ", no data found currently", "（現在データは見つかりません）", " (данные пока не найдены)", "，目前未偵測到數據", ", 현재 감지된 데이터가 없습니다", ", actualmente no se detectan datos", ", nenhum dado foi detectado no momento", ", hiện tại không có dữ liệu nào được phát hiện"],
  ["uninstall.inProgress", "正在卸载 {name}", "Uninstalling {name}", "{name} をアンインストールしています", "Удаление {name}", "正在卸載 {name}", "{name} 제거 중", "Desinstalación de {name}", "Desinstalando {name}", "Gỡ cài đặt {name}"],
  ["uninstall.removing", "正在卸载", "Uninstalling", "アンインストール中", "Удаление", "正在解除安裝", "제거 중", "Desinstalando", "Desinstalando", "Đang gỡ cài đặt"],
  ["uninstall.done", "卸载完成", "Uninstallation complete", "アンインストールが完了しました", "Удаление завершено", "解除安裝完成", "제거 완료", "Desinstalación completada", "Desinstalação concluída", "Gỡ cài đặt hoàn tất"],
  ["uninstall.footer", "{name} 卸载程序 · 保留数据时不会删除 {dir}", "{name} uninstaller · kept data will not be deleted from {dir}", "{name} アンインストーラー · データを保持する場合 {dir} は削除されません", "Деинсталлятор {name} · при сохранении данные в {dir} не удаляются", "{name} 卸載程式 · 保留資料時不會刪除 {dir}", "{name} 제거 프로그램 · 데이터를 유지하는 동안 {dir}를 삭제하지 않습니다", "Desinstalador {name} · No elimina {dir} mientras conserva datos", "Desinstalador {name} · Não exclui {dir} enquanto retém dados", "Trình gỡ cài đặt {name} · Không xóa {dir} trong khi vẫn giữ lại dữ liệu"],
  ["uninstall.action", "卸载 {name}", "Uninstall {name}", "{name} をアンインストール", "Удалить {name}", "卸載 {name}", "{name} 제거", "Desinstalar {name}", "Desinstalar {name}", "Gỡ cài đặt {name}"],
  ["listSeparator", "、", ", ", "、", ", ", "、", ",", ",", ",", ","],
  ["plugin.color-picker.name", "取色器", "Color Picker", "スポイト", "Пипетка", "取色器", "색상 추출기", "Selector de color", "Conta-gotas", "Bộ chọn màu"],
  ["plugin.color-picker.desc", "屏幕取色、调色面板与六款绘画软件颜色同步。", "Screen color picker, palette panel, and color sync with six painting programs.", "画面からの色取得、カラーパネル、6 種類の絵描きソフトとの色同期。", "Пипетка с экрана, палитра и синхронизация цвета с шестью программами для рисования.", "螢幕取色、調色面板與六款繪畫軟體顏色同步。", "화면 색상 선택기와 색상 조정 패널은 6가지 페인팅 소프트웨어의 색상과 동기화됩니다.", "El selector de color de la pantalla y el panel de ajuste de color están sincronizados con los colores de seis programas de pintura.", "O seletor de cores da tela e o painel de ajuste de cores são sincronizados com as cores de seis softwares de pintura.", "Màn hình chọn màu và bảng điều chỉnh màu được đồng bộ với màu của 6 phần mềm vẽ tranh."],
  ["plugin.reference-finder.name", "找参考", "Reference Search", "参考画像検索", "Поиск референсов", "找參考", "레퍼런스 검색", "Buscar referencias", "Buscar referências", "Tìm tham khảo"],
  ["plugin.reference-finder.desc", "多来源搜图，支持减少 AI 图与中英日关键词翻译。", "Multi-source image search with AI-image filtering and Chinese/English/Japanese keyword translation.", "複数の検索元から画像を検索。AI 画像の除外と中英日のキーワード翻訳に対応。", "Поиск изображений из нескольких источников с фильтрацией ИИ-картинок и переводом ключевых слов.", "多來源搜圖，支援減少 AI 圖與中英日關鍵字翻譯。", "다양한 소스에서 이미지를 검색하고, AI 이미지 축소와 중국어, 영어, 일본어 키워드 번역을 지원합니다.", "Busque imágenes de múltiples fuentes, admita la reducción de imágenes de IA y la traducción de palabras clave en chino, inglés y japonés.", "Pesquise imagens de várias fontes, suporte à redução de imagens de IA e tradução de palavras-chave em chinês, inglês e japonês.", "Tìm kiếm hình ảnh từ nhiều nguồn, hỗ trợ giảm thiểu hình ảnh AI và dịch từ khóa tiếng Trung, tiếng Anh, tiếng Nhật."],
  ["plugin.reference-board.name", "参考画布", "Reference Board", "参考ボード", "Доска референсов", "參考畫布", "레퍼런스 보드", "Tablero de referencias", "Quadro de referências", "Bảng tham khảo"],
  ["plugin.reference-board.desc", "多画布整理参考图，支持单图 / 多图浮窗。", "Organize references on multiple boards with single- and multi-image floating windows.", "複数のボードで参考画像を整理。単一・複数画像のフローティング表示に対応。", "Организация референсов на нескольких досках с плавающими окнами.", "多畫布整理參考圖，支援單圖 / 多圖浮窗。", "여러 캔버스에 참조 사진을 구성하고 단일 사진/여러 사진 부동 창을 지원합니다.", "Organice imágenes de referencia en múltiples lienzos y admita ventanas flotantes de una o varias imágenes.", "Organize imagens de referência em várias telas e suporte janelas flutuantes de imagem única/várias imagens.", "Sắp xếp các hình ảnh tham chiếu trên nhiều khung vẽ và hỗ trợ các cửa sổ nổi hình ảnh đơn/nhiều hình ảnh."],
  ["plugin.asset-library.name", "素材库", "Asset Library", "素材ライブラリ", "Библиотека материалов", "素材庫", "소재 라이브러리", "Biblioteca de recursos", "Biblioteca de ativos", "Thư viện tư liệu"],
  ["plugin.asset-library.desc", "整理、收藏本地绘画参考素材。", "Organize and collect local painting reference assets.", "ローカルの絵画用参考素材を整理・保存します。", "Упорядочивайте и храните локальные справочные материалы.", "整理、收藏本地繪畫參考。", "지역 그림 참고 자료를 정리하고 수집합니다.", "Organizar y recopilar materiales de referencia de pintura local.", "Organize e colete materiais de referência de pintura local.", "Tổ chức và thu thập tài liệu tham khảo hội họa địa phương."],
  ["plugin.auto-save.name", "自动保存", "Auto Save", "自動保存", "Автосохранение", "自動儲存", "자동 저장", "Guardado automático", "Salvamento automático", "Tự động lưu"],
  ["plugin.auto-save.desc", "识别六款绘画软件与自定义程序，定时模拟 Ctrl+S 保存。", "Detects six painting programs and custom apps, then sends Ctrl+S on a schedule.", "6 種類の絵描きソフトとカスタムアプリを認識し、定期的に Ctrl+S で保存します。", "Распознаёт шесть программ для рисования и пользовательские приложения и периодически отправляет Ctrl+S.", "辨識六款繪畫軟體與自訂程序，定時模擬 Ctrl+S 保存。", "6개의 페인팅 소프트웨어와 사용자 정의 프로그램을 식별하고 Ctrl+S를 시뮬레이션하여 일정한 간격으로 저장합니다.", "Identifique seis software de pintura y programas personalizados, y simule Ctrl+S para guardar a intervalos regulares.", "Identifique seis softwares de pintura e programas personalizados e simule Ctrl+S para salvar em intervalos regulares.", "Xác định sáu phần mềm vẽ tranh và chương trình tùy chỉnh, đồng thời mô phỏng Ctrl+S để lưu đều đặn."],
  ["plugin.brush-boost.name", "性能优化", "Performance Boost", "パフォーマンス最適化", "Оптимизация производительности", "效能最佳化", "성능 최적화", "Optimización de rendimiento", "Otimização de desempenho", "Tối ưu hiệu suất"],
  ["plugin.brush-boost.desc", "适配 CSP 和优动漫的笔刷优化，测试阶段，有概率出现 bug，不建议安装。", "Brush optimization for CSP and U-Download PAINT. Testing stage; may contain bugs and is not recommended.", "CSP と U-Download PAINT 向けのブラシ最適化。テスト段階で不具合の可能性があるため、おすすめしません。", "Оптимизация кистей для CSP и U-Download PAINT. Тестовая версия, возможны ошибки; устанавливать не рекомендуется.", "適配 CSP 和優動漫的筆刷最佳化，測試階段，有機率出現 bug，不建議安裝。", "CSP 및 You Animation에 적합한 브러시 최적화. 테스트 단계에서는 버그가 발생할 가능성이 있습니다. 설치를 권장하지 않습니다.", "Optimización de pinceles adaptados a CSP y You Animation. Durante la fase de prueba, existe la posibilidad de que se produzcan errores. No se recomienda la instalación.", "Otimização de pincel adaptada para CSP e You Animation. Durante a fase de testes, existe a probabilidade de bugs. A instalação não é recomendada.", "Tối ưu hóa cọ vẽ phù hợp với CSP và You Animation. Trong giai đoạn thử nghiệm, có khả năng xảy ra lỗi. Cài đặt không được khuyến khích."],
  ["plugin.drawing-assistant.name", "绘画辅助", "Drawing Assistant", "描画アシスト", "Помощник для рисования", "繪畫輔助", "그리기 보조", "Asistente de dibujo", "Assistente de desenho", "Hỗ trợ vẽ"],
  ["plugin.drawing-assistant.desc", "参考覆层、辅助线与单图悬浮窗（旧版随装功能）。", "Reference overlays, guides, and floating single-image windows (legacy bundled feature).", "参考画像のオーバーレイ、ガイド、単一画像のフローティングウィンドウ（旧同梱機能）。", "Наложения референсов, направляющие и плавающие окна (устаревшая встроенная функция).", "參考覆層、輔助線與單圖懸浮窗（舊版隨裝功能）。", "참조 클래딩, 보조선 및 단일 이미지 부동 창(이전 버전 포함).", "Revestimientos de referencia, líneas auxiliares y ventanas flotantes monoimagen (incluida versión antigua).", "Revestimento de referência, linhas auxiliares e janelas flutuantes de imagem única (versão antiga incluída).", "Tấm ốp tham khảo, các đường phụ và cửa sổ nổi hình ảnh đơn (bao gồm phiên bản cũ)."],
];

const MAPS: Record<InstallerLang, Map<string, string>> = {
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

export function installerT(lang: InstallerLang, key: string, vars?: Record<string, string | number>): string {
  let text = MAPS[lang].get(key) ?? MAPS["zh-CN"].get(key) ?? key;
  if (vars) for (const [k, v] of Object.entries(vars)) text = text.replaceAll(`{${k}}`, String(v));
  return text;
}

let currentLang: InstallerLang = loadInstallerLang();
const langListeners = new Set<(lang: InstallerLang) => void>();

export function setInstallerLang(next: InstallerLang) {
  if (next === currentLang) return;
  currentLang = next;
  saveInstallerLang(next);
  for (const fn of langListeners) fn(next);
}

export function useInstallerI18n() {
  const [lang, setLang] = useState<InstallerLang>(currentLang);
  useEffect(() => {
    const fn = (next: InstallerLang) => setLang(next);
    langListeners.add(fn);
    return () => {
      langListeners.delete(fn);
    };
  }, []);
  return {
    lang,
    setLang: setInstallerLang,
    t: (key: string, vars?: Record<string, string | number>) => installerT(lang, key, vars),
  };
}