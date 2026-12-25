import './app.css';
import { mount } from 'svelte';
import App from './App.svelte';
import { openLaunch } from './lib/launch/launch';
import { shellReady } from './lib/launch/ready';
import { webStorageLaunchStore } from './lib/launch/store';
import { createDesktopClient } from './lib/workbench/ipc';
import { WorkbenchState } from './lib/workbench/state.svelte';

const target = document.getElementById('app');
if (!target) throw new Error('#app missing from index.html');

const params = new URLSearchParams(location.search);
if (import.meta.env.DEV && (params.has('gallery') || params.has('sample'))) {
  const { default: DevGallery } = await import('./lib/workbench/DevGallery.svelte');
  mount(DevGallery, { target });
} else {
  const workbench = new WorkbenchState(createDesktopClient());
  const launch = await openLaunch({
    store: { ...webStorageLaunchStore(localStorage), writeIntroSeen: async () => workbench.saw('intro') },
    reduced: matchMedia('(prefers-reduced-motion: reduce)').matches,
    clock: performance,
  });
  const connected = workbench.initialize();

  // `?ready=<ms>` (dev only) stands in for a slow core so the hold-on-logo path can be tried in a browser.
  const hold = import.meta.env.DEV ? Number(params.get('ready')) || 0 : 0;
  const ready = () =>
    Promise.all([
      connected,
      shellReady(document.fonts, (callback) => requestAnimationFrame(callback)),
      new Promise<void>((resolve) => setTimeout(resolve, hold)),
    ]).then(() => {});

  mount(App, { target, props: { launch, ready, workbench } });
}
