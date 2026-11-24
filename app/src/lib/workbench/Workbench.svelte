<script lang="ts">
  import Conversation from './Conversation.svelte';
  import Panel from './Panel.svelte';
  import Sidebar from './Sidebar.svelte';
  import TitleBar from './TitleBar.svelte';
</script>

<div class="grid h-screen grid-rows-[auto_minmax(0,1fr)]">
  <TitleBar />
  <div class="grid min-h-0 grid-cols-[var(--app-sidebar)_minmax(0,1fr)_var(--app-panel)]">
    <Sidebar />
    <Conversation />
    <Panel />
  </div>
</div>
