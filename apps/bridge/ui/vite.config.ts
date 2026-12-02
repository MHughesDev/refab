import { defineConfig } from "vitest/config";

// The tray window is served by Tauri from `dist` (tauri.conf.json,
// build.frontendDist); `tauri dev` uses the dev server on 5173.
export default defineConfig({
  clearScreen: false,
  server: { port: 5173, strictPort: true, host: "127.0.0.1" },
  build: { outDir: "dist", target: "es2022", sourcemap: false },
  test: {
    environment: "happy-dom",
    include: ["test/**/*.test.tsx"],
  },
});
