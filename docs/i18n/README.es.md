<p align="center">
  <a href="../../README.md">简体中文</a> · <a href="./README.zh-TW.md">繁體中文</a> · <a href="./README.en.md">English</a> · <a href="./README.ja.md">日本語</a> · <a href="./README.ru.md">Русский</a> · <a href="./README.ko.md">한국어</a> · <b>Español</b> · <a href="./README.pt.md">Português</a> · <a href="./README.vi.md">Tiếng Việt</a>
</p>

# ArtKit

**ArtKit (铜锣烧工具箱)** es una caja de herramientas de dibujo para escritorio de Windows, pensada para ilustradores, autores de cómic y aficionados al dibujo digital.

Reúne en una sola aplicación la selección de color, el ajuste de color, la búsqueda de referencias y la gestión de recursos que suelen usarse al dibujar, y reduce la necesidad de cambiar constantemente entre programas. Las funciones se instalan según se necesiten y pueden activarse, desactivarse o desinstalarse en cualquier momento.

## Funciones principales

| Función | Qué hace |
| --- | --- |
| **Selector de color** | Lupa para tomar color de la pantalla, espacio de trabajo profesional para ajustar color, paletas e historial, favoritos y herramientas de armonías y contraste de color |
| **Buscador de referencias** | Búsqueda en línea de imágenes de referencia de varias fuentes, con filtro por fuente, vista previa detallada, favoritos con un clic o envío al lienzo / biblioteca de recursos |
| **Lienzo de referencias** | Coloca varias referencias en un lienzo independiente, arrastra y escala libremente, ajusta la opacidad, mantén siempre visible y guarda automáticamente |
| **Biblioteca de recursos** | Gestión local de recursos de referencia con categorías, etiquetas, favoritos, búsqueda y orden, organización por lotes y vista previa ampliada |

### Selector de color

- Toma de color de pantalla: abre la lupa con un atajo y toma el color de los píxeles realmente mostrados; admite varios monitores y DPI alto.
- Espacio de trabajo de color: rueda cromática, barra de tono, deslizador de brillo, RGB / HSL / HSV / CMYK y más, con paletas, degradados, historial, favoritos y deshacer/rehacer.
- Sincronización de color: intercambia color con Photoshop, Clip Studio Paint, 优动漫 PAINT, SAI2, Krita, 画世界 Pro y otros programas; también puedes hacer que el panel de color aparezca automáticamente al abrir tu programa de dibujo.
- Otros: copia rápida de HEX / RGB, atajos globales personalizables, marcadores de color e integración con complementos.

El nivel de soporte de sincronización varía según el programa y la versión. Si no se puede escribir directamente, se recurre a copiar el valor HEX o a conservar el color original.

### Buscador de referencias

- Busca referencias de varias fuentes en una sola ventana; los resultados se muestran como tarjetas en cascada y se filtran por proporción, tamaño, color, etc.
- El detalle de la imagen muestra el original, el autor, la fuente y la licencia, y permite añadir a favoritos, descargar o enviar al lienzo de referencias / biblioteca de recursos.

### Lienzo de referencias

- Lienzo independiente para imágenes de referencia: admite imágenes locales, arrastrar y soltar, y pegar.
- Colocación libre, escala, opacidad y siempre visible; el diseño se guarda automáticamente.

### Biblioteca de recursos

- Biblioteca local de referencias con categorías multinivel, etiquetas, favoritos y valoraciones.
- Búsqueda, filtros, orden, vista de cuadrícula / cascada / imagen ampliada y operaciones por lotes.

## Idiomas compatibles

简体中文、繁體中文、English、日本語、Русский、한국어、Español、Português、Tiếng Việt.

El instalador detecta automáticamente el idioma del sistema y elige el idioma de interfaz adecuado.

## Instalación y uso

1. Ejecuta el instalador `ArtKit-Setup-1.0.0.exe`.
2. Sigue el asistente para elegir las funciones y la ubicación de instalación.
3. Inicia ArtKit y abre la función correspondiente desde «Mis herramientas».

Requisitos: Windows 10 (1809 o posterior) o Windows 11; en Windows 10 puede ser necesario instalar WebView2 Runtime (Windows 11 suele incluirlo).

## Datos y privacidad

- ArtKit es una aplicación de escritorio local; el historial de colores, las paletas, las referencias y la biblioteca de recursos se guardan en este equipo.
- No se sube el contenido de la pantalla ni los archivos de dibujo.
- La búsqueda de referencias requiere conexión a internet; las API Key de fuentes externas solo se guardan localmente.
- La toma de color lee los píxeles finales mostrados en pantalla, no los colores de las capas dentro del programa de dibujo; la pantalla completa exclusiva, el contenido protegido con DRM o las pantallas HDR / de gama amplia pueden causar desviaciones.

## Notas

- El software aún no está firmado; Windows SmartScreen puede mostrar «Editor desconocido». Tras confirmar el origen, elige «Ejecutar de todas formas».
- La sincronización de color requiere que el programa de dibujo correspondiente esté abierto; el soporte varía según la versión. Si falla, usa la copia del valor HEX.
- Los derechos de autor y licencias de las referencias pertenecen a sus autores y plataformas de origen; comprueba el alcance de la licencia antes de usarlas.

## Comentarios y contacto

- Correo: lianjingup@outlook.com
- Grupo QQ: 1134997677
- Informar de problemas: [GitHub Issues](https://github.com/4647luo/ArtKit/issues)
- Afdian: https://ifdian.net/a/ArtKit (donación para apoyar el proyecto)
- Ko-fi: https://ko-fi.com/artkit100 (donación para apoyar el proyecto)

Si ArtKit te resulta útil, considera apoyar el proyecto desde la propia aplicación.

## Desarrollo y compilación

Requisitos: Rust stable (MSVC), Node.js 20+, Visual Studio 2022 Build Tools, WebView2 Runtime.

```powershell
npm install
npm run build:release
```

Más documentación técnica en [`docs/`](../).
