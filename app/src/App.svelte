<script lang="ts">
  import LaunchIntro from './lib/intro/LaunchIntro.svelte';
  import type { Launch } from './lib/launch/launch';
  import Workbench from './lib/workbench/Workbench.svelte';

  interface Props {
    launch: Launch;
    ready: () => Promise<void>;
  }

  let { launch, ready }: Props = $props();
  let launching = $state(true);
</script>

<Workbench />
{#if launching}
  <LaunchIntro {launch} {ready} version={__APP_VERSION__} ondone={() => (launching = false)} />
{/if}
