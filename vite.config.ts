import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// Tauri 需要固定端口与固定 HMR 端口，避免开发时窗口空白
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**'] },
  },
  build: {
    target: 'chrome110',
    sourcemap: false,
  },
})
