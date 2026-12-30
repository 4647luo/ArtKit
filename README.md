<p align="center">
  <b>简体中文</b> · <a href="./docs/i18n/README.zh-TW.md">繁體中文</a> · <a href="./docs/i18n/README.en.md">English</a> · <a href="./docs/i18n/README.ja.md">日本語</a> · <a href="./docs/i18n/README.ru.md">Русский</a> · <a href="./docs/i18n/README.ko.md">한국어</a> · <a href="./docs/i18n/README.es.md">Español</a> · <a href="./docs/i18n/README.pt.md">Português</a> · <a href="./docs/i18n/README.vi.md">Tiếng Việt</a>
</p>

# ArtKit

**ArtKit（铜锣烧工具箱）** 是一款面向插画师、漫画创作者与数字绘画爱好者的 Windows 桌面绘画辅助工具箱。

把绘画时常用的取色、调色、找参考和素材管理集中到一个应用里，减少在多个软件之间来回切换的麻烦。功能按需安装，可随时启用、停用或卸载。

## 主要功能

| 功能 | 能做什么 |
| --- | --- |
| **取色器** | 屏幕取色放大镜、专业调色工作台、色板与历史记录、收藏夹、配色与色彩对比工具 |
| **找参考** | 多来源在线搜索参考图，支持来源筛选、详情预览，一键收藏或发送到画布 / 素材库 |
| **参考画布** | 把多张参考图放进独立画布，自由拖动缩放、调整透明度，支持置顶显示和自动保存 |
| **素材库** | 本地参考素材管理，支持分类、标签、收藏、搜索排序、批量整理和大图预览 |

### 取色器

- 屏幕取色：快捷键呼出取色放大镜，按屏幕实际显示像素取色，支持多显示器与高 DPI。
- 调色工作台：色轮、色相条、明度滑块、RGB / HSL / HSV / CMYK 等多种调色方式，支持色板、渐变、历史、收藏与撤销重做。
- 颜色同步：支持与 Photoshop、Clip Studio Paint、优动漫 PAINT、SAI2、Krita、画世界 Pro 等软件进行颜色互通；也可以设置打开绘画软件后自动弹出调色面板。
- 其他：快捷复制 HEX / RGB、自定义全局快捷键、颜色标记与插件联动。

不同绘画软件及版本的同步支持程度不同；无法直接写入时会降级为复制 HEX 色值或保留原颜色。

### 找参考

- 在一个窗口里搜索多个来源的参考图，结果以瀑布流卡片展示，支持按比例、尺寸、颜色等条件筛选。
- 图片详情可查看原图、作者、来源和许可信息，支持收藏、下载到本地或发送到参考画布 / 素材库。

### 参考画布

- 独立参考图画布，支持本地图片、拖入和粘贴。
- 自由摆放、缩放、调整透明度和置顶，布局自动保存。

### 素材库

- 本地优先的参考素材库，支持多级分类、标签、收藏和评分。
- 支持搜索、筛选、排序、网格 / 瀑布流 / 大图预览与批量操作。

## 支持语言

简体中文、繁體中文、English、日本語、Русский、한국어、Español、Português、Tiếng Việt。

安装程序会自动识别系统语言并选择合适的界面语言。

## 安装与使用

1. 运行安装程序 `ArtKit-Setup-1.0.0.exe`。
2. 按向导选择需要安装的功能和安装位置。
3. 启动 ArtKit，在「我的工具」中打开对应功能。

系统要求：Windows 10（1809 及以上）或 Windows 11；Windows 10 可能需要安装 WebView2 Runtime（Windows 11 通常已自带）。

## 数据与隐私

- ArtKit 是本地桌面应用，取色历史、色板、参考图和素材库保存在本机。
- 不会上传屏幕内容或绘画文件。
- 参考图搜索需要联网；第三方来源的 API Key 只保存在本机。
- 屏幕取色读取的是屏幕最终显示像素，不是绘画软件内部图层颜色；独占全屏、DRM 保护内容或 HDR / 广色域显示可能产生偏差。

## 注意事项

- 本软件尚未进行代码签名，Windows SmartScreen 可能提示「未知发布者」，确认来源后可选择「仍要运行」。
- 颜色同步需要对应绘画软件正在运行；不同软件版本支持程度不同，失败时请使用复制 HEX 色值的方式。
- 参考图版权与许可归原作者及来源平台所有，使用前请自行确认授权范围。

## 反馈与联系

- 邮箱：lianjingup@outlook.com
- QQ 群：1134997677
- 问题反馈：[GitHub Issues](https://github.com/4647luo/ArtKit/issues)
- 爱发电：https://ifdian.net/a/ArtKit
- Ko-fi：https://ko-fi.com/artkit100（捐赠支持本项目）

如果 ArtKit 对你有帮助，欢迎在软件内赞赏支持。

## 开发与构建

环境要求：Rust stable（MSVC）、Node.js 20+、Visual Studio 2022 Build Tools、WebView2 Runtime。

```powershell
npm install
npm run build:release
```

更多技术文档见 [`docs/`](docs/)。
