# ArtKit 技术架构说明

本文记录 ArtKit 的技术选型原因、模块职责、关键数据流与已知取舍。
ArtKit 是一个**插件宿主（Plugin Host）**：`artkit-app`（Tauri 主程序）只提供运行环境、插件中心/管理器、通信总线与公共窗口；所有具体工具都是独立插件。
架构审查与修正记录见 [architecture-review.md](architecture-review.md)。

## 1. 技术选型及原因

| 层面 | 选型 | 原因 |
| --- | --- | --- |
| 核心语言 | Rust（Edition 2021，MSVC） | 原生性能与内存安全；直接调用 Win32；生成单个无运行时依赖的 exe |
| 桌面框架 | Tauri 2 | 体积小、权限模型清晰；支持多窗口与事件通信；后端系统能力用 Rust 写 |
| 前端 | React 19 + TypeScript + Tailwind CSS 4 + Vite 7 + Lucide | 组件化、类型安全；宿主与插件 UI 共享组件库 |
| 异步运行时 | Tokio | 插件子进程 stdio 读写、RPC 超时、广播事件 |
| 系统调用 | `windows` 0.58（windows-rs） | 官方 Win32 绑定，按需启用 feature |
| 本地存储 | SQLite（`rusqlite` 0.32 bundled） | 单文件；每个插件拥有自己的数据库文件 |
| 配置 | JSON（`manifest.json` / `plugin.json` / `settings.json`） | 可读、易校验 |
| HTTP（插件内） | `ureq` + `rustls`（仅参考图查找插件后端使用） | 纯 Rust TLS，不依赖系统 OpenSSL |
| 全局快捷键 | `tauri-plugin-global-shortcut` | 宿主统一注册/注销 |
| 剪贴板 | `tauri-plugin-clipboard-manager` | 宿主统一写剪贴板 |
| 安装包 | 自研安装程序（独立 Tauri 应用，内嵌负载） | 安装时可勾选插件；按 `stage=stable` 动态收集插件包 |

### 为什么插件后端用独立进程而不是 Rust 动态库

- Rust 没有稳定 ABI，`dlopen` 加载未版本化的 Rust `dylib` 在编译器或依赖版本变化时会产生 UB。
- 独立进程带来真正的故障隔离：插件 panic/崩溃只结束自身进程，宿主标记异常并允许重启。
- 进程边界便于通过声明式权限与受限 JSON-RPC 控制插件能做什么。
- 版本化容易：manifest `api_version: "1.0"`，按主版本兼容；另有 `min_host_version` 约束宿主最低版本。
- 未来可在 `artkit-plugin-manager` 内增加 WASM 运行时作为第三种执行后端，对外协议不变。

插件包目录即安装单元：

```text
store/color-picker/
├── manifest.json     # 展示/权限/分类/版本/入口/依赖/最低宿主版本/能力
├── plugin.json       # 运行配置：runtime=process, command=bin/artkit-plugin-color-picker.exe, args=[--stdio]
└── bin/artkit-plugin-color-picker.exe
```

> 隔离边界（如实声明）：插件**后端**是独立进程（真实进程级隔离）；插件**前端 UI** 以源码形式放在各插件 `ui/` 目录，由宿主前端 `frontend/src/plugins/registry.tsx` 注册并在同一个 WebView 中编译运行，**不是安全沙箱**。前端层面只能做到：未安装/未启用插件不渲染其 UI（`PluginGate`）、数据访问一律经宿主 RPC 或插件后端、跨插件协作只走通信总线。

## 2. Crate 与插件职责

| 模块 | 职责 | 关键点 |
| --- | --- | --- |
| `artkit-core` | 常量、`AppPaths`、日志、错误 | 数据目录下的 `plugins/`（运行时安装）、`plugins/.staging`、`plugins/.backup`、`plugin-data/<id>/`、`cache/`、`logs/`；store 解析顺序：`ARTKIT_STORE_DIR` → `<exe>/store` → 开发模式 `plugins/` |
| `artkit-plugin-api` | manifest 结构/校验、插件包、协议消息、guest stdio 运行时、SHA-256 | `HOST_VERSION`、`version_satisfies`（依赖与 `min_host_version`）、`capabilities`、`run_stdio_plugin_with_events`（向插件后端推送 `comm.message` 等事件）；`sha256_of_dir` 与 `scripts/pack-plugins.mjs` 逐字节一致 |
| `artkit-plugin-manager` | 仓库扫描、SQLite 注册表、安装/更新/卸载、依赖检查、子进程生命周期、能力路由与事件投递 | `install`/`update` 走 staging → 校验 → backup → 原子替换 → 回滚；`uninstall(id, remove_data)` 默认保留用户数据；`find_by_capability`、`deliver(plugin_id, event, data)`、`push_event` |
| `artkit-screen-capture` | `ensure_per_monitor_v2`、显示器枚举、虚拟桌面快照 | 物理像素坐标；`CAPTUREBLT` |
| `artkit-color-engine` | sRGB ↔ HSL/HSV/HEX/RGBA、CMYK（ICC） | 纯 Rust ICC 解析（见 §5） |
| `artkit-settings` | 宿主公共设置与清洗 | `settings.json` |
| `artkit-storage` | 宿主数据库 | `installed_plugins` 表（`id, version, enabled, installed_at, source, install_path, sha256`） |
| `artkit-system` | 系统小工具 | 光标/前台窗口、`WS_EX_NOACTIVATE`、**鼠标穿透 `set_click_through`**、目录复制、磁盘空间、资源管理器打开、快捷方式、HKCU 注册表 |
| `plugins/color-picker/backend` | 屏幕取色器插件进程 | 自有 SQLite `colorpicker.db`、取色会话与快照 |
| `plugins/reference-finder/backend` | 参考图查找插件进程 | Openverse / Wikimedia 搜索、下载缩略图、自有 `reference.db` + `library/` + `thumbs/` |
| `plugins/drawing-assistant/backend` | 绘画辅助插件进程 | 自有 `drawing.db` + `assets/`，处理 `comm.message` 事件写入画板 |
| `src-tauri`（`artkit-app`） | 宿主 | 窗口与托盘、插件中心命令、`comm.rs` 通信总线、`plugin_windows.rs` 通用插件窗口、取色器适配层、self-test；不含任何插件的搜索/画板业务逻辑 |

## 3. 插件协议（JSON-RPC over stdio）

- 请求/响应逐行 JSON：`{"id":1,"method":"...","params":{...}}` → `{"id":1,"result":{...}}` 或 `{"id":1,"error":{...}}`；后端可主动推送 `{"event":"...","data":{...}}`。
- 宿主向插件后端推送事件：`{"event":"comm.message","data":{"action","payload","from"}}`（写入插件 stdin），由插件 `on_event` 处理。
- 通用方法：`lifecycle.activate` / `lifecycle.configure{...}` / `lifecycle.deactivate` / `lifecycle.health`。
- 取色器：`picker.begin/probe/commit/cancel`、`color.convert`、`history.list/delete/clear`、`favorite.toggle`、`favorites.list/add/update`、`folders.list/create/rename/delete`、`favcolors.list/add/remove`、`palettes.list/create/rename/delete/get/addColor/addCurrent/removeItem/updateItem/reorder/clear`、`palette.export/import`、`inject.targets/settings.get/settings.set/test/log/apply`、`prefs.get/prefs.set`、`link.status`、`stats.overview`、`data.export/import`。后端推送事件：`color.injection`、`color.received`、`color.copied`、`comm.request`（`COLOR_INJECTION_COMPLETED`）。
- 参考图查找：`stats.overview`、`search.query{query,provider,page,pageSize,filters?}`、`search.history.list/delete/clear`、`providers.list`、`providers.set{id,enabled?,apiKey?}`、`image.download{item}`、`image.dataUrl{id,full?}`、`image.extractColors{url|filePath|dataUrl,count}`、`library.list{query?,favorite?,collectionId?,sort?,limit?,offset?}`、`library.importLocal{paths[]}`、`library.delete`、`library.deleteMany{ids[]}`、`library.touch{id}`、`library.tagsList`、`library.favorite`、`library.tags`、`library.setCollection`、`collections.list/create/rename/delete`。
- 绘画辅助：`stats.overview`、`board.list/create/get/update/delete`、`board.addImages{boardId?,images[]}`、`board.updateItem{boardId,itemId,patch}`、`board.removeItem`、`board.saveLayout{id}`、`float.open{images[]}`、`float.list{includeClosed?,limit?}`、`float.get{id}`、`float.update{id,patch}`、`float.close{id}`、`float.restore{id}`、`float.delete{id}`、`float.takePending`、`guides.get`、`guides.set{patch}`、`guides.reset`、`marker.get/set/clear`。
- 宿主侧统一超时（普通 RPC 12s，激活 10s）；未知方法返回错误而非崩溃。

## 4. 插件通信总线（`src-tauri/src/comm.rs`）

- 命令：`comm_send(from, action, payload)`；发送方 manifest 必须声明 `plugin_comm`。
- 路由：动作白名单 → 所需能力，宿主通过 `find_by_capability` 动态解析目标插件，**不写死插件 ID**，也不允许插件直接调用另一个插件的 Rust 函数。

| 动作 | 所需能力 | 解析到的内置提供方 |
| --- | --- | --- |
| `OPEN_REFERENCE_IMAGE` | `board.reference.open` | 绘画辅助 |
| `COLOR_PICKED` / `COLOR_UPDATED` / `COLOR_ADDED_TO_PALETTE` / `COLOR_COPIED` | `color.receive` | 取色器（单选 provider） |
| `COLOR_INJECTION_REQUESTED` | `color.inject` | 取色器 |
| `COLOR_MARKER_SET` / `COLOR_INJECTION_COMPLETED` | `board.color.marker` | 绘画辅助 |

- 流程：校验发送方已安装且启用 → 解析目标 → 检查目标状态：未安装 `not_installed` / 已禁用 `disabled` / 未运行 `not_running` / 缺少权限 `permission_denied` / 无提供方 `no_provider` / 未知动作 `unknown_action`（含 `targetPluginId`、`targetName`）→ 向目标后端 stdin 推送 `comm.message` 事件 → 同时向前端广播 `artkit://comm-message{action,payload,from,targetPluginId}`。
- 目标侧：绘画辅助后端处理 `OPEN_REFERENCE_IMAGE`（写入画板）与 `COLOR_MARKER_SET` / `COLOR_INJECTION_COMPLETED`（写 `marker.json` 标记色）；取色器后端处理 `COLOR_PICKED` / `COLOR_UPDATED` / `COLOR_ADDED_TO_PALETTE` / `COLOR_COPIED` / `COLOR_INJECTION_REQUESTED`，并可用 `comm.request` 回发 `COLOR_INJECTION_COMPLETED`、用 `color.received` 通知自身 UI。
- 宿主前端 `COMM_HANDLERS` 收到广播后调用 `plugin_window_open("com.artkit.drawing-assistant","board",{})` 打开/聚焦画板窗口，画板窗口监听同一事件重新加载图片 / 刷新标记色。
- 发送方在收到失败结果时弹出引导，可直接跳转插件中心对应插件；目标插件不存在不影响发送方的其他功能。

## 5. 通用插件窗口（`src-tauri/src/plugin_windows.rs`）

- 命令：`plugin_window_open(pluginId, view, params?, options?)`（需 `floating_window` 权限）、`plugin_window_cmd(label, cmd, params?)`（`setAlwaysOnTop{enabled}`、`setClickThrough{enabled}` 需 `click_through` 权限、`close`，v1.2.0 起新增 `getBounds`、`setBounds{x,y,width,height}`（逻辑坐标）、`setPhysicalBounds`（物理像素，用于多显示器辅助线铺满））、`plugin_window_list(pluginId?)`（返回 `{label, pluginId, view, key}`）。
- 窗口标签规则：`pw-<short_key>-<view>-<n>`，URL `index.html?plugin=<id>&view=<view>&key=<key>`；默认透明、无边框、置顶、不占任务栏（可由 `options` 覆盖）。
- **v1.2.0 通用窗口 options（`PluginWindowOptions`，全部可选）**：`key`（同 `pluginId + view` 下按 key 区分多实例；不带 key 时保持旧的按 `pluginId + view` 单实例复用行为）、`width / height / minWidth / minHeight / x / y`、`transparent / decorations / alwaysOnTop / skipTaskbar / resizable / focused / clickThrough`。创建时若 `clickThrough=true` 立即调用 `artkit_system::set_click_through` 设置 `WS_EX_LAYERED | WS_EX_TRANSPARENT`。`PluginWindowMeta` 记录 `key` 以便复用与关闭。宿主仍不含任何插件业务逻辑，只提供通用窗口能力。
- 前端 `PluginWindowHost` 按 `?plugin=&view=` 查 `PLUGIN_WINDOW_VIEWS` 渲染对应插件贡献的组件（`drawing-assistant:board` → `BoardWindow`、`drawing-assistant:float` → `FloatWindow`、`drawing-assistant:guides` → `GuideWindow`）；不注册视图时显示提示。`App.tsx` 主窗同时监听 `artkit://plugin-action{pluginId,action}` 并分发给 `PLUGIN_ACTION_HANDLERS`（v1.2.0：`DA` 的 `guides.toggle`）。
- 插件被禁用或卸载时，宿主自动关闭其全部 `pw-*` 窗口并注销其快捷键。
- 兼容保留：取色器的 `overlay-*`、`result` 窗口由 `WINDOW_VIEWS` 路由到取色器插件 UI，仍走既有取色管线。

## 6. 取色管线与坐标/DPI 策略（取色器适配层）

1. `main()` 最先调用 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)`，Win32 坐标与窗口尺寸均为物理像素。
2. 激活取色：记录 `prev_fg` → 隐藏结果面板并等待一帧 → `set_no_activate(result_hwnd)` → RPC `picker.begin`（插件内 GDI 快照 `BitBlt CAPTUREBLT`）→ 宿主显示 `overlay-{i}` 并发送 `artkit://picker-session`。
3. 遮罩 UI（位于 `plugins/color-picker/ui/windows/OverlayWindow.tsx`）用 `screenX/screenY` 换算虚拟桌面坐标，节流调用 `picker_probe(x,y)` 绘制放大镜；左键 `picker_confirm`，右键/Esc `picker_cancel`。
4. `commit`：插件写历史并返回颜色信息；宿主隐藏遮罩、恢复前台窗口、写剪贴板、更新托盘最近取色、显示结果面板（`plugins/color-picker/ui/windows/ResultWindow.tsx`）。
5. 托盘「最近取色」由插件 `history.list(limit=8)` 刷新。
6. 多显示器：显示器矩形为物理像素虚拟桌面坐标，快照 `origin_x/origin_y` 可为负，插件 `Snapshot::pixel` 内做偏移换算。

## 7. 颜色引擎与 ICC CMYK

- 输入为 8-bit sRGB 屏幕像素；HEX/RGB/RGBA/HSL/HSV 标准公式。
- ICC 路径：解析系统 `RSWOP.icm` 的 `B2A0`（`mft2` + 17³ CLUT），sRGB → 线性 → XYZ(D65) → Bradford D50 → Lab → 三线性插值 → CMYK；`cmykBasis` 记录配置文件与转换链。缺失或解析失败回落 GCR 近似并在 `cmykBasis` 注明。
- 不使用 Win32 ICM（`mscms.dll` 实测在本机触发访问冲突），采用纯 Rust 解析器。

## 8. 前端结构（宿主 + 插件 UI）

- `App.tsx` 按窗口 label/参数分流：`result` / `overlay-*` → `WINDOW_VIEWS`（取色器 UI）；`pw-*` → `PluginWindowHost` → `PLUGIN_WINDOW_VIEWS`；主窗 → `AppProvider` + `MainShell`（同时监听 `artkit://comm-message` 并分发给 `COMM_HANDLERS`）。
- `plugins/registry.tsx`：插件 ID 常量、`TOOL_VIEWS`（三插件主工具视图）、`WINDOW_VIEWS`、`PLUGIN_WINDOW_VIEWS`、`COMM_HANDLERS`。宿主其余代码只读取 manifest 与注册表，不写死某插件业务。
- `hooks/useApp.tsx`：启动 `app_bootstrap` 拉取插件/设置/快捷键/更新/路径；提供 `dataVersion` + `notifyDataChanged()` 供插件视图刷新；订阅 `artkit://plugins-changed / settings-changed / shortcut-changed / update-changed / navigate / toast / plugin-windows-changed / comm-message`。
- `lib/api.ts`：全部 Tauri 命令封装（含 `uninstallPlugin`、`commSend`、`pluginWindowOpen/Cmd/List`；`picker*` 为取色器遗留适配层）；`lib/format.ts`：时间/字节/权限（`PERMISSION_INFO`）/类别/能力（`capabilityLabel`）格式化。
- 页面：`HomePage`（宿主概览、我的工具、最近使用、插件推荐）、`PluginCenterPage`（推荐/全部/已安装/更新/管理 + 搜索 + 分类筛选 + 详情/安装/更新/卸载/启停）、`MyPluginsPage`（复用插件中心「已安装」分区）、`PluginGate`（未安装/已禁用门控）、`ToolPage`（按 `pluginId` 渲染 `TOOL_VIEWS`）、`ShortcutsPage`（汇总已启用插件的 `manifest.shortcuts`）、`SettingsPage`、`AboutPage`。
- `components/Sidebar.tsx`：主导航 首页/插件中心/我的插件；「我的工具」由已安装且已启用的插件动态生成；底部 快捷键/设置/关于。
- 插件 UI：
  - `plugins/color-picker/ui/`：`PickerHomeView`（6 页签：取色/历史/收藏/色板/注入设置/插件联动）、`ColorHistoryView`、`FavoritesView`、`PalettesView`、`InjectionView`、`LinkView`、`windows/OverlayWindow`、`windows/ResultWindow`、`cp.ts`（`cp` RPC helper + 颜色工具 + 状态标签）。
  - `plugins/reference-finder/ui/`：`ReferenceFinderView`（搜索瀑布流 + 筛选 / 来源设置 / 多选批量 / 本地图库导入与拖入 / 图片详情 / 图片取色区块）、`rf.ts`。
  - `plugins/drawing-assistant/ui/`：`DrawingAssistantView`（主页面，整合两面板与统计卡）、`AssistantPanels`（`FloatingImagesPanel` + `GuidesPanel`）、`BoardWindow`（多图参考板，含标记色徽标与图片取色模式）、`FloatWindow`（单图独立悬浮窗口）、`GuideWindow`（透明辅助线覆盖层，SVG 绘制）、`floatHost.ts`（悬浮 / 辅助线窗口的创建、待打开队列轮询、按显示器物理像素铺满）、`da.ts`。
- 宿主监听事件：`artkit://plugin-action{pluginId,action}`（全局快捷键触发：`copyHex/copyRgb/inject/openHistory/favoriteCurrent/exitPicker`）、`artkit://shortcuts-changed`、`artkit://color-picked`、`artkit://plugin-event{pluginId,event,data}`。
- Vite/TS 别名：`@plugin/color-picker`、`@plugin/reference-finder`、`@plugin/drawing-assistant`。
- 样式：Tailwind 4 + CSS 变量设计令牌（深色为主，支持浅色/跟随系统），强调色靛紫→天蓝。

## 9. 宿主状态与命令

- `AppState`：`paths / db / settings_store / settings / plugins(Arc<PluginManager>) / picker(PickerController) / shortcut / updates / monitors / recent / tray_present / shutting_down`。
- 命令：`app_bootstrap, update_settings, list_plugins, plugin_install, plugin_install_local, plugin_uninstall(id, removeData?), plugin_enable, plugin_disable, plugin_update, plugin_invoke, comm_send, plugin_window_open, plugin_window_cmd, plugin_window_list, list_shortcuts, set_plugin_shortcut, dialog_open_file, dialog_save_file, copy_text, picker_begin/probe/confirm/cancel/session_info, result_hide, open_main_page, open_dir(kind: data|logs|plugins|store|plugin-data|install), check_updates, clear_cache, validate_shortcut`。
- 快捷键：`src-tauri/src/hotkeys.rs` 统一注册/注销/冲突检测；`AppSettings.hotkeys` 持久化用户覆盖值（按 `pluginId:action` 键）；`shortcuts.rs` 保留取色会话的旧适配；插件启用时注册其 manifest `shortcuts`，禁用/卸载时全部注销。
- 托盘菜单每次重建后 `set_menu`；关闭主窗按设置决定最小化到托盘或退出。

## 10. 安全、隐私与数据

- 宿主本身不发起任何网络请求（更新检查返回本地/离线状态）；联网仅发生在参考图查找插件后端调用 Openverse / Wikimedia Commons / Unsplash / Pexels / Pixabay 的公开 API（及下载所选图片 / 缩略图）时，且会遵循系统代理设置。API Key 仅保存在参考图查找插件自己的 SQLite `search_providers` 表中，不写入宿主配置、日志或前端。
- 程序文件与用户数据分离：卸载默认保留 `%APPDATA%\com.artkit.desktop`（含 `plugin-data/<id>`）；卸载确认框可勾选同时删除插件用户数据。禁用插件只停进程/关窗口/注销快捷键，保留数据。
- 权限声明：`screen_capture, clipboard, global_shortcut, storage, overlay_window, file_write, file_dialog, network, floating_window, click_through, plugin_comm`；宿主对敏感命令做权限检查（如 `plugin_window_open` 需 `floating_window`，`setClickThrough` 需 `click_through`，`comm_send` 需 `plugin_comm`）。
- 插件私有数据位于各自 `plugin-data/<id>/`；插件后端只通过 RPC 获得数据，不共享数据库连接。
- 插件安装校验：仓库包以 `catalog.json` 的 SHA-256 校验；本地 zip 校验 manifest 与包结构；catalog 预留 `signature` 字段。
- 日志只记录启动、插件状态变化与错误，不记录屏幕内容或参考图内容。

## 11. 构建与发布管线

```text
npm run build:release
  ├─ 1  npm run build --workspace frontend                         → frontend/dist
  ├─ 2a cargo build --release -p artkit-plugin-color-picker
  ├─ 2b cargo build --release -p artkit-plugin-reference-finder
  ├─ 2c cargo build --release -p artkit-plugin-drawing-assistant
  ├─ 2d cargo build --release -p artkit-app --features tauri/custom-protocol
  │        └─ src-tauri/build.rs 先构建插件后端并同步插件仓库到 target/release/store
  ├─ 3  node scripts/pack-plugins.mjs                              → target/release/store/catalog.json（SHA-256）
  ├─ 4  node scripts/stage-payload.mjs                             → target/payload/{core,plugins,payload.json}
  ├─ 5  npm run build --workspace installer                        → installer/dist
  ├─ 6  cargo build --release -p artkit-installer                  → 内嵌负载
  └─ 7  复制 → dist/ArtKit-Setup-<version>.exe（打印 SHA-256）
```

安装目录布局：

```text
<InstallDir>/
├── ArtKit.exe
├── uninstall.exe              # ArtKitSetup.exe 副本，--uninstall 进入卸载模式
├── install.json               # 版本、安装时间、已选插件列表
├── plugins/<folder>/...       # 仅用户勾选的插件（启动时 sync_bundled 自动登记为 enabled）
└── store/                     # 完整插件仓库（catalog.json + 全部插件包），供插件中心后续安装/更新
```

运行时数据目录（`%APPDATA%\com.artkit.desktop`）：

```text
plugins/            # 通过插件中心安装到用户级的插件程序（.staging、.backup 同级）
plugin-data/<id>/   # 各插件私有数据
cache/ logs/ artkit.db settings.json
```

## 12. 后续扩展点与已知债务

- 新插件：在 `plugins/<name>/` 放 `manifest.json` + `plugin.json` + `backend/`（使用 `artkit-plugin-api` guest 运行时），静态资源放 `bin/`；`pack-plugins` / `stage-payload` 自动发现 `stage=stable` 的插件。前端 UI 在 `plugins/<name>/ui/` 并在 `registry.tsx` 注册；**新增插件不需要修改插件管理器与插件中心的核心逻辑**。
- 已知债务：取色会话管线（`picker.rs`）、遮罩/结果窗口创建、`tray.rs` 最近取色、`shortcuts.rs` 对 `picker.start` 的绑定、`SettingsPage` 的取色设置页与 `ShortcutsPage` 对 `settings.picker.shortcut` 的编辑仍为取色器专属适配层，后续可抽象为通用「插件命令/快捷键」与插件窗口声明。
- WASM 运行时：在 `PluginManager` 内新增分支，复用同一 RPC 协议。
- 捕获后端：可增加 WGC / DXGI Desktop Duplication 以支持 HDR。
- 远程更新与签名：`UpdateState` 与 catalog `signature` 已留扩展位。

## 13. 取色器 v1.1.0：颜色管理、跨软件注入与插件联动

所有新增能力都在 `plugins/color-picker/` 插件内（`com.artkit.color-picker`），宿主只提供快捷键注册、文件对话框、事件广播与通信总线，不含取色器业务代码。

### 13.1 后端模块拆分（`plugins/color-picker/backend/src/`）

| 文件 | 职责 |
| --- | --- |
| `plugin.rs` | RPC 入口与 `on_event`（总线消息处理）、偏好/统计/导入导出 |
| `store.rs` / `library.rs` | SQLite：`history`（新增 `source/source_image/name`）、`favorite_colors`（新增 `name/note/category/tags`）、`palettes` / `palette_items`；收藏夹文件夹 |
| `palette_io.rs` | 色板导入导出：JSON（ArtKit）/ GPL / ASE（Adobe Swatch Exchange，UTF-16BE 名称）/ CSS / TXT；`auto` 按内容识别格式 |
| `injection.rs` | 注入调度与状态机、设置持久化（`injection.json`）、日志（`inject-log.json`）、`inject.test` 连接测试 |
| `adapters/mod.rs` | 目标软件定义与识别（`Photoshop.exe`、`CLIPStudioPaint.exe` 含优动漫标题/路径判定、`sai2.exe`、Illustrator、Figma）、实例枚举、前台分类、`detect` |
| `adapters/photoshop.rs` | 原生 ExtendScript：写入临时 `.jsx`（`app.foregroundColor = SolidColor`）并用 `Photoshop.exe -r <jsx>` 交给运行中的实例执行，脚本把结果写入回执文件，插件读取回执核对 hex；无回执只报 `needs_confirm` |
| `adapters/keyboard.rs` | 键盘配方自动化：步骤模板（激活窗口 → 打开颜色入口 → 输入 `{{color}}` → 确认 → 返回），仅在用户显式授权后执行 |
| `adapters/clipboard.rs` | 剪贴板辅助：按目标软件可识别格式写入（HEX/RGB/RGBA），状态恒为 `copied` |
| `win.rs` | Win32 封装：进程/窗口枚举、前台窗口、`ClientToScreen`、非激活显示等 |
| `bridge.rs` | `ColorData` 统一结构、偏好 `Prefs`（`acceptPluginColors/quickInject/continuousPick/syncMarkerWithDrawingAssistant`） |

### 13.2 注入状态机（如实反馈）

| 状态 | 含义 | 前端提示 |
| --- | --- | --- |
| `injected` | 仅 Photoshop 脚本方式且回执校验通过 | 成功 |
| `needs_confirm` | 已执行键盘自动化 / 脚本无回执，需用户目视确认 | 警告 |
| `copied` | 仅写入剪贴板（剪贴板辅助或脚本不可用时的降级） | 已复制，未应用到软件 |
| `needs_authorization` | 键盘/脚本方式尚未授权 | 需授权 |
| `no_target` | 未识别到目标软件 | 选择目标 |
| `not_running` | 目标已指定但未检测到运行实例 | 请启动软件 |
| `unsupported` | 目标/模式组合无可用适配器（如空配方） | 不支持 |
| `failed` | 执行失败或中途异常 | 失败 |

### 13.3 色板文件格式

- **JSON**：`{app:"ArtKit", version:1, name, note, colors:[{hex,name,note}]}`（也接受纯数组或字符串数组）。
- **GPL**：`GIMP Palette` 头 + `R G B\t名称` 行（右对齐宽度 3，解析按空白切分取前三列为数字、其余为名称）。
- **ASE**：`ASEF` + 版本 1 + 块计数；组起止块 `0xC001/0xC002`，颜色块 `0x0001`（名称长度按 UTF-16 单元数，模型 `RGB ` 浮点 0–1，类型 2）；读取支持 RGB/CMYK/Gray。
- **CSS**：`:root { --color-xxx: #HEX; /* 名称 */ }`。
- **TXT**：每行 `#HEX [TAB 名称]`。

### 13.4 已知限制与隔离边界

- 隔离边界不变：插件后端为独立进程（崩溃隔离、独立数据目录），插件前端 UI 与宿主共享 WebView（非沙箱，靠权限声明与受限宿主 API 约束）。
- 本机无 Photoshop / CSP / 优动漫 / SAI2 安装，实机端到端注入（ExtendScript 回执、各软件键盘配方）未实测；默认配置为 Photoshop 用原生脚本、其余用剪贴板辅助，键盘配方需用户授权且可编辑。
- `syncMarkerWithDrawingAssistant`（默认关闭）控制注入成功后是否向绘画辅助发送 `COLOR_INJECTION_COMPLETED` 标记色。
- 画板悬浮图片取色采样原始解码像素（离屏 canvas，最长边 2400），不是截屏；参考图取色在 RF 后端对原始图片字节做 5-bit 直方图主色提取（最多 16 色，按颜色距离去重）。

## 14. 取色器 v1.2.0：独立 Software Adapter 与 Color Bridge 双向颜色同步

所有跨软件连接代码都在取色器插件后端 `plugins/color-picker/backend/src/link/` 中，**宿主 ArtKit（`src-tauri/`）不包含任何一款绘画软件的连接逻辑**，只照常运行插件进程并转发前端 RPC。

### 14.1 模块划分（`plugins/color-picker/backend/src/link/`）

| 文件 | 职责 |
| --- | --- |
| `mod.rs` | `LinkManager`：设置持久化（`link_settings.json`）、四适配器编排、`poll`/`observe`/`write`、回声抑制（事件来源标识 + 状态快照 + 去重窗口 `echoWindowMs`）、统一 `LinkSnapshot`（`#RRGGBB`、主/副色、活动槽、透明色） |
| `color_bridge`（`mod.rs` 内） | 统一颜色数据格式与槽位语义：`SlotColor`、`WriteSpec`（`fg`/`bg`/`both`/`swap`、`bg`、`transparent`）、`parse_hex_rgb`、HEX/RGB 归一化；适配器之间不互相调用内部连接代码 |
| `photoshop_adapter`（`photoshop.rs`） | 用户级 CEP 扩展（`%APPDATA%\Adobe\CEP\extensions\com.artkit.colorbridge`）+ ExtendScript/ActionManager；文件信箱 `cmd.txt` / `state_<pid>.txt` / `heartbeat_<pid>.txt`；面板自动探测所属 Photoshop PID，按 PID 路由多实例；安装/卸载/聚焦；`PlayerDebugMode` 写入 HKCU |
| `csp_companion_adapter`（`csp.rs`） | CSP Companion Mode：截屏解码二维码（`rqrr`，虚拟桌面多显示器/DPI 感知）或手动输入连接 URL → 解析 `s` 负载（IP 列表、端口、密码、generation）→ 地址白名单校验（仅本机/局域网私有地址，拒绝把配对凭据发往公网）→ TCP 分帧（`0x1E` 分隔、`0x00` 终止）→ `Authenticate` 握手与令牌轮换 → 心跳（`IdleTimerResetRequested`）→ 颜色读取/写入 → 保存配对会话并自动重连 |
| `sai2_adapter`（`sai2.rs` + `pe.rs`） | 安装探测（常见路径 + 注册表）、PE 版本资源/架构/`.text` 段 FNV-1a 64 指纹、运行进程识别；逐版本兼容数据库 `sai2_compat.json`（`software.sai2.record` 写入识别/结构校验/读/写/UI 刷新/备注/日期）；**未验证版本禁止内存访问**，返回不兼容并降级为复制 HEX |
| `udm_adapter`（`udm.rs`） | 优动漫 PAINT：PE 扫描多数投票动态定位 `ColorManager::Instance()` 全局指针（静态 RVA 仅兜底）；vtable 在镜像内 + active ∈ {0,1,0xFFFFFFFF} 校验；按 RGB→CMYK→HSV→HLS 取首个非零空间解码；写入 RGB/HSV 并维护活动槽；透明态读取 |
| `process_detector`（`winproc.rs`） | 进程查找（Toolhelp 快照）、模块基址、进程内存读写（`OpenProcess`/`ReadProcessMemory`/`WriteProcessMemory`）、窗口枚举 |
| `connection_manager` | `LinkManager` 中的状态机：`disconnected → connecting → connected → stale/error`；每个适配器记录最后心跳、最后错误、诊断日志（循环缓冲），`software.diagnostics` 输出 |
| `version_detector`（`pe.rs` + 各适配器） | PE 解析（版本资源、Machine、SizeOfImage、`.text` 段），Photoshop 版本/架构、SAI2 版本、UDM 版本 |
| `diagnostic_logger` | 每适配器诊断条目 + 状态摘要，供 `software.diagnostics` 与界面诊断面板展示 |

### 14.2 双向同步与防循环

- 前端「软件同步」页签每 2.5 秒调用 `software.poll`：读取各已连接适配器当前颜色，与上次快照比较；变化且不是本端刚写入的回声（`echoWindowMs` 内同色同槽）时作为外部改色回调 `onExternalColor` 更新取色器当前颜色。
- `picker.commit` 在 `autoPushOnPick` 开启时把取到的颜色推送给已连接且开启写入的适配器，结果放在返回的 `softwarePush` 字段。
- 主副色槽语义由各适配器转换（如 UDM 活动槽、CSP `ColorIndex` 0/1、PS fg/bg/swap），桥接层只使用统一的 `fg/bg/both/swap`。

### 14.3 新增 RPC（`software.*`）

`software.status`、`software.settings.set`、`software.poll`、`software.connect`、`software.disconnect`、`software.read`、`software.write`、`software.diagnostics`、`software.ps.install`、`software.ps.uninstall`、`software.ps.focus`、`software.csp.scan`、`software.csp.pairUrl`、`software.csp.unpair`、`software.sai2.record`。

### 14.4 各适配器验证状态（2026-12-21，如实声明）

| 适配器 | 状态 | 已实机验证 | 待实机验证 |
| --- | --- | --- | --- |
| Photoshop（本机 2026 27.1） | 已验证（单实例） | 用户级 CEP 扩展安装与重启自加载、PID 心跳、读 fg/bg、写 fg/bg、swap、真实画布画笔采用新色（`#3AA0FF` 蓝色笔迹）、PS 拾色器内部改色（`#6E95B8`）回传 ArtKit | 多实例 PID 路由不串色、数位板 WinTab 首笔压感、重启后自动恢复连接、不同 DPI |
| 优动漫 PAINT（本机 4.0.5.0 x64） | 已验证（单实例，面板不重绘） | 动态定位 ColorManager、结构校验、读取、界面改色（HSV-only 槽）回读、写 fg / 写 bg / 活动槽语义、透明态读取 | 写入透明色、swap、连续快速取色、断线重连、重启恢复；颜色面板/色轮刷新不支持 |
| Clip Studio Paint（Companion Mode） | **待实机验证**（本机未安装 CSP） | 单元测试/冒烟：未配对状态、协议编解码自检 | 全部实机链路：二维码扫描、握手、颜色读写、重连 |
| PaintTool SAI 2 | **待测试**（本机未安装 SAI2；仅版本探测与兼容数据库） | 冒烟：未验证时拒绝写内存、降级复制 HEX | 每个版本的识别/读写/UI 刷新需逐版本实测并 `software.sai2.record` 记录 |

## 15. 取色器 v1.3.0：专业调色工作台

界面与调色逻辑仍全部位于 `plugins/color-picker/` 插件内，宿主只承担取色会话管线、快捷键注册、文件对话框与事件广播；四软件连接代码继续只存在于插件后端 `link/`。

### 15.1 插件前端模块（`plugins/color-picker/ui/`）

| 模块 | 职责 |
| --- | --- |
| `engine/color.ts` | Color Engine：HEX/RGB/RGBA/HSL/HSLA/HSV/CMYK、sRGB↔XYZ(D65)↔Lab↔LCh、Yxy、OKLab/OKLCH、ΔE2000（Sharma 实现）/ΔE76、WCAG 对比度、色盲模拟（Machado 2009 + 全色盲亮度通道）、通道定义与文本格式化 |
| `engine/names.ts` | 中英文常见颜色名称库与近似匹配（最近邻 / 搜索），仅作近似命名提示 |
| `state/useUndoableState.ts` | 前景 / 背景 / 活动槽状态 + 撤销重做（650ms 内同 key 拖动合并，上限 80 步） |
| `PickerHomeView.tsx` | 工作台壳：顶栏（标题/全局搜索/目标软件与真实连接状态/紧凑切换/设置）、左侧导航（调色器/配色/辅助工具/色板/历史/收藏/软件同步/注入/插件联动/设置）、中间主区、右侧可折叠参数与辅助面板、底部快捷操作栏；按窗口宽度（≥1180 三栏、<1180 折叠、<860 左导航转横向）自适应；`uiScale` 缩放；通过 `<style>` 在 `.ak-cpw` 上按插件主题（深/浅/跟随系统）覆盖 `--ak-*` 令牌 |
| `components/ColorPreview.tsx` | 大面积当前色预览、原始/调整后分割对比、透明棋盘格、前景/背景双槽（锁 / 透明 / 交换 / 重置）、点击复制 |
| `components/Pickers.tsx` | HSV 平面、HSL 平面、色相条、色相环（12/24/连续/环+三角形/环+内部平面）、RGB 滑块、灰度、CMYK 滑块 |
| `components/ParamPanel.tsx` | HEX 输入（#/无#、3/4/6/8 位）、Alpha（0–100% / 0–1）、透明色开关、13 种格式通道输入与复制、后端 ICC CMYK 说明 |
| `components/HarmonyView.tsx` | 色相环 + 9 种配色模式（单色/类似/互补/分裂互补/三角/四角/矩形/正方形/自定义角度）、角度与饱和度/明度调整、逐色锁定与微调、随机生成、保存到色板；6 种色带（明度/饱和度/色相/冷暖/相近/互补，5–15 色） |
| `components/ToolsView.tsx` | 双色对比（HEX/RGB/HSL/Lab/OKLCH、ΔE2000/ΔE76、WCAG AA/AAA）、四类色盲模拟、颜色名称近似匹配与名称搜索 |
| `components/SettingsView.tsx` | 设置中心：外观 / 默认颜色 / 取色 / 色板 / 软件同步 / 快捷键（录制 + 冲突校验 + 恢复默认）/ 数据与隐私（存储位置、备份、导出导入、清历史、重置） |
| `components/AuxPanel.tsx` | 当前色浅→深 9 色、相近色、互补色、默认色板快捷色块 |
| `components/SearchBox.tsx` | HEX/RGB/HSL 文本定位 + 名称搜索 + 跨色彩/色板/历史搜索（后端 `search.colors`） |
| `PalettesView.tsx` | 列表/网格视图；色板收藏、默认、复制、重命名、删除（默认色板禁删）；色块拖动排序与跨色板拖动；ASE/GPL/JSON/CSS/SCSS/SVG/TXT/CSV 导出与导入预览 |
| `FavoritesView.tsx` / `ColorHistoryView.tsx` | 收藏排序/分类/搜索；历史恢复/删除/清空 |
| `SoftwareLinkView.tsx` | 软件同步面板（可接收工作台统一轮询结果 `externalPayload`），主副色读写、交换、连接/断开、PS 扩展安装/修复/卸载、CSP 扫码/URL 配对、SAI2 版本兼容表与诊断 |
| `windows/OverlayWindow.tsx` | 取色遮罩与放大镜：5×/8×/12×/16×、像素网格（G 切换、按住 Shift 临时隐藏）、Enter 确认、偏好持久化到 `localStorage`（`ak.colors.pickerPrefs`） |

### 15.2 插件后端扩展（`plugins/color-picker/backend/src/`）

- `colorx.rs`（新）：sRGB↔XYZ(D65)、Lab/LCh、Yxy、OKLab/OKLCH、HSL/HSV、CMYK 公式；`delta_e_2000`/`delta_e_76`、相对亮度与对比度、`simulate_blindness`、`analyze`（全部格式字符串 + 数值 + 参考条件）、`harmony`、`ramp`。
- `settings.rs`（新）：`ui_settings.json`（appearance / defaults / sampler / palette / sync 五组），含默认值、嵌套合并、范围归一化。
- `store.rs` / `library.rs`：`palettes` 增 `favorite`、`is_default`（唯一默认）列与 `preview` 预览，收藏置顶排序，默认色板禁删；新增 `set_palette_favorite`、`set_default_palette`、`duplicate_palette`、`palette_add_many`、`palette_move_item`；`favorite_colors` 增 `position` 与 `favorites_reorder`。
- `palette_io.rs`：新增 SCSS / SVG / CSV 写出与解析，8 种格式往返单测；`detect_format`、`palette_name_hint` 供导入预览。
- `plugin.rs`：新增 RPC `color.formats / metrics / harmony / ramp / blind`、`settings.get / set`、`data.storageInfo / resetSettings / backupNow`、`favorites.reorder`、`palettes.setFavorite / setDefault / duplicate / addMany / moveItem`、`palette.parseFile`、`search.colors`；`software.write` 支持 `slot: fg|bg|both|swap`、`bg`、`transparent`、`targets`。

### 15.3 工作台内的同步与防循环

- 用户在工作台改色（选择器 / 数值 / 色块 / 交换 / 撤销重做）后 420ms 防抖写入默认目标软件前景色，条件：`sync.mode === "realtime"`、方向不是 `software-to-artkit`、`sync.autoSync` 开启、且该适配器 `writeEnabled` 未关闭。
- 工作台全局唯一 2.5s `software.poll` 轮询：刷新顶栏与「软件同步」状态，并把 `changes` 中经后端回声抑制（来源标识 + 快照 + 回显窗口）过滤后的外部改色静默写入对应颜色槽（不入撤销历史、不回推软件、锁定槽拒绝并提示），按 `sync.notify` 决定是否 toast；`mode === "paused"` 或方向为 `artkit-to-software` 时忽略外部改色。
- 同步模式（双向实时 / 手动 / 暂停）、方向与自动同步开关位于「软件同步」页与设置中心；`Alt+Shift+D` 手动同步当前活动槽颜色，`Alt+Shift+M` 暂停/恢复。
- 接收其他插件颜色（`color.received`）时应用为前景色并触发正常同步流程；屏幕取色结果按 `sampler.autoFavorite` / `sampler.autoSync` 处理，宿主已推送时不重复推送。
- 放大镜倍率、自动复制、自动保存历史同时同步到宿主 `AppSettings.picker`，保证遮罩窗口会话使用同一套参数。

### 15.4 测试

- `cargo test -p artkit-plugin-color-picker`：20 项（新增 colorx / settings / palette_io 8 格式往返 / 色板收藏默认复制移动排序等）。
- `node scripts/smoke-color-picker.mjs`：75 项（新增工作台 RPC 全部路径：设置读写归一化、13 种色彩空间与参考值、ΔE2000/对比度、配色/色带/色盲、色板增强、导入预览、搜索、存储信息/备份/重置）；该烟测同时发现并修复了 `search.colors` 在色板循环中重复加锁的自锁缺陷。
- 跨软件实机验证状态沿用第 14.4 节：Photoshop 2026 27.1 与优动漫 PAINT 4.0.5 已实测读写/回传；CSP Companion Mode 仍「待实机验证」、SAI2 仍「待测试」。

## 16. Reference Finder v1.2.0 与 Drawing Assistant v1.2.0：独立悬浮窗口、辅助线覆盖层与插件联动

### 16.1 模块边界

| 位置 | 职责 |
| --- | --- |
| `plugins/reference-finder/backend/src/net.rs` | 共享 `ureq` Agent（环境变量代理 / Windows 注册表系统代理）、JSON 与二进制下载、中文错误映射、图片解码与 900px 预览编码、缩略图磁盘缓存 |
| `plugins/reference-finder/backend/src/providers.rs` | 5 个来源的元数据目录（`catalog()`）、`SearchFilters`、`search()`（`all` 模式遍历启用来源、每源错误隔离、结果交错合并）、Openverse / Wikimedia / Unsplash / Pexels / Pixabay 各自适配函数 |
| `plugins/reference-finder/backend/src/store.rs` | `reference.db`：`images`（含 `content_hash` / `last_used_at`，PRAGMA 检查后 `ALTER TABLE` 迁移）、`image_tags`、`image_favorites`、`collections`、`search_history`、`search_providers`、`settings` |
| `plugins/reference-finder/backend/src/plugin.rs` | RPC 分发、搜索缩略图内存缓存（≤400 条）与磁盘缓存清理（≤300MB）、下载内容哈希去重、本地导入（格式 / 大小 / 数量校验 + 哈希去重）、批量删除、`image.dataUrl`（>18MB 回退 900px 预览）、`providers.*` |
| `plugins/drawing-assistant/backend/src/store.rs` | `drawing.db`：`boards` / `items`、`floats`（悬浮记录与窗口状态）、`assistant_settings`（键值设置，`guides` 存于此） |
| `plugins/drawing-assistant/backend/src/plugin.rs` | 画板 / 悬浮 RPC、`add_floats`（同图去重 + `pending_open` 队列）、`store_asset`（`assets/<sha256[..16]>.<ext>` 内容寻址）、`image_size_from_bytes`（PNG / JPEG / GIF / BMP / WebP / TIFF 头解析）、`guides.get/set/reset`（与默认值深度合并）、`on_event` 按 `payload.mode` 分流 `float` / `board` |
| `plugins/drawing-assistant/ui/floatHost.ts` | `ensureFloatWindow`（按记录 id 作为窗口 key 调 `pluginWindowOpen`）、`openPendingFloatWindows`（轮询 `float.takePending` 防后端处理时序）、`targetMonitors` + `syncGuideWindows`（每目标显示器一个覆盖窗并按物理像素 `setPhysicalBounds` 铺满 + 置顶 + 鼠标穿透）、`toggleGuidesVisibility` |
| `plugins/drawing-assistant/ui/FloatWindow.tsx` | 单图独立悬浮窗：透明背景、transform 缩放 / 旋转 / 翻转、透明度、悬停工具栏（Tab 固定）、`startDragging`（失败回退手动 `setBounds`）、滚轮缩放、Shift+滚轮旋转、450ms 轮询 `getBounds` 回写持久化 |
| `plugins/drawing-assistant/ui/GuideWindow.tsx` | 透明 SVG 覆盖层：grid / thirds / center / cross / horizontal / vertical / diagonal / golden / symmetry / parallel / custom（法向量偏移）/ ruler；600ms 轮询 `guides.get` 同步设置 |
| `plugins/drawing-assistant/ui/AssistantPanels.tsx`、`DrawingAssistantView.tsx` | 悬浮图片管理面板（活动 / 最近关闭 / 恢复 / 定位 / 穿透开关 / 删除）、辅助线设置面板（11 类线独立开关 + 参数 + 颜色 / 透明度 / 线宽 / 锁定 / 显示器 / 恢复默认）、统计卡与 toast |

### 16.2 悬浮窗口生命周期

1. 来源：Reference Finder 卡片「悬浮参考」/ 批量悬浮 → `comm_send(OPEN_REFERENCE_IMAGE, {images, mode:"float"})`；或 Drawing Assistant 画板 / 图片取色中 `float.open`。
2. 后端把每张图按内容哈希写入 `assets/`（已存在则复用），在 `floats` 表中查找同一 `asset_path` 的活动记录（已悬浮则复用并刷新），否则插入新记录（默认窗口位置与尺寸按图片宽高计算并夹在屏幕内），新记录 id 进入 `pending_open`。
3. 宿主前端 `COMM_HANDLERS[DA]` 收到 `artkit://comm-message` 后调用 `openPendingFloatWindows(2000)`；`ensureFloatWindow` 以 `{key: id, width, height, x, y, transparent: true, decorations: false, alwaysOnTop: true, skipTaskbar: true, resizable: true, clickThrough: false}` 调 `plugin_window_open`，同一 key 复用已有窗口。
4. 窗口内 `FloatWindow` 读取记录 → `float.get` 取原图 data URL → 显示；用户操作即时 `float.update` 持久化；窗口移动 / 缩放由轮询 `getBounds` 写回 `winX/winY/winW/winH`。
5. 关闭：`float.close` 写 `closed_at` 并把 `click_through` 清零（避免恢复时仍不可点击），随后关闭前端窗口；「恢复悬浮」调 `float.restore`（清 `closed_at` 并重新入队 `pending_open`）再打开窗口并套用保存的位置尺寸。
6. 全局安全阀：主程序「悬浮图片」面板始终列出全部活动悬浮（含穿透中的窗口），可直接「关闭穿透 / 关闭 / 定位 / 删除记录」；主程序退出、插件禁用 / 卸载时宿主 `close_for_plugin` 关闭全部 `pw-*` 窗口。

### 16.3 辅助线覆盖层

- Drawing Assistant 读取 `api.bootstrap().monitors`（含各显示器物理坐标、尺寸与缩放比），为 `guides.display`（`all` / `primary` / `m<i>`）选中的每台显示器各开一个 `pw-*:guides` 窗口（`key = mon<i>`），调用 `setPhysicalBounds` 铺满该显示器物理像素区域，并 `setAlwaysOnTop({enabled:true})` + `setClickThrough({enabled:true})`，因此覆盖层永远不拦截绘画软件鼠标输入，也无法被普通点击选中。
- 颜色 / 透明度 / 线宽 / 各线开关与参数保存在 `assistant_settings["guides"]`；`guides.reset` 恢复默认；修改即 `guides.set` 并由 600ms 轮询传递到覆盖窗。
- 显示 / 隐藏：`guides.visible=false` 时关闭覆盖窗；true 时重新同步。快捷键 `guides.toggle`（默认 `Ctrl+Alt+G`，manifest `shortcuts` 中声明）经宿主 `artkit://plugin-action` → `PLUGIN_ACTION_HANDLERS[DA]` → `toggleGuidesVisibility()`。
- 边界声明：辅助线只是屏幕上的观察辅助，不调用也不声称控制任何绘画软件内部的对称 / 镜像 / 吸附功能。

### 16.4 数据表

| 数据库 | 表 | 说明 |
| --- | --- | --- |
| `reference.db` | `reference_images`（表名沿用旧版 `images`，含 `content_hash`、`last_used_at`、`provider`、`license`、`favorite`、`collection_id` 等） / `image_tags` / `image_favorites` / `search_history` / `search_providers` / `settings` / `collections` | 图片文件（原图、预览）放 `library/`，缩略图放 `thumbs/`，SQLite 只存元数据与路径 |
| `drawing.db` | `boards` / `items` / `floats` / `assistant_settings` | 素材文件放 `assets/`（内容寻址）；`marker.json` 保留 |

### 16.5 联动协议扩展（兼容旧版）

- `OPEN_REFERENCE_IMAGE.payload`：新版 `{images:[{title,author,pageUrl,dataUrl,width?,height?}], mode:"float"|"board"}`；旧版 `{image:{...}}` 或 `{images:[...]}`（无 mode）仍按 `board` 处理，保持向后兼容。
- 联动要求两个插件均已安装且启用：Drawing Assistant 未安装 / 禁用 / 未运行时，宿主返回 `not_installed / disabled / not_running`，Reference Finder 给出引导并保持搜索与图库可用。

### 16.6 测试

- `cargo test -p artkit-plugin-reference-finder -p artkit-plugin-drawing-assistant`：2 + 5 项（哈希去重与批量删除、来源开关与 Key 存取、颜色名映射、缺 Key 报错、`all` 模式错误隔离、`deep_merge`、GIF/BMP 尺寸解析）。
- `node scripts/smoke-reference-drawing.mjs`：63 项通过（真实独立进程 + 临时数据目录；包括 Openverse 真实联网搜索、缩略图、下载去重、入库与历史）。该烟测首轮发现并修复了 3 个真实缺陷：① `add_floats` 中 `if let Some(dup) = self.lock().find_open_float_by_asset(..)? { self.lock().touch_float(..) }` 临时 `MutexGuard` 跨分支存活导致的互斥锁自锁；② 参考图查找 crate 未启用 `image` 的 `bmp` / `tiff` 解码 feature 导致 BMP 导入全部失败；③ `ureq` 未遵循 Windows 系统代理导致 Openverse 连接超时（新增系统代理识别），以及 Wikimedia `cirrussearch-too-busy-error` 被误当作空结果（新增退避重试与明确报错）。
- 回归：`node scripts/smoke-color-picker.mjs` 75 项通过；`npx tsc --noEmit` 0 错误；`npm run build:frontend` 成功。
- 实机交互（悬浮窗覆盖在绘画软件上、多显示器 / 混合 DPI、鼠标穿透后的恢复、与 Photoshop / CSP / 优动漫 / SAI2 的逐项兼容矩阵）未在自动化中覆盖，需按 `docs/compatibility-testing.md` 人工确认。
