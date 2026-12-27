/// <reference types="vitest/config" />
import { fileURLToPath, URL } from 'node:url';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

// While developing in a browser, the headless `noir-devserver` (port 5174) plays the
// part of the desktop shell: same commands, same events.
const devServer = process.env.NOIR_DEV_API ?? 'http://127.0.0.1:5174';

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
  },
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      '/api': devServer,
      '/events': devServer,
      '/art': devServer,
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: ['es2022', 'safari15'],
    sourcemap: false,
    chunkSizeWarningLimit: 900,
  },
  test: {
    environment: 'node',
    // the style sheets are read as text by tests/unit/theme*.test.ts (they check the themes against them)
    css: { include: [/.+/] },
    include: ['tests/unit/**/*.test.{ts,tsx}'],
  },
});
