<script lang="ts">
  /** Governed projects and plain folders share the Code rail. */
  import FolderExplorer from "$lib/components/lme/explorers/FolderExplorer.svelte";
  import LmeCodeExplorer from "$lib/components/lme/explorers/LmeCodeExplorer.svelte";
  import { lmeWorkspace } from "$lib/stores/lmeWorkspace.svelte";

  let folders = $state(false);

  // Follow the Code tab in front; other tabs leave the choice alone.
  $effect(() => {
    const tab = lmeWorkspace.activeTab;
    if (tab?.kind === "code") folders = tab.resource.kind === "folders";
  });

  // New projects are set up in the Projects list.
  $effect(() => {
    if (lmeWorkspace.codeCreateRequested) folders = false;
  });
</script>

<div class="flex h-full min-h-0 flex-col">
  <div class="flex shrink-0 gap-1 px-2 py-1.5" role="group" aria-label="Code source">
    <button type="button" class="rounded px-2 py-0.5 text-xs {folders ? 'text-content-quiet hover:text-surface-100' : 'bg-surface-800 text-surface-100'}" aria-pressed={!folders} onclick={() => (folders = false)}>Projects</button>
    <button type="button" class="rounded px-2 py-0.5 text-xs {folders ? 'bg-surface-800 text-surface-100' : 'text-content-quiet hover:text-surface-100'}" aria-pressed={folders} onclick={() => (folders = true)}>Folders</button>
  </div>
  <div class="min-h-0 flex-1 overflow-hidden">
    {#if folders}<FolderExplorer />{:else}<LmeCodeExplorer />{/if}
  </div>
</div>
