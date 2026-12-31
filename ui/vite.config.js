import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// Port tetap 5173 + strictPort: tauri.conf.json devUrl menunjuk ke sini.
// host 127.0.0.1 (bukan localhost) agar cocok persis dengan devUrl.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
  },
});
