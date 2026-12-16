import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  // src-tauri/tauri.conf.json opens this port in development.
  server: { port: 5199, strictPort: true, watch: { ignored: ['**/src-tauri/**'] } },
  // Edge WebView2 on Windows, WebKitGTK on Linux.
  build: {
    target: ['chrome120', 'safari17'],
    rollupOptions: { input: ['index.html', 'sign.html'] },
  },
});
