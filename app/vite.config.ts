import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vite';
import pkg from './package.json' with { type: 'json' };

const bridge = process.env.MORU_DEV_BRIDGE;
if (bridge) {
  const upstream = new URL(bridge);
  if (!['http:', 'ws:'].includes(upstream.protocol) || upstream.hostname !== '127.0.0.1' ||
      upstream.username || upstream.password || upstream.pathname !== '/' || upstream.search || upstream.hash) {
    throw new Error('MORU_DEV_BRIDGE must be a loopback origin, e.g. http://127.0.0.1:5191');
  }
}

export default defineConfig({
  plugins: [tailwindcss(), svelte()],
  define: {
    __APP_VERSION__: JSON.stringify(pkg.version),
    __MORU_DEV_BRIDGE__: JSON.stringify(Boolean(bridge)),
  },
  // the shared tokens and their font sit outside app/, in ../design
  server: {
    fs: { allow: ['.', '../design'] },
    proxy: bridge ? { '/_moru/ipc': { target: bridge, ws: true } } : undefined,
  },
  clearScreen: false,
  build: { target: 'es2023' },
});
