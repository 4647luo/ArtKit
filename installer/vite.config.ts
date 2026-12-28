import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// Installer UI: separate Vite root so the setup app stays independent from the main app bundle.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: { port: 1421, strictPort: true, host: "127.0.0.1" },
  build: { target: "chrome110", outDir: "dist", emptyOutDir: true },
});