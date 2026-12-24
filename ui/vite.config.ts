import { fileURLToPath, URL } from 'node:url'

import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import ui from '@nuxt/ui/vite'
import vueDevTools from 'vite-plugin-vue-devtools'

// https://vite.dev/config/
export default defineConfig({
  plugins: [
    vue(),
    ui({ router: false })
  ],
  server: {
    proxy: {
      '/api/chat': 'http://127.0.0.1:3001',
      '/api/health': 'http://127.0.0.1:3001',
      '/api': 'http://127.0.0.1:4174',
    },
  },
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
})
