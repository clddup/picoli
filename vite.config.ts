import { resolve } from 'node:path';
import { writeStaticRoutes } from './scripts/static-routes.mjs';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import type { Plugin } from 'vite';
import vue from '@vitejs/plugin-vue';
import { pageCatalog } from './src/page-catalog.ts';

const root = fileURLToPath(new URL('.', import.meta.url));

function staticRouteEntries(): Plugin {
  let output = '';
  return {
    name: 'picoli-static-route-entries',
    apply: 'build',
    configResolved(config) {
      output = resolve(config.root, config.build.outDir);
    },
    async closeBundle() {
      await writeStaticRoutes(output, pageCatalog);
    },
  };
}

function productionPolicy(): Plugin {
  return {
    name: 'picoli-production-policy',
    apply: 'build',
    transformIndexHtml: () => [
      {
        tag: 'meta',
        attrs: {
          'http-equiv': 'Content-Security-Policy',
          content:
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; worker-src 'self'; object-src 'none'; base-uri 'self'; form-action 'none'",
        },
        injectTo: 'head-prepend',
      },
    ],
  };
}

export default defineConfig(({ command, isPreview }) => ({
  base: process.env.SITE_BASE || (command === 'serve' && !isPreview ? '/' : '/picoli/'),
  plugins: [vue(), productionPolicy(), staticRouteEntries()],
  resolve: {
    alias: {
      '@': resolve(root, 'src'),
      '@engine': resolve(root, 'lib'),
    },
  },
  css: {
    preprocessorOptions: {
      scss: { additionalData: '@use "@/styles/tokens" as ui;\n' },
    },
  },
  build: {
    target: 'es2022',
    assetsInlineLimit: 0,
    sourcemap: false,
  },
  worker: { format: 'es' },
  server: { port: 5173, strictPort: true },
  preview: { port: 4174, strictPort: true },
}));
