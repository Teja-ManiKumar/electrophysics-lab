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
    chunkSizeWarningLimit: 600,
    rollupOptions: {
      output: {
        manualChunks(id) {
          const norm = id.replace(/\\/g, '/');
          if (norm.includes('node_modules/three')) return 'vendor-three';
          if (norm.includes('node_modules/react') || norm.includes('node_modules/scheduler')) return 'vendor-react';
          if (norm.includes('packages/physics-engine')) return 'engine-physics';
          if (norm.includes('packages/quantum-engine')) return 'engine-quantum';
          if (norm.includes('packages/chip-engine')) return 'engine-chip';
          if (norm.includes('data/reference-library')) return 'data-reflib';
          return undefined;
        },
      },
    },
  },
});