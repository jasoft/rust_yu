import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  build: {
    // react-data-grid 的 light-dark() 变量在 Vite 8 的 lightningcss 压缩器中
    // 可能被错误改写，使用现代 CSS 目标保留 DataGrid 的主题变量。
    cssTarget: "esnext",
  },
  server: {
    port: 11000,
    // Windows 上 Vite 默认只监听 IPv6 的 ::1，而 Tauri 的 WebView2 通过 IPv4 访问
    // devUrl 里的 localhost，结果是窗口显示“localhost 拒绝连接”。显式绑定 IPv4 回环，
    // 让 `npm run dev` 与 `npm run dev:preview` 都能被桌面窗口访问。
    host: "127.0.0.1",
    strictPort: true,
  },
  clearScreen: false,
});
