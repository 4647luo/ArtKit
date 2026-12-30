<p align="center">
  <a href="../../README.md">简体中文</a> · <a href="./README.zh-TW.md">繁體中文</a> · <b>English</b> · <a href="./README.ja.md">日本語</a> · <a href="./README.ru.md">Русский</a> · <a href="./README.ko.md">한국어</a> · <a href="./README.es.md">Español</a> · <a href="./README.pt.md">Português</a> · <a href="./README.vi.md">Tiếng Việt</a>
</p>

# ArtKit

**ArtKit (铜锣烧工具箱)** is a Windows desktop drawing companion toolbox for illustrators, comic creators, and digital art enthusiasts.

It brings together the color picking, color adjustment, reference searching, and asset management tools commonly used while drawing into one application, saving you the hassle of switching back and forth between multiple programs. Features are installed on demand and can be enabled, disabled, or uninstalled at any time.

## Key Features

| Feature | What it does |
| --- | --- |
| **Color Picker** | Screen color picker magnifier, professional color adjustment workspace, palettes and history, favorites, color scheme and color contrast tools |
| **Reference Finder** | Online reference image search across multiple sources, with source filtering, detail previews, and one-click favorites or sending to the canvas / asset library |
| **Reference Board** | Place multiple reference images on an independent canvas, drag and scale freely, adjust opacity, with always-on-top display and auto-save |
| **Asset Library** | Local reference asset management with categories, tags, favorites, search and sorting, batch organization, and large preview |

### Color Picker

- Screen color picking: open the color picker magnifier with a shortcut and sample colors from the pixels actually displayed on screen; supports multiple monitors and high DPI.
- Color adjustment workspace: color wheel, hue bar, lightness sliders, RGB / HSL / HSV / CMYK and more, with palettes, gradients, history, favorites, and undo/redo.
- Color sync: exchange colors with Photoshop, Clip Studio Paint, 优动漫 PAINT, SAI2, Krita, 画世界 Pro, and other software; you can also set the color panel to appear automatically when a drawing app opens.
- Other: quick copy of HEX / RGB, customizable global shortcuts, color markers, and plugin integration.

Sync support varies by drawing app and version; when direct writing is unavailable, it falls back to copying the HEX value or keeping the original color.

### Reference Finder

- Search reference images from multiple sources in one window; results are shown as waterfall cards and can be filtered by aspect ratio, size, color, and more.
- Image details show the original image, author, source, and license information; supports favorites, downloading locally, or sending to the Reference Board / Asset Library.

### Reference Board

- Independent reference canvas supporting local images, drag-and-drop, and paste.
- Arrange freely, scale, adjust opacity, and keep on top; the layout is saved automatically.

### Asset Library

- Local-first reference asset library with multi-level categories, tags, favorites, and ratings.
- Supports search, filtering, sorting, grid / waterfall / large preview, and batch operations.

## Supported Languages

简体中文、繁體中文、English、日本語、Русский、한국어、Español、Português、Tiếng Việt.

The installer automatically detects the system language and selects the appropriate interface language.

## Installation and Usage

1. Run the installer `ArtKit-Setup-1.0.0.exe`.
2. Follow the wizard to choose the features to install and the installation location.
3. Launch ArtKit and open the desired feature under "My Tools".

System requirements: Windows 10 (1809 or later) or Windows 11; Windows 10 may require WebView2 Runtime (usually included with Windows 11).

## Data & Privacy

- ArtKit is a local desktop application; color picking history, palettes, reference images, and the asset library are stored locally.
- It does not upload screen content or drawing files.
- Reference image search requires an internet connection; API keys for third-party sources are stored only locally.
- Screen color picking reads the final pixels displayed on screen, not the internal layer colors of a drawing app; exclusive fullscreen, DRM-protected content, or HDR / wide-gamut displays may cause deviations.

## Notes

- This software is not yet code-signed; Windows SmartScreen may show "Unknown publisher". After confirming the source, you can choose "Run anyway".
- Color sync requires the corresponding drawing app to be running; support varies by app version. If it fails, use copying the HEX value instead.
- Copyrights and licenses of reference images belong to their original authors and source platforms; please confirm the scope of authorization before use.

## Feedback & Contact

- Email: lianjingup@outlook.com
- QQ group: 1134997677
- Issue feedback: [GitHub Issues](https://github.com/4647luo/ArtKit/issues)
- Afdian: https://ifdian.net/a/ArtKit (donate to support this project)
- Ko-fi: https://ko-fi.com/artkit100 (donate to support this project)

If ArtKit is helpful to you, feel free to support the project inside the app.

## Development & Build

Requirements: Rust stable (MSVC), Node.js 20+, Visual Studio 2022 Build Tools, WebView2 Runtime.

```powershell
npm install
npm run build:release
```

For more technical documentation, see [`docs/`](../).
