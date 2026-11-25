<script lang="ts">
  import LaunchIntro from './lib/intro/LaunchIntro.svelte';
  import type { Launch } from './lib/launch/launch';
  import Workbench from './lib/workbench/Workbench.svelte';
  import type { WorkbenchState } from './lib/workbench/state.svelte';

  interface Props {
    launch: Launch;
    ready: () => Promise<void>;
    workbench: WorkbenchState;
  }

  let { launch, ready, workbench }: Props = $props();
  let launching = $state(true);
  $effect(() => { document.documentElement.lang = workbench.locale; });
</script>

<div inert={launching}>
  <Workbench wb={workbench} interactive={!launching} />
</div>
{#if launching}
  <LaunchIntro {launch} {ready} version={workbench.version || __APP_VERSION__} ondone={() => (launching = false)} />
{/if}
