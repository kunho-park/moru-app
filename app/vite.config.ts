import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vite';
import pkg from './package.json' with { type: 'json' };

export default defineConfig({
  plugins: [tailwindcss(), svelte()],
  define: { __APP_VERSION__: JSON.stringify(pkg.version) },
  // the shared tokens and their font sit outside app/, in ../design
  server: { fs: { allow: ['.', '../design'] } },
  clearScreen: false,
  build: { target: 'es2023' },
});
