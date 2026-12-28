# ArtKit 架构审查与插件化修正方案

> 审查日期：2026-12-21　审查范围：`src-tauri/`、`crates/*`、`plugins/*`、`frontend/`、`installer/`
> 结论：ArtKit 的插件内核（独立进程 + stdio JSON-RPC + manifest）已经成立，屏幕取色器的业务逻辑也已经位于独立插件进程中；但 **Host 仍混入了取色器专属的编排代码与界面**，插件管理器缺少**插件通信、权限约束、依赖检查、原子更新、卸载保留数据**等能力，前端缺少**插件贡献的工具导航与插件窗口机制**，Plugin Center 功能不完整。本轮按「Host 只做宿主」重构，并以两个全新独立插件（Reference Finder、Drawing Assistant）验证宿主不再随工具增长。

## 一、现状盘点（基于代码）

| 层 | 位置 | 现状 | 判定 |
| --- | --- | --- | --- |
| 插件进程内核 | `crates/artkit-plugin-api` | `manifest.rs` 定义 Manifest；`package.rs` 加载/校验包；`protocol.rs` 定义 JSON-RPC 行协议；`integrity.rs` 目录 SHA-256；`guest.rs` 提供子进程侧 stdio 循环 | ✅ 保留，需扩展 |
| 插件管理 | `crates/artkit-plugin-manager` | 发现、登记、store/本地 zip 安装、启停、崩溃监听与自动重启、状态广播 | ⚠️ 能力不全（见下） |
| 取色器插件 | `plugins/color-picker` | 独立进程 `artkit-plugin-color-picker.exe`：屏幕采样、颜色转换、历史/收藏（SQLite 位于插件私有数据目录）；`ui/` 提供历史/收藏组件 | ✅ 已是独立插件，保留 |
| 取色器编排 | `src-tauri/src/picker.rs`、`lib.rs::create_result_window`、`tray.rs`、`state.rs::PickerController` | 显示器遮罩窗口、鼠标轮询采样、结果面板窗口、剪贴板写入、托盘「最近取色颜色」（直接调用取色器插件 `history.list`） | ❌ 取色器专属逻辑写在 Host |
| 取色器界面 | `frontend/src/windows/OverlayWindow.tsx`、`ResultWindow.tsx`、`pages/HistoryPage.tsx`、`FavoritesPage.tsx` | 取色遮罩/结果面板窗口组件与历史/收藏页面壳位于 Host 前端，Sidebar 固定写死「颜色历史」「颜色收藏」两个入口 | ❌ 插件界面未归属插件 |
| Host 前端 | `frontend/src/App.tsx`、`Sidebar.tsx`、`hooks/useApp.tsx` | 按固定路由渲染页面；窗口按 label 写死为取色遮罩/结果面板；无「插件工具」动态导航；无插件窗口承载 | ❌ 单体式页面结构 |
| Plugin Center | `frontend/src/pages/PluginCenterPage.tsx` | 只有分类筛选 + 安装/启用/详情；没有「推荐 / 全部 / 已安装 / 更新 / 管理」分区，没有更新、卸载、权限/运行状态详情 | ⚠️ 需要重做 |
| 插件管理器能力缺口 | `manager.rs` | ① 无插件间通信与能力路由；② `permissions` 只做展示、无约束；③ `dependencies` 只解析不校验；④ `uninstall` 无条件删除用户数据；⑤ `update` = 卸载 + 重装，非原子、无回滚；⑥ manifest 缺 `min_host_version` / `capabilities`；⑦ 已安装插件状态 `running` 已有但未暴露给前端轮询事件之外的详情；⑧ 规划插件靠 `stage=planned` 的静态清单，新插件无需改管理器（这一点正确） | ❌ 需要补齐 |
| 安装程序 | `installer/` | 动态读取负载内的 stable 插件并生成可勾选列表；本次新增插件仅需进入负载，无需改安装器逻辑 | ✅ 自动适配 |

### 已确认不是问题的地方

- 插件不是 `dlopen` Rust DLL，而是**独立可执行文件 + stdio JSON-RPC（LSP 风格 `Content-Length` 之外的行分隔 JSON）**，插件崩溃只影响子进程，Host 的 `watch_crashes` 线程负责重启与状态更新。
- 插件包是「目录 + `manifest.json` + `plugin.json`（入口、命令、命令参数、界面入口、能力）+ `bin/*.exe`」，安装前校验目录 SHA-256，卸载/禁用不会触碰其他插件目录。
- 每个插件的数据目录为 `%APPDATA%\com.artkit.desktop\plugin-data\<插件 id>\`（由 Host 在 `configure` 阶段下发），插件进程之间不共享路径。

## 二、修正方案（本轮落地）

### 1. 插件规范（`artkit-plugin-api`）
- Manifest 增加 `min_host_version`（Host 版本低于要求时拒绝安装/加载并给出明确提示）与 `capabilities`（插件对外提供的能力，可用于插件间发现；`plugin.json` 中的同名数组在加载时合并）。
- 权限词汇统一并在 UI 给出中文说明：`screen_capture`、`clipboard`、`global_shortcut`、`storage`、`overlay_window`、`network`、`file_write`、`floating_window`、`click_through`、`plugin_comm`。
- guest 运行时支持**宿主推送事件**：Host 可向插件进程 stdin 写入 `{"event":"comm.message","data":{…}}`，插件通过 `on_event` 回调处理（如 Drawing Assistant 接收 `OPEN_REFERENCE_IMAGE`）。

### 2. 插件管理器（`artkit-plugin-manager`）
- **依赖检查**：安装、更新、启用前校验 `dependencies`（必须已安装、版本满足、已启用），缺失时返回可读错误 `缺少依赖插件 …`。
- **卸载分离数据**：`uninstall(id, remove_data)`；默认保留 `plugin-data/<id>`，用户显式勾选才删除。
- **原子更新 + 回滚**：`update` 改为 新版本先复制到 `plugins/.staging/<id>-<时间戳>` 并校验 SHA-256 → 停用旧进程 → 旧目录改名到 `plugins/.backup/<id>-<时间戳>` → staging 改名就位 → 激活；激活失败或目录替换失败则回滚到备份并保持旧版本可用；成功后删除备份。安装（含本地包升级）共用同一套交换逻辑。
- **进程级消息投递**：`deliver(target_id, event, data)` 向指定插件进程推送事件；`find_by_capability(cap)` 按 Manifest 能力发现插件，不写死插件 ID。
- **运行状态**：保持 `running / state / lastError` 字段并在每次状态变化时通过 `ManagerEvent::StateChanged` 广播给前端。

### 3. Host：插件通信服务（`src-tauri/src/comm.rs`）
- 统一消息协议：`{ action, payload }`，`action → 所需能力` 路由表只存在于 Host（如 `OPEN_REFERENCE_IMAGE → board.reference.open`）。
- `comm_send(from, action, payload)`：按能力查找已安装插件 → 未安装返回 `not_installed`（附可读提示）、已禁用返回 `disabled`、未运行则自动激活 → 向目标插件进程投递 `comm.message` 事件 → 同时向所有窗口广播 `artkit://comm-message`（带 `targetPluginId`），供目标插件的前端（如悬浮画板窗口）即时响应。
- 发送方必须在 Manifest 声明 `plugin_comm` 权限；发送方与接收方不直接调用彼此函数，也不访问彼此数据目录。

### 4. Host：通用插件窗口服务（`src-tauri/src/plugin_windows.rs`）
- `plugin_window_open(pluginId, view, params)`：仅对已安装、已启用且声明 `floating_window` 权限的插件开放；创建无边框透明置顶窗口 `pw-<key>-<n>`，加载宿主前端并按 `?plugin=<id>&view=<view>` 渲染**插件自己贡献的窗口组件**。
- `plugin_window_cmd(label, "setClickThrough" | "setAlwaysOnTop" | "close", params)`：`setClickThrough` 要求插件声明 `click_through` 权限（`WS_EX_LAYERED | WS_EX_TRANSPARENT`）。
- 取色器的遮罩窗口与结果面板仍由 Host 的取色会话管线创建（需要逐显示器坐标、无焦点显示、不进入截图等系统能力），但其**界面组件迁入 `plugins/color-picker/ui/windows/`**，Host 只保留通用会话服务。

### 5. Host 前端：插件贡献注册表
- 新增 `frontend/src/plugins/registry.tsx`：`PLUGIN_VIEWS`（插件 id → 工具页组件）与 `PLUGIN_WINDOW_VIEWS`（`pluginId:view` → 窗口组件）。Host 只认注册表，不认具体工具。
- 侧栏新增「我的工具」分区：只列出**已安装且已启用**、并在注册表中有入口的插件；点击进入插件的功能界面。移除 Host 写死的「颜色历史 / 颜色收藏」入口（改为取色器工具页内的标签页）。
- `App.tsx` 收到 `?plugin=…&view=…` 时从注册表渲染窗口组件；主界面收到目标为绘画辅助的 `artkit://comm-message` 时自动打开画板窗口。

### 6. Plugin Center 重做
- 分区：推荐插件 / 全部插件 / 已安装插件 / 插件更新 / 插件管理，支持搜索与分类筛选。
- 卡片：图标、名称、简介、版本、作者、分类、状态徽标、安装或打开按钮、详情入口。
- 已安装：打开、启用、禁用、更新、卸载（确认框内可选「同时删除该插件的用户数据」）、查看权限、查看依赖、查看运行状态与数据目录。
- 未安装：仅安装入口；禁用插件显示「已禁用」；`planned` 插件只读展示为「即将推出」，不可安装。

### 7. 两个新插件（全部业务代码位于各自目录，Host 不新增工具逻辑）
- `plugins/reference-finder`（`com.artkit.reference-finder`）：独立 Rust 后端（联网搜索 Openverse / Wikimedia Commons、缩略图缓存、SQLite 本地图库、收藏夹与标签、搜索历史）+ `ui/` 瀑布流界面。
- `plugins/drawing-assistant`（`com.artkit.drawing-assistant`）：独立 Rust 后端（画板与素材 SQLite 存储、布局持久化、接收 `OPEN_REFERENCE_IMAGE`）+ `ui/` 主页面与透明悬浮画板窗口（缩放/旋转/翻转/透明度/拖动/置顶/鼠标穿透/辅助线/网格九宫格/布局保存）。
- 插件目录保持源码平铺（`plugins/<folder>/`），安装后运行目录为「安装目录 `plugins/installed/<folder>/` + 用户数据 `%APPDATA%\com.artkit.desktop\plugin-data/<id>/`」，与既有结构兼容。

## 三、隔离边界说明（如实声明）

- **后端进程级隔离**：每个插件的 Rust 后端是独立进程，独立地址空间、独立权限、独立数据目录；Host 仅通过 stdin/stdout JSON-RPC 通信，崩溃互不影响。
- **前端界面不是进程隔离**：插件 `ui/` 以 React 组件形式编译进 Host 前端（同一 WebView），通过宿主命令白名单调用后端能力，不直接访问文件系统（`tauri.conf.json` 未开启任意 fs 权限）。因此前端层面属于「同进程 + 权限/API 约束」，不宣称沙箱隔离。
- **Host 内的取色会话服务**（遮罩窗口、采样轮询、剪贴板、结果面板）属于系统能力适配层：它只服务取色器插件，代码暂时仍在 Host 的 `picker.rs`。本轮将相应界面组件迁入插件目录、命令保持通用命名；后续迭代应把这套「全屏拾取会话」抽象为独立系统服务 crate，供其他需要屏幕拾取的插件复用。

## 四、实施顺序与验证

1. 插件 API 与管理器改造 → `cargo test --workspace`。
2. 取色器界面归属迁移 → 构建通过、取色流程回归。
3. Reference Finder 插件（后端 + UI）→ 安装包、单独安装/卸载验证。
4. Drawing Assistant 插件（后端 + UI + 悬浮窗口）→ 单独安装/卸载验证。
5. 插件联动（`OPEN_REFERENCE_IMAGE`）→ 已安装/未安装/已禁用/未运行四种分支验证。
6. 插件中心与工具导航 → 发布构建、`--selftest`、GUI 走查。

> 说明：会话内实际完成情况与验证结果见本轮交付回复；若文档与实机有出入，以实机验证为准。