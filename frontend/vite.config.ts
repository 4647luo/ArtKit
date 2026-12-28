import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

const root = path.dirname(fileURLToPath(import.meta.url));

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  resolve: {
    alias: {
      "@": path.resolve(root, "src"),
      "@plugin/color-picker": path.resolve(root, "../plugins/color-picker/ui"),
      "@plugin/reference-finder": path.resolve(root, "../plugins/reference-finder/ui"),
      "@plugin/reference-board": path.resolve(root, "../plugins/reference-board/ui"),
      "@plugin/asset-library": path.resolve(root, "../plugins/asset-library/ui"),
      "@plugin/drawing-assistant": path.resolve(root, "../plugins/drawing-assistant/ui"),
      "@plugin/auto-save": path.resolve(root, "../plugins/auto-save/ui"),
      "@plugin/brush-boost": path.resolve(root, "../plugins/brush-boost/ui"),
    },
  },
  server: {
    port: 1420,
    strictPort: true,
    fs: { allow: [path.resolve(root, "..")] },
  },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
    chunkSizeWarningLimit: 1600,
  },
});