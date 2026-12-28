# ArtKit

> **当前版本（2026-12-23）**：默认功能清单唯一数据源为 [`resources/default-features.json`](resources/default-features.json)，主程序打包（`src-tauri/build.rs`、`scripts/pack-plugins.mjs`）与安装器推荐勾选（`installer/src-tauri/src/ops.rs`）均读取该文件。当前默认组合为「取色器」「找参考」「参考画布」「素材库」四个功能；绘画辅助等旧功能已移出默认组合（源码与数据保留）。
>
> **历史章节说明**：下文 §1.4–§1.6 保留了早期版本的设计记录，其中“版本号 / 未安装 / 待实机验证”等字样已过时。当前取色器为 v3.22.0（低延迟直写 CSP、支持 Photoshop / CSP / 优动漫 PAINT / SAI2 / Krita / 画世界 Pro），找参考为 v4.5.0（后台异步搜索、先到先显示、原图直显），参考画布与素材库均为 v1.1.0。

面向数字绘画师、插画师、漫画创作者与动漫设计师的 **Windows 功能化绘画辅助工具箱**。
**一个主程序（ArtKit Host）+ 多个独立功能进程**：主程序只负责运行环境、功能管理、功能通信与公共窗口；每个具体工具都是独立功能，按需安装、随时启停、独立更新。

当前随主程序分发的默认功能（4 个，顺序与推荐勾选以 `resources/default-features.json` 为准）：

| 功能 | ID | 作用 |
| --- | --- | --- |
| 取色器（Color Picker，v3.22.0） | `com.artkit.color-picker` | 专业调色工作台 + 屏幕取色放大镜 + 色板/历史/收藏；与 Photoshop、CSP、优动漫 PAINT、SAI2、Krita、画世界 Pro 双向颜色同步，取色遮罩拖动时实时写入前景色 |
| 找参考（Reference Finder，v4.5.0） | `com.artkit.reference-finder` | 在线参考图搜索（花瓣 / Pinterest / Pixiv / 自定义来源，直连原图、无缩略图占位）、后台异步搜索先到先显示、搜索来源设置与详情预览；选中图片可一键存入素材库 |
| 参考画布（Reference Board，v1.1.0） | `com.artkit.reference-board` | 独立参考图画布：本地图片 / 拖入 / 粘贴、自由摆放缩放、透明度、浮窗置顶、布局自动保存，与素材库双向联动 |
| 素材库（Asset Library，v1.1.0） | `com.artkit.asset-library` | 本地优先参考素材库：多级分类 / 标签 / 收藏与评分 / 项目集合 / 搜索筛选排序 / 网格·瀑布流·大图预览 / 批量操作 / 缩略图缓存；原图按字节原样保存，区分移除与彻底删除 |
| 绘画辅助（Drawing Assistant，移出默认组合） | `com.artkit.drawing-assistant` | 透明悬浮参考画板：多图参考、移动缩放、旋转翻转、透明度、置顶、鼠标穿透、网格 / 九宫格 / 辅助线、布局保存 |

- 技术栈：Rust · Tauri 2 · React 19 · TypeScript · Tailwind CSS 4 · Lucide · Tokio · SQLite（rusqlite bundled）· JSON 配置
- 运行形态：本地桌面应用，不依赖 PS / CSP / 优动漫 PAINT / SAI2 的任何私有 API；不上传屏幕内容或绘画文件
- 分发形态：`ArtKit.exe`（宿主）+ 独立进程插件 + 单文件安装/卸载程序 `ArtKit-Setup-<version>.exe`

> 架构审查与修正方案见 [docs/architecture-review.md](docs/architecture-review.md)（含如实声明的隔离边界与已知债务）；技术架构见 [docs/architecture.md](docs/architecture.md)。

---

## 1. 已实现的功能（可运行、非模拟）

### 1.1 ArtKit Host（主程序，只提供运行环境）

- **主界面与导航**：首页（插件统计、我的工具、最近使用、插件推荐）、插件中心、我的插件、**我的工具（由已安装且已启用的插件动态生成，宿主不写死任何工具入口）**、快捷键、设置、关于。
- **插件中心**（5 个分区 + 搜索 + 分类筛选）：
  - 推荐插件 / 全部插件 / 已安装插件 / 插件更新 / 插件管理。
  - 卡片展示：图标、名称、简介、版本、作者、分类、安装状态/运行状态、安装或打开按钮；支持从本地插件包（`.zip`）安装。
  - 已安装插件支持：打开、启用、禁用、更新、卸载、查看详情（权限、能力、依赖、最低主程序版本、运行状态/PID、安装位置、数据目录、SHA-256）。
  - 卸载时**默认保留用户数据**，可在确认框勾选「同时删除该插件的用户数据」。
  - 禁用插件会停止其后端进程、关闭其浮动窗口、注销其快捷键，但保留配置与用户数据。
- **插件管理器（Rust）**：发现 → 校验 → 依赖检查 → 暂存 → 原子替换 / 回滚 → 注册 → 启用 → 运行 → 禁用 → 卸载，全部由 `manifest.json` 驱动，**没有针对具体插件的硬编码**。
- **插件通信服务**：`comm_send(from, action, payload)`，按能力路由（`OPEN_REFERENCE_IMAGE` → 目标插件需声明 `board.reference.open` 能力）。成功时把 `comm.message` 事件推给目标插件后端（stdin 行 JSON），并广播 `artkit://comm-message` 给前端；失败时返回明确原因（`not_installed` / `disabled` / `not_running` / `permission_denied` / `no_provider` / `unknown_action`）。
- **插件浮动窗口**：宿主统一创建透明悬浮窗口（`plugin_window_open`，需声明 `floating_window` 权限），提供 `setAlwaysOnTop`、`setClickThrough`（需 `click_through` 权限）、`close`、`plugin_window_list`；插件被禁用/卸载时自动关闭其窗口。
- **全局快捷键 / 设置 / 托盘 / 日志 / 缓存 / 更新检查**：见下文。
- **系统托盘**：打开 ArtKit、启动取色器、最近取色颜色（点击复制）、插件中心、设置、退出；关闭主窗口默认最小化到托盘（可关闭）。
- **设置**：通用（开机启动、托盘、关闭最小化到托盘、主题、语言）、取色（快捷键、默认复制格式、放大镜倍率/尺寸、自动复制、自动保存历史、显示结果面板、自动关闭）、插件（仓库路径、自动更新开关、权限与运行状态）、数据（数据目录、插件数据目录、历史数量、清除缓存）。
- **单实例**、开机启动参数 `--minimized`、日志 `%APPDATA%\com.artkit.desktop\logs\artkit.log`。

### 1.2 统一插件规范（Manifest）

每个插件都有独立 `manifest.json`：`id`、`name`、`version`、`description`、`author`、`category`、`icon`、`entry`、`api_version`、`min_host_version`、`permissions`、`dependencies`、`capabilities`、`shortcuts`、`frontend`、`stage` 等。校验项包括：ID 唯一与字符合法、版本格式、Plugin API 主版本兼容、**最低主程序版本**（不满足时提示「需要 ArtKit x 或更高版本」）、能力标识长度；插件依赖在安装/启用时检查（缺失 / 版本过低 / 已被禁用分别给出中文提示）。

插件包 = `manifest.json` + `plugin.json` + 后端可执行文件（`bin/*.exe`）+ 可选前端 `ui/`。后端通过 **stdio 行分隔 JSON-RPC** 与宿主通信（独立进程、独立崩溃域）。

### 1.3 插件生命周期与可靠性

- 安装 / 更新：插件包先复制到 `plugins/.staging` 暂存并校验 `id` + manifest + SHA-256 → 检查主程序版本与依赖 → 旧目录移入 `plugins/.backup` → 新目录就位（失败自动回滚）→ 写入 SQLite 注册表 → 激活（激活失败则回滚旧版本并恢复激活）。
- 更新采用「停用 → 交换 → 激活」原子替换 + 回滚，避免更新失败导致插件不可用。
- 卸载：停止进程、关闭窗口、注销快捷键、删除程序目录（旧版本备份保留在 `.backup` 中）；`remove_data=false`（默认）保留 `plugin-data/<id>`，`remove_data=true` 时一并删除。
- 异常隔离：插件后端崩溃不影响宿主，状态标记为「异常」并可在插件中心重新启用/更新。
- 本地 `.zip` 插件包安装沿用原有校验流程。

### 1.4 屏幕取色器插件（v1.3.0 · 专业调色工作台）

- 工具页为调色工作台：顶栏（标题 / 全局颜色搜索 / 目标软件与真实连接状态 / 紧凑切换 / 设置）+ 左侧导航（调色器 / 配色 / 辅助工具 / 色板 / 历史 / 收藏 / 软件同步 / 注入 / 插件联动 / 设置）+ 中间主区 + 右侧可折叠参数与辅助面板 + 底部快捷操作栏（屏幕取色、复制默认格式、加入色板、收藏、同步到绘画软件、交换、撤销/重做）；按窗口宽度自适应三栏 / 折叠 / 横向导航；支持深色 / 浅色 / 跟随系统主题、紧凑 / 标准模式与界面缩放。取色遮罩窗（`overlay-*`）与结果面板（`result`）仍由宿主按窗口标签路由到该插件贡献的 UI。
- 8 种颜色选择方式：HSV 平面、HSL 平面、色相条 + S/V 平面、色相环 + 三角形、色相环 + 内部平面（色相环可选 12 / 24 / 连续渐变，支持拖动与键盘微调）、RGB 滑块、灰度、CMYK 滑块；切换方式时当前颜色保持一致。
- 13 种色彩空间实时转换与数值输入：HEX（#/无#、3/4/6/8 位）、RGB、RGBA、HSL、HSLA、HSV、CMYK、CIE Lab、CIE LCh、OKLab、OKLCH、XYZ、Yxy；XYZ/Lab 以 sRGB + D65 为参考并列出转换条件；CMYK 优先使用系统 ICC（`RSWOP.icm`），未配置时明示为公式换算；Alpha 支持 0–100% 与 0–1；任意格式一键复制并可设默认格式。
- 颜色预览：大面积预览、原始 / 调整后分割对比、透明棋盘格、点击复制、前景 / 背景双槽（锁定、透明色切换、交换、恢复默认）；颜色修改支持撤销 / 重做（拖动 650ms 内合并为一步）。
- 配色与工具：9 种自动配色（单色 / 类似 / 互补 / 分裂互补 / 三角 / 四角 / 矩形 / 正方形 / 自定义角度），可调角度与整体饱和度 / 明度、逐色锁定 / 微调、随机生成、保存到色板；明暗 / 饱和度 / 色相 / 冷暖 / 相近 / 互补 6 种色带（5–15 色）；双色对比（ΔE2000 / ΔE76、WCAG AA/AAA 对比度）、四类色盲模拟、中英文颜色名称近似匹配与名称搜索。
- 屏幕取色：Per-Monitor-V2 DPI + GDI 虚拟桌面快照（多显示器 / 混合 DPI）；放大镜 5×/8×/12×/16×，像素网格（G 切换、按住 Shift 临时隐藏）、Enter 确认、左键确认、右键 / Esc 取消；取色后可自动复制 HEX / 入历史 / 收藏 / 同步到绘画软件。
- 颜色管理（SQLite `colorpicker.db`）：取色历史（默认 100 条，可调 10–500，带来源与来源图片）、收藏（名称 / 备注 / 分类 / 标签 / 搜索 / 排序）、**色板管理**（列表 / 网格视图，新建 / 重命名 / 删除 / 收藏 / 设为默认 / 复制，色块拖动排序与跨色板拖动，导入预览，ASE / GPL / JSON / CSS / SCSS / SVG / TXT / CSV 8 种格式导出与自动识别导入）。
- 设置中心：外观、默认颜色（默认格式 / 选择方式 / 色相环样式 / Alpha 显示 / 默认前景背景 / 记住上次颜色）、取色（放大镜倍率 / 网格 / 自动复制 / 自动历史 / 自动收藏 / 自动同步）、色板（历史上限 / 自动保存 / 默认导出格式 / 自动备份）、软件同步（自动检测 / 自动连接 / 默认目标 / 自动同步 / 方向 / 重连 / 提示 / 日志 / 写入开关）、快捷键（录制 + 冲突校验 + 恢复默认）、数据与隐私（存储位置、立即备份、导出 / 导入、清历史、重置设置）。
- 全局快捷键（13 个，均可在宿主「快捷键」页录制修改并检测冲突）：启动取色 `Alt+Shift+C`、复制 HEX `Alt+Shift+X`、复制 RGB `Alt+Shift+R`、注入当前目标软件 `Alt+Shift+V`、打开颜色历史 `Alt+Shift+H`、收藏当前颜色 `Alt+Shift+F`、退出取色模式 `Alt+Shift+E`；v1.3.0 新增：加入色板 `Alt+Shift+P`、打开色板 `Alt+Shift+B`、交换前景/背景 `Alt+Shift+Q`、同步到绘画软件 `Alt+Shift+D`、暂停/恢复同步 `Alt+Shift+M`、打开调色工作台 `Alt+Shift+O`。
- 颜色注入（`inject.*` RPC）：统一 `Color Injection` 调度 + 每款软件独立适配器（`adapters/`），目标为 Photoshop、Clip Studio Paint、优动漫 PAINT、SAI2（另含 Illustrator、Figma 剪贴板辅助），注入方式为「原生脚本（Photoshop ExtendScript + 回执校验）」「键盘快捷键配方（需用户显式授权，可编辑步骤模板）」「剪贴板辅助（明确标注为仅复制）」；每条注入结果都如实返回状态（`injected` / `needs_confirm` / `copied` / `needs_authorization` / `no_target` / `not_running` / `unsupported` / `failed`），绝不把复制成功当作注入成功。
- 软件同步（v1.2.0 引入、v1.3.0 工作台整合，`software.*` RPC，全部位于取色器插件后端 `link/`，宿主不含任何绘画软件连接逻辑）：四款软件各自独立的 Software Adapter，由 Color Bridge 统一 `#RRGGBB / 主副色槽 / 透明色` 数据并做回声抑制防循环同步。工作台提供同步模式（双向实时 / 手动 / 暂停）、同步方向（双向 / 仅 ArtKit → 软件 / 仅软件 → ArtKit）与自动同步开关；工作台改色 420ms 防抖写入默认目标的前景色槽，并每 2.5 秒统一轮询各适配器状态，把软件内部改色静默回传到对应颜色槽（不入撤销历史、不回推、锁定槽拒绝）。**Photoshop**（用户级 CEP 扩展 + ExtendScript/ActionManager，面板自动识别所属 PID 并按 PID 路由多实例，提供安装/卸载/聚焦；本机 2026 27.1 已实机验证读 fg/bg、写 fg/bg、swap、画布画笔采用新色、拾色器内部改色回传）；**优动漫 PAINT**（PE 扫描动态定位 ColorManager，vtable/活动槽校验，按 RGB→CMYK→HSV→HLS 解析，本机 4.0.5 已实机验证读取、内部改色回读、写 fg/bg 与活动槽语义、透明态读取；内存写入不会触发软件自身的颜色面板重绘，透明态写入待实测）；**Clip Studio Paint Companion Mode**（截屏二维码扫描 / 手动输入 URL、局域网地址白名单、TCP 握手与心跳、保存配对并自动重连；本机未安装 CSP，整体标注「待实机验证」）；**PaintTool SAI 2**（PE 版本/架构/`.text` 指纹逐版本兼容库，未验证版本禁止内存读写并降级为复制 HEX；本机未安装，状态「待测试」）。取色提交时可按设置自动推送到已连接软件。
- 插件联动（见 1.9）：通过宿主通信总线接收 `COLOR_PICKED` / `COLOR_UPDATED` / `COLOR_ADDED_TO_PALETTE` / `COLOR_INJECTION_REQUESTED` / `COLOR_COPIED`，并回发 `color.received`、`color.injection`、`comm.request(COLOR_INJECTION_COMPLETED)`；可设置「接收其他插件颜色」与「同步标记色给绘画辅助」。

### 1.5 参考图查找插件（v1.2.0 · Reference Finder）

- **多来源联网搜索（可扩展 Provider Adapter，`providers.rs`）**：Openverse（`api.openverse.org`，免 Key）、Wikimedia Commons（`commons.wikimedia.org/w/api.php`，命名空间 6，免 Key）、Unsplash（Client-ID，需用户 Key）、Pexels（API Key）、Pixabay（API Key）。API Key 只在「搜索来源」设置弹窗中由用户填写，保存在插件私有 SQLite `search_providers` 表，`providers.list` 只返回 `hasKey`，永不回传前端；源码不含任何 Key。每个来源独立开关、独立报错，互不影响；「全部来源」模式把各源结果交错合并，单个来源失败会在结果上方逐条提示原因而不是整体失败。
- **HTTP 细节**：`net.rs` 统一使用共享 `ureq` Agent，自动识别环境变量代理与 Windows 系统代理（注册表 `Internet Settings`）；Wikimedia 的 `cirrussearch-too-busy-error` 自动退避重试 2 次，仍失败时给出中文提示；401/403/429/404/5xx 均有中文错误说明。缩略图由插件后端下载并缓存到 `thumbs/`（420px JPEG，磁盘上限 300MB 按最旧文件清理；内存缓存上限 400 条），以 data URL 交给界面，WebView 不直连第三方站点。
- **搜索界面**：顶部搜索框（中英文 / 多关键词、回车搜索、清空）、搜索来源下拉（未配置 Key 的来源标注「需配置 Key」）、搜索历史（可单条删除 / 清空）、筛选行（类型 / 比例 / 尺寸 / 颜色 + 排序）、来源设置弹窗（启用开关、Key 输入与清除、申请地址复制、许可说明）。结果以瀑布流卡片展示缩略图、尺寸、来源徽标、作者、许可、多选复选框，卡片按钮为「悬浮参考 / 发送到画板 / 下载到图库」；支持多选后的批量操作条（批量悬浮 / 批量发送到画板 / 取消选择）；分页「加载更多」；失败时提供重试入口。
- **图片详情**：高清（或 900px 预览）预览、名称、来源、作者、原始图片地址（可复制）、分辨率、格式、许可、标签、收藏 / 保存到本地 / 悬浮参考 / 发送到画板。
- **本地参考图库（SQLite `reference.db` + `library/` 原图与 900px 预览）**：收藏（`image_favorites`）、标签（`image_tags`）、收藏夹分类、关键词搜索（名称 / 标签 / 许可 / 来源）、排序（最近添加 / 最近使用 / 名称）、**导入本地图片**（按钮选择或拖入文件，PNG / JPG / JPEG / WEBP / BMP / TIFF / GIF，单文件 ≤80MB、单次 ≤100 个）、按 SHA-256 内容哈希去重（下载与导入同一张图只保留一份）、多选批量删除（`library.deleteMany`）、最近使用时间（`library.touch`）。
- **一键 / 批量悬浮联动**：结果卡片「悬浮参考」会把远程图片先下载入库（去重）再取原图 data URL，经宿主通信总线发送 `OPEN_REFERENCE_IMAGE`（`mode: "float"`）给 Drawing Assistant，由后者自动打开独立悬浮窗口；`mode: "board"` 则加入多图参考板。Drawing Assistant 未安装 / 禁用时弹出引导并可跳转插件中心，Reference Finder 的搜索、收藏与图库功能不受影响（独立可用）。
- **保留的图片取色能力**（`image.extractColors`）：在详情中对图片原始像素做主色提取，可「发送到取色器」或「加入取色器色板（参考图配色）」，不影响取色器既有功能。

### 1.6 绘画辅助插件（v1.2.0 · Drawing Assistant）

- **单图悬浮模式（真正的独立 Windows 悬浮窗口）**：每张参考图一个独立 `pw-*` 窗口（`FloatWindow.tsx`，由宿主 `plugin_window_open` 以 `key = 悬浮记录 id` 多实例创建，透明、无边框、置顶、不占任务栏）；支持自由拖动（标题区域 `startDragging`，失败时回退手动定位）、滚轮缩放（10%–800%）、Shift+滚轮旋转（±15° 步进按钮亦可）、水平 / 垂直翻转、透明度（10%–100%）、**锁定位置**、**鼠标穿透**、**始终置顶开关**、关闭单张。工具栏默认隐藏，鼠标悬停或按 Tab 键唤出；窗口大小与位置每 450ms 检测变化并持久化到 `floats` 表，重启后通过「恢复悬浮」/「恢复最近悬浮」按保存的 x/y/w/h 恢复。
- **多图参考板模式（画板）**：多个画板（新建 / 重命名 / 删除 / 快速打开），透明置顶画板窗口内多图自由拖动、缩放、旋转、翻转、重叠、层级、锁定、单独移除；画板内按内容寻址素材（`assets/<sha256 前 16 位>.<ext>`）去重；布局保存在 `drawing.db`（`boards` / `items`）；保留 v1.1.0 的标记色徽标与图片取色模式。
- **管理面板**（主界面「绘画辅助」页）：`FloatingImagesPanel` 列出活动悬浮与最近关闭记录，可关闭穿透 / 关闭 / 定位 / 打开窗口 / 恢复悬浮 / 恢复最近 8 张 / 删除记录；`GuidesPanel` 配置辅助线；顶部 4 张统计卡（画板 / 画板参考图 / 单图悬浮窗口 / 辅助线覆盖层）。
- **绘画辅助线覆盖层（独立透明窗口）**：每个目标显示器一个 `pw-*:guides` 窗口（`GuideWindow.tsx`），按显示器物理像素铺满、置顶、完全鼠标穿透，不拦截绘画软件输入，也不修改任何绘画软件的画布。支持 11 类辅助线：网格（间距）、九宫格、中心线、水平线、垂直线、十字线、黄金分割、对角线、对称线（垂直 / 水平 / 两者）、多条平行线（数量 + 间距）、自定义角度线（角度 + 偏移）、标尺（刻度密度）。可调颜色、透明度、线宽、锁定、显示器目标（全部 / 主显示器 / 指定显示器）、各线独立开关，可「恢复默认」；持久化在 `drawing.db` 的 `assistant_settings`（key = `guides`）。全局快捷键 `Ctrl+Alt+G` 显示 / 隐藏辅助线（可在宿主「快捷键」页修改，不与取色器快捷键冲突）。
- **与取色器的颜色联动**（`marker.*`，保留）：接收 `COLOR_MARKER_SET` / `COLOR_INJECTION_COMPLETED`，把颜色记为「取色器标记色」并显示徽标。
- **资源与退出**：主程序最小化时悬浮窗口继续显示；主程序退出 / 禁用或卸载插件时，宿主按 `close_for_plugin` 关闭该插件全部 `pw-*` 窗口并注销快捷键，不残留无法管理的窗口或进程。

### 1.9 插件联动协议（v1.2.0）

- 统一颜色数据结构 `ColorData`：`id / hex / rgb / rgba / hsl / hsv / source / sourceImage / timestamp / name / tags`，由取色器插件 `bridge.rs` 定义，宿主 `comm.rs` 按**能力**路由而不是按插件名硬编码：
  - `COLOR_PICKED` / `COLOR_UPDATED` / `COLOR_ADDED_TO_PALETTE` / `COLOR_COPIED` → 声明 `color.receive` 的取色器；
  - `COLOR_INJECTION_REQUESTED` → 声明 `color.inject` 的取色器；
  - `COLOR_MARKER_SET` / `COLOR_INJECTION_COMPLETED` → 声明 `board.color.marker` 的绘画辅助；
  - `OPEN_REFERENCE_IMAGE` → 声明 `board.reference.open` 的绘画辅助。payload：`{images: [{title, author, pageUrl, dataUrl, width?, height?}], mode: "float" | "board"}`（v1.2.0 新增 `mode` 与多图数组；旧版单图 `{image}` 仍兼容）。
- 联动流程（v1.2.0）：Reference Finder 发送 `OPEN_REFERENCE_IMAGE` → 宿主投递给 Drawing Assistant 后端 `on_event("comm.message")`：`mode=float` 时把每张图写入 `floats` 并加入 `pending_open` 队列 → 宿主前端 `COMM_HANDLERS[DA]` 轮询 `float.takePending` 并为每个 id 打开 / 复用独立悬浮窗口；`mode=board` 时写入画板并打开 / 聚焦画板窗口。两个插件都启用时才有完整联动；Reference Finder 单独可用搜索 / 收藏 / 图库 / 取色，Drawing Assistant 单独可用本地图片悬浮 / 画板 / 辅助线。
- 所有跨插件消息都经宿主 `comm_send` 投递（`{event:"comm.message",data:{action,from,payload}}` 写入目标插件 stdin），插件之间不直接调用彼此的内部函数；能力提供方未安装/已禁用/未运行时返回 `not_installed` / `disabled` / `not_running`，发送方据此给出友好提示并保持自身功能可用。
- 宿主快捷键统一管理：`AppSettings.hotkeys` + 插件 manifest `shortcuts`，`list_shortcuts` / `set_plugin_shortcut` / 冲突检测；插件被禁用或卸载时自动注销其注册的全部快捷键。宿主收到非取色器快捷键后广播 `artkit://plugin-action{pluginId, action}`，Drawing Assistant 的 `guides.toggle`（默认 `Ctrl+Alt+G`）由前端 `PLUGIN_ACTION_HANDLERS` 处理；全局快捷键触发时若辅助线窗口尚未创建会先创建再显示。

### 1.7 安装 / 卸载程序（ArtKitSetup.exe）

- 单文件 exe：负载（主程序 + 插件仓库 + 可安装插件包）在编译时内嵌；`scripts/stage-payload.mjs` 动态收集所有 `stage=stable` 且带后端可执行文件的插件，新增插件无需改安装程序逻辑。
- 安装向导：欢迎页 → 选择插件页（三个正式插件默认勾选；规划中插件灰显不可选）→ 安装位置页 → 安装进度页 → 完成页。
- 只复制用户勾选的插件到 `<InstallDir>\plugins\<folder>`；写入 `install.json`、`uninstall.exe`、开始菜单快捷方式与 HKCU 卸载注册表项。
- 卸载模式：`uninstall.exe --uninstall --dir "<InstallDir>"`，询问是否同时删除用户数据（`%APPDATA%\com.artkit.desktop`）；不勾选则保留。

### 1.8 验证方式

| 命令 | 作用 |
| --- | --- |
| `cargo test --workspace` | 基础 crate + 取色器 / 参考图查找 / 绘画辅助后端 + 插件清单（含 `min_host_version`、依赖版本比较）单元测试 |
| `node scripts/smoke-color-picker.mjs` | 取色器后端运行时烟测（真实进程 + 临时数据目录，75 项）：取色 probe/commit、颜色转换、收藏元数据与排序、色板管理（收藏/默认/复制/批量添加/跨色板移动/预览）与 8 种格式往返及导入预览、注入目标/设置/状态/日志、事件总线；工作台 RPC（设置读写与越界归一化、13 种色彩空间与标准参考值、ΔE2000 与 WCAG 对比度、配色 / 色带 / 色盲模拟、全局颜色搜索、存储信息 / 备份 / 重置设置）；软件同步适配器状态、SAI2 拒绝未验证写入、CSP 未配对标注 |
| `node scripts/smoke-reference-drawing.mjs` | 参考图查找 + 绘画辅助 v1.2.0 后端运行时烟测（真实进程 + 临时数据目录，63 项）：DA 悬浮记录创建 / 相同图片去重 / 待打开队列 / 更新持久化 / 关闭与恢复 / 删除 / 画板内容去重与布局 / 辅助线默认值与深度合并持久化 / `comm OPEN_REFERENCE_IMAGE[float|board]`；RF 5 个来源清单与 Key 不回传 / Key 校验 / 禁用来源报错 / 本地 BMP 导入去重 / 缩略图与原图 data URL / 标签 / 收藏夹 / 文件范围校验的取色 / 批量删除 / **真实联网搜索 Openverse 并下载入库**；联网不可用时该项以告警跳过 |
| `target\release\ArtKit.exe --selftest` | 端到端自检（共 15 步）：颜色引擎 → 显示器枚举 → 真实截屏 → 插件管理器（临时数据目录）→ 安装 / 生命周期 RPC / 取色 probe 与截屏逐像素比对 / 提交 / 历史 / 收藏 / 导出导入 / 禁用启用持久化 / 崩溃隔离 / **卸载保留数据** / 本地 zip 安装 / **卸载并删除数据**，退出码 0 为通过 |
| `dist\ArtKit-Setup-<version>.exe --selftest --dir <目录> --report <文件>` | 安装器静默安装自检（默认仅勾选取色器，验证插件目录与 install.json） |
| `npm run build:release` | 一键发布（前端 → 3 个插件后端 → 主程序 → 插件仓库清单 → 负载 → 安装程序 UI → 安装程序 → `dist/ArtKit-Setup-<version>.exe`） |

---

## 2. 目录结构

```text
ArtKit/
├── Cargo.toml                  # Cargo Workspace（crates + 3 个插件后端 + src-tauri + installer/src-tauri）
├── crates/
│   ├── artkit-core/            # 路径(AppPaths：data/plugins/plugin-data/cache/logs/store/staging/backup)、常量
│   ├── artkit-plugin-api/      # manifest(含 min_host_version/capabilities)、插件包、JSON-RPC、guest stdio 运行时（含事件推送）、SHA-256
│   ├── artkit-plugin-manager/  # 注册表、暂存/原子替换/回滚安装与更新、依赖检查、卸载(可选删数据)、子进程生命周期、能力查询与消息投递
│   ├── artkit-screen-capture/  # Per-Monitor-V2 DPI、显示器枚举、GDI 虚拟桌面快照
│   ├── artkit-color-engine/    # HEX/RGB/RGBA/HSL/HSV/CMYK（ICC B2A0 LUT）
│   ├── artkit-settings/        # settings.json
│   ├── artkit-storage/         # SQLite（宿主数据库）
│   └── artkit-system/          # 光标/前台窗口、无焦点窗口、磁盘、快捷方式、注册表、鼠标穿透
├── plugins/
│   ├── color-picker/           # 屏幕取色器：manifest.json、plugin.json、backend/、ui/（含 OverlayWindow、ResultWindow、PickerHomeView）
│   ├── reference-finder/       # 参考图查找：manifest.json、plugin.json、backend/、ui/
│   ├── drawing-assistant/      # 绘画辅助：manifest.json、plugin.json、backend/、ui/（DrawingAssistantView、BoardWindow）
│   └── palette-manager/ …      # 规划中插件（仅 manifest，stage=planned，不可安装）
├── src-tauri/                  # 主程序 artkit-app（lib + bin ArtKit）
│   └── src/{lib,main,state,commands,comm,plugin_windows,picker,shortcuts,tray,selftest}.rs
├── frontend/                   # 宿主前端：App / Sidebar / hooks/useApp / pages / plugins/registry（插件 UI 注册表）
├── installer/                  # 安装程序（独立 Tauri 应用 + React 向导 UI）
├── scripts/                    # 图标生成、插件打包、负载组装、一键发布
├── docs/                       # architecture、compatibility-testing
└── dist/                       # 发布产物 ArtKit-Setup-<version>.exe
```

> 注：本版本的插件前端 UI 以源码方式放在各插件的 `ui/` 目录，由宿主前端通过 `frontend/src/plugins/registry.tsx` 注册进同一个 WebView 打包（隔离边界见 [docs/architecture-review.md](docs/architecture-review.md)）；插件后端是真正的独立进程。

---

## 3. 开发环境要求（Windows 10 1809+ / Windows 11）

- Rust stable（MSVC 工具链；本项目在 Rust 1.100.1 验证）
- Visual Studio 2022 Build Tools（MSVC v143 + Windows 10/11 SDK）
- Node.js 20+（本项目在 v22.23.2 / npm 10.9.8 验证）
- WebView2 Runtime（Windows 11 自带；Windows 10 需安装 Evergreen Runtime）
- 可选：`.cargo/config.toml` 配置镜像源（本项目使用 rsproxy sparse，未提交到仓库）

## 4. 常用命令

```powershell
# 安装依赖（根目录 workspaces：frontend + installer）
npm install

# 开发模式（Vite dev server :1420 + Tauri 主程序）
npm run tauri dev

# 仅构建前端 / 安装程序前端
npm run build:frontend
npm run build:installer-ui

# 测试
cargo test --workspace
cargo build -p artkit-plugin-color-picker -p artkit-plugin-reference-finder -p artkit-plugin-drawing-assistant -p artkit-app
.\target\debug\ArtKit.exe --selftest

# 一键发布（前端 → 插件后端 → 主程序 → 插件仓库 → 负载 → 安装程序 → dist/）
npm run build:release

# 分步执行
node scripts/pack-plugins.mjs --profile release
node scripts/stage-payload.mjs --profile release
```

## 5. 数据与文件位置

| 内容 | 位置 |
| --- | --- |
| 主程序数据目录 | `%APPDATA%\com.artkit.desktop` |
| 主程序设置 / 日志 / 主数据库 | `settings.json` / `logs\artkit.log` / `artkit.db` |
| 用户级安装的插件程序 | `%APPDATA%\com.artkit.desktop\plugins\<folder>\` |
| 插件安装暂存 / 旧版本备份 | `%APPDATA%\com.artkit.desktop\plugins\.staging\` / `.backup\` |
| 插件私有数据 | `%APPDATA%\com.artkit.desktop\plugin-data\<插件 ID>\` |
| ├ 屏幕取色器 | `colorpicker.db`（取色历史、收藏夹、文件夹、自定义色板与色块）、`ui_settings.json`（调色工作台设置：外观/默认颜色/取色/色板/软件同步）、`link_settings.json`（软件同步开关）、`sai2_compat.json`（SAI2 逐版本兼容记录）、`backups/`（自动/手动备份）、`prefs.json`（联动/快速注入等偏好）、`injection.json`（注入目标与步骤配方）、`inject-log.json`（最近注入日志） |
| ├ 参考图查找 | `reference.db`（`images` 含内容哈希与最近使用时间、`image_tags`、`image_favorites`、`collections`、`search_history`、`search_providers`（来源开关与 API Key）、`settings`）、`library/`（原图 + 900px 预览）、`thumbs/`（搜索缩略图缓存，上限 300MB） |
| └ 绘画辅助 | `drawing.db`（`boards` / `items` 画板与布局、`floats` 单图悬浮记录与窗口位置尺寸 / 透明度 / 缩放 / 旋转 / 翻转 / 锁定 / 置顶 / 鼠标穿透 / 关闭时间、`assistant_settings` 辅助线等设置）、`assets/`（按内容寻址去重的参考图素材）、`marker.json`（取色器标记色） |
| 默认安装目录（安装程序） | `%LOCALAPPDATA%\Programs\ArtKit`（可在向导中修改，支持升级安装并保留用户数据） |
| 已安装程序内置的插件 | `<InstallDir>\plugins\<folder>`（启动时自动登记到数据库） |
| 插件仓库（随程序分发） | `<InstallDir>\store\`（开发模式：`target\<profile>\store`） |

## 6. 已知限制与说明（如实声明）

- **隔离边界**：插件**后端**以独立进程运行并通过 stdio JSON-RPC 通信，崩溃互不影响；插件**前端 UI** 与宿主共享同一个 WebView，不是安全沙箱，只能通过权限声明、受限宿主 API 与统一消息协议约束（详见 docs/architecture-review.md）。
- **取色会话适配层**：取色遮罩/结果窗口的创建、取色会话管线（`picker.rs`）、托盘「最近取色」与全局取色快捷键绑定仍是宿主中为该插件保留的适配层（已知债务，已在审查文档中列为后续通用化项）；取色器业务逻辑、历史/收藏数据与界面均已在插件侧。
- **通信载荷**：`OPEN_REFERENCE_IMAGE` 以 data URL 传递参考图预览（420–900px JPEG），单次建议不超过约 20 张；超大图片会先经插件后端缩放后再发送。
- **屏幕取色 = 读取屏幕最终显示像素**，不是读取绘图软件内部图层颜色；独占全屏、受 DRM 保护的内容、HDR/广色域和系统色彩管理可能造成偏差。
- **CMYK** 依赖系统 ICC 配置文件 `RSWOP.icm`；缺失时使用近似公式转换并在依据中注明。
- **在线更新**：尚未配置远程更新源，「检查更新」会如实返回本地/离线状态，不伪造新版本。
- **数字签名**：安装包与 exe 尚未进行代码签名；安装时 SmartScreen 可能提示未知发布者。
- **参考图搜索（v1.2.0 实测范围）**：Openverse 与 Wikimedia Commons 已在开发机经系统代理真实联网验证（搜索、缩略图、下载入库）；Unsplash / Pexels / Pixabay 已按官方文档接入，但本机无真实 API Key，**未做真实调用验证**，仅验证了缺 Key 提示、Key 校验与不回传；三个平台的字段若有调整以官方文档为准。搜索许可以各来源返回为准（Openverse 含 NC/ND 等限制），不能默认全部可商用。
- **网络代理**：插件后端会使用环境变量代理或 Windows 系统代理（`Internet Settings`），不读取 PAC 脚本（`AutoConfigURL`）；若处于仅 PAC 环境且无系统代理端口，可能无法联网。
- **像素格式**：图片解码支持 PNG / JPEG / WebP / GIF / BMP / TIFF（本版本为参考图查找后端启用了 `image` crate 的 `bmp` 与 `tiff` feature）；绘画辅助的悬浮窗与画板由 WebView 显示，TIFF 等 WebView 不支持的格式在悬浮窗中可能无法显示，建议先保存为 PNG / JPEG / WebP。
- **绘画辅助 v1.2.0 的实测范围（如实声明）**：后端 63 项烟测中的 37 项覆盖悬浮 / 画板 / 辅助线持久化与 `comm` 联动（真实独立进程 + 真实 BMP 解码，发现并修复了 `add_floats` 去重分支的互斥锁自锁缺陷）；宿主 `plugin_windows.rs` 新增的多实例窗口 options / 物理像素 bounds 由 `cargo check`、宿主 selftest 与安装包自检覆盖编译与基础链路。**悬浮窗口与辅助线覆盖层的真实桌面交互**（在 Photoshop / 优动漫 PAINT 等绘画软件上方置顶、全屏软件下的覆盖、鼠标穿透后的操作恢复、多显示器与不同 DPI 组合、滚轮缩放 / 拖动的手感、全局快捷键 `Ctrl+Alt+G` 的实际触发）在本机未做完整人工实测，需按 [docs/compatibility-testing.md](docs/compatibility-testing.md) 在目标机器上确认。
- **绘画辅助线的边界**：辅助线是独立的屏幕透明覆盖层，属于「观察辅助」，**不能**也不声称能控制 Photoshop / CSP / 优动漫 PAINT / SAI2 内部的笔刷对称、图层镜像或吸附功能。
- **颜色注入（v1.1.0 的 `inject.*`）的实测范围**：自动化验证覆盖「软件识别」「设置回写」「无目标 `no_target`」「目标未启动 `not_running`」「剪贴板写入」「注入日志与回报」等路径；脚本无回执只报 `needs_confirm`，键盘自动化只报 `needs_confirm`，剪贴板只报 `copied`。
- **调色工作台（v1.3.0）的自动化验证范围（如实声明）**：`npx tsc --noEmit` 通过；`cargo test -p artkit-plugin-color-picker` 20 项通过；`node scripts/smoke-color-picker.mjs` 75 项通过（覆盖工作台后端 RPC）；插件后端与宿主可完整构建并打包。颜色名称匹配为近似识别，不代表颜色的唯一标准名称；CMYK 在系统 ICC 缺失时为公式换算并在界面注明依据；色盲模拟为 Machado 2009 严重度 1.0 的近似矩阵；工作台的界面交互（拖动取色器 / 放大镜 / 撤销重做 / 导入预览弹窗等）属于前端行为，依赖人工在真实桌面环境体验确认，未纳入自动化断言。
- **背景连接轮询**：软件同步的状态刷新由前端「软件同步」页签每 2.5 秒调用 `software.poll`（或手动读取）驱动，插件后端没有独立的后台常驻监听线程，关闭页签后不会主动监测外部改色。
- 规划中的插件（调色板管理器、颜色格式转换、色彩分析、屏幕标尺、屏幕截图、图片格式转换、像素测量、图片颜色提取）仅展示为「即将推出」，尚未实现。

## 7. 文档

- [docs/architecture-review.md](docs/architecture-review.md) — 架构审查结论、插件宿主修正方案、隔离边界与验证顺序
- [docs/architecture.md](docs/architecture.md) — 技术选型、模块职责、插件协议、插件通信、取色管线、安全与数据
- [docs/compatibility-testing.md](docs/compatibility-testing.md) — 兼容性测试清单与记录模板
