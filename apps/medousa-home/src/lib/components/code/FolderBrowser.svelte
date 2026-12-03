<script lang="ts">
  /** Choose a folder on the workshop's own disk when it isn't this machine's. */
  import { Folder, X } from "@lucide/svelte";
  import { onMount } from "svelte";
  import { browseWorkshop } from "$lib/daemon/folders";
  import type { FolderBrowseResponse } from "$lib/types/generated/daemon_api";

  interface Props {
    onChoose: (path: string) => void;
    onClose: () => void;
  }

  let { onChoose, onClose }: Props = $props();
  let page = $state<FolderBrowseResponse | null>(null);
  let path = $state("");
  let error = $state<string | null>(null);
  let request = 0;

  async function go(next?: string) {
    const current = ++request;
    error = null;
    try {
      const result = await browseWorkshop(next);
      if (current !== request) return;
      page = result;
      path = result.path;
    } catch (cause) {
      if (current === request) error = cause instanceof Error ? cause.message : String(cause);
    }
  }

  let input = $state<HTMLInputElement>();

  onMount(() => {
    input?.focus();
    void go();
  });

  const folders = $derived(page?.entries.filter((entry) => entry.kind === "directory") ?? []);
</script>

<svelte:window onkeydown={(event) => { if (event.key === "Escape") onClose(); }} />

<div class="fixed inset-0 z-[125] flex items-center justify-center p-4">
  <button type="button" class="absolute inset-0 bg-black/45" aria-label="Close folder picker" onclick={onClose}></button>
  <div class="relative flex max-h-[75vh] w-full max-w-lg flex-col overflow-hidden rounded-lg border border-surface-500/50 bg-surface-900 shadow-2xl" role="dialog" aria-modal="true" aria-label="Open a folder on the workshop">
    <header class="flex items-center justify-between border-b border-surface-500/30 px-3 py-2">
      <p class="text-xs font-medium text-surface-100">Open a folder on the workshop</p>
      <button type="button" class="rounded p-1 text-content-quiet hover:text-surface-100" aria-label="Close" onclick={onClose}><X size={13} /></button>
    </header>
    <form class="border-b border-surface-500/30 px-3 py-2" onsubmit={(event) => { event.preventDefault(); void go(path); }}>
      <input bind:this={input} class="w-full rounded border border-surface-500/40 bg-transparent px-2 py-1 font-mono text-xs text-surface-100 outline-none" aria-label="Folder path" spellcheck="false" bind:value={path} />
    </form>
    <div class="min-h-40 flex-1 overflow-y-auto py-1">
      {#if error}
        <p class="px-3 py-2 text-xs text-content-error" role="alert">{error}</p>
      {/if}
      {#if page?.parent}
        <button type="button" class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-content-secondary hover:bg-surface-800" onclick={() => void go(page!.parent!)}><Folder size={13} /> Up one level</button>
      {/if}
      {#each folders as entry (entry.path)}
        <button type="button" class="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-content-secondary hover:bg-surface-800" onclick={() => void go(entry.path)}><Folder size={13} class="shrink-0" /><span class="truncate">{entry.name}</span></button>
      {/each}
      {#if page?.truncated}
        <p class="px-3 py-2 text-chrome-xs text-content-quiet">Some folders aren't listed. Type a path to reach them.</p>
      {/if}
    </div>
    <footer class="flex justify-end gap-2 border-t border-surface-500/30 px-3 py-2">
      <button type="button" class="rounded px-2 py-1 text-chrome-sm text-content-secondary hover:bg-surface-800" onclick={onClose}>Cancel</button>
      <button type="button" class="rounded bg-primary-500/80 px-2 py-1 text-chrome-sm font-medium text-white disabled:opacity-50" disabled={!page} onclick={() => onChoose(path)}>Open folder</button>
    </footer>
  </div>
</div>
