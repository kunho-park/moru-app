<script lang="ts">
  import type { SVGAttributes } from 'svelte/elements';

  let props: SVGAttributes<SVGSVGElement> = $props();
</script>

<svg viewBox="0 0 32 24" aria-hidden="true" {...props}>
  <path
    fill="currentColor"
    d="M0 0H32V5.4L29.4 8.4H21.2C21.2 11.6 22.4 14.6 25.4 16.6H26.2V24H5.8V16.6H6.6C9.6 14.6 10.8 11.6 10.8 8.4H2.6L0 5.4Z"
  />
</svg>
