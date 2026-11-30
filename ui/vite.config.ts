/// <reference types="vitest/config" />
import path from 'node:path'
import { defineConfig, type ProxyOptions } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { viteSingleFile } from 'vite-plugin-singlefile'

/*
 * `npm run dev` serves the app on mock data (MSW). With GRAPHIT_MCP__PORT set it proxies the
 * API to that daemon instead, e.g. `GRAPHIT_MCP__PORT=8100 make ui-dev`.
 * The daemon accepts only same-origin UI requests, so the proxy presents the daemon's origin.
 */
const daemonPort = process.env.GRAPHIT_MCP__PORT
const daemon = daemonPort ? `http://127.0.0.1:${daemonPort}` : undefined

function toDaemon(target: string): ProxyOptions {
  return {
    target,
    changeOrigin: true,
    timeout: 0,
    configure: (proxy) => {
      proxy.on('proxyReq', (request) => {
        if (request.getHeader('origin')) request.setHeader('origin', target)
        request.setHeader('sec-fetch-site', 'same-origin')
      })
    },
  }
}

export default defineConfig({
  plugins: [react(), tailwindcss(), viteSingleFile({ useRecommendedBuildConfig: true, removeViteModuleLoader: true })],
  define: {
    // Dev only: whether the mock API stands in for the daemon. Production never loads it.
    __USE_MOCKS__: JSON.stringify(!daemon),
  },
  resolve: {
    alias: { '@': path.resolve(__dirname, './src') },
  },
  server: {
    port: 5173,
    strictPort: true,
    proxy: daemon ? { '/api': toDaemon(daemon), '/auth': toDaemon(daemon) } : undefined,
  },
  build: {
    outDir: 'dist',
    // One HTML file embedded in the Rust binary; fonts and icons are inlined too.
    assetsInlineLimit: 100_000_000,
    chunkSizeWarningLimit: 2_000,
  },
  test: {
    environment: 'jsdom',
    globals: true,
    setupFiles: ['./src/test/setup.ts'],
    css: false,
  },
})
