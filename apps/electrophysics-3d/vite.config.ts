import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

export default defineConfig({
  plugins: [react()],
  assetsInclude: ['**/*.wasm'],
  server: {
    port: 3001,
    fs: { allow: [repoRoot] },
    headers: {
      'Cross-Origin-Opener-Policy': 'same-origin',
      'Cross-Origin-Embedder-Policy': 'require-corp',
    },
  },
  preview: {
    headers: {
      'Cross-Origin-Opener-Policy': 'same-origin',
      'Cross-Origin-Embedder-Policy': 'require-corp',
    },
  },
  resolve: {
    alias: {
      '@reflib': path.join(repoRoot, 'data', 'reference-library'),
      '@physics': path.join(repoRoot, 'packages', 'physics-engine', 'src'),
      '@quantum': path.join(repoRoot, 'packages', 'quantum-engine', 'src'),
      '@chip': path.join(repoRoot, 'packages', 'chip-engine', 'src'),
    },
  },
  worker: { format: 'es' },
  build: {
    target: 'esnext',
    chunkSizeWarningLimit: 850,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes('node_modules/three')) return 'vendor-three';
          if (id.includes('node_modules/react') || id.includes('node_modules/scheduler')) return 'vendor-react';
          if (id.includes('packages/physics-engine')) return 'engine-physics';
          if (id.includes('packages/quantum-engine')) return 'engine-quantum';
          if (id.includes('packages/chip-engine')) return 'engine-chip';
          if (id.includes('data/reference-library')) return 'data-reflib';
          return undefined;
        },
      },
    },
  },
});
