import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import { fileURLToPath, URL } from 'node:url'
import { monacoChrome87CompatPlugin, monacoChrome87EsbuildPlugin } from './monacoCompat.mjs'

/**
 * Vite 开发与构建配置。
 *
 * 后端路由约定：
 *   /api/*   ← 管理后台接口
 *   /mock/*  ← Mock 引擎
 * 开发模式通过代理转发至后端 8000 端口，避免跨域与端口切换；
 * 前端 SPA 路由（/login、/projects、/users、/audit、/help 等）直接命中 index.html。
 */
export default defineConfig({
  plugins: [monacoChrome87CompatPlugin(), vue()],
  optimizeDeps: {
    esbuildOptions: {
      plugins: [monacoChrome87EsbuildPlugin()],
    },
  },
  esbuild: {
    legalComments: 'none',
    drop: ['debugger'],
  },
  build: {
    target: "es2020",
    cssTarget: 'chrome87',
    // 关闭 CSS 代码分片：所有 CSS 合并到单个文件，避免低版本浏览器
    // 动态加载 chunk CSS 时报 "Unable to preload css" 错误
    cssCodeSplit: false,
    rollupOptions: {
      output: {
        manualChunks(id) {
          const nm = id.lastIndexOf('/node_modules/')
          if (nm < 0) return undefined
          const pkg = id.slice(nm + '/node_modules/'.length)
          if (pkg.startsWith('element-plus/') || pkg.startsWith('@element-plus/')) {
            return 'vendor-ep'
          }
          if (
            pkg.startsWith('vue/')
            || pkg.startsWith('@vue/')
            || pkg.startsWith('vue-router/')
            || pkg.startsWith('pinia/')
            || pkg.startsWith('vue-i18n/')
            || pkg.startsWith('@intlify/')
            || pkg.startsWith('axios/')
          ) {
            return 'vendor-vue'
          }
          if (pkg.startsWith('highlight.js/') || pkg.startsWith('marked/')) {
            return 'vendor-rich'
          }
          return undefined
        },
      },
    },
  },
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  server: {
    host: '0.0.0.0',
    port: 5173,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:8000',
        changeOrigin: true,
        timeout: 660_000,
        proxyTimeout: 660_000,
      },
      '/mock': {
        target: 'http://127.0.0.1:8000',
        changeOrigin: true,
        ws: true,
      },
      '/llms.txt': {
        target: 'http://127.0.0.1:8000',
        changeOrigin: true,
      },
      '/llms-full.txt': {
        target: 'http://127.0.0.1:8000',
        changeOrigin: true,
      },
      '/llms': {
        target: 'http://127.0.0.1:8000',
        changeOrigin: true,
      },
    },
  },
})
