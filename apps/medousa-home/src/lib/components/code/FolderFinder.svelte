<script lang="ts">
  /** Quick Open and Find in files across every open folder. */
  import { FileCode2, Search } from "@lucide/svelte";
  import { onMount } from "svelte";
  import { searchFolder } from "$lib/daemon/folders";
  import { folderEditor } from "$lib/stores/folderEditor.svelte";
  import type { FolderSearchMatch } from "$lib/types/generated/daemon_api";
  import { fuzzyMatchPaths } from "$lib/utils/pathFuzzyMatch";

  interface Props {
    mode: "files" | "text";
    onClose: () => void;
  }

  type Hit = { folderId: string; label: string; path: string; match: FolderSearchMatch | null };

  let { mode, onClose }: Props = $props();
  let input = $state<HTMLInputElement | null>(null);
  let query = $state("");
  let fileQuery = $state("");
  let glob = $state("");
  let matchCase = $state(false);
  let regex = $state(false);
  let index = $state(0);
  let found = $state.raw<Hit[]>([]);
  let searched = $state<string | null>(null);
  let searching = $state(false);
  let truncated = $state(false);
  let error = $state<string | null>(null);
  let request = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  onMount(() => {
    input?.focus();
    if (mode === "files") void folderEditor.loadIndexes();
    return () => {
      request += 1;
      clearTimeout(timer);
    };
  });

  const paths = $derived(
    mode === "files"
      ? folderEditor.open.flatMap((root) =>
          (folderEditor.indexes[root.id]?.paths ?? []).map((path) => ({
            folderId: root.id,
            label: root.label,
            path,
            match: null,
          })),
        )
      : [],
  );
  const hits = $derived<Hit[]>(mode === "files" ? fuzzyMatchPaths(paths, fileQuery) : found);
  const loading = $derived(
    mode === "files" && folderEditor.open.some((root) => !folderEditor.indexes[root.id]),
  );
  const capped = $derived(
    folderEditor.open.filter((root) => folderEditor.indexes[root.id]?.truncated),
  );
  /** Results only count for the exact search they answer. */
  const wanted = $derived(JSON.stringify([query, glob, matchCase, regex]));

  function changed() {
    index = 0;
    if (mode === "text") return;
    clearTimeout(timer);
    timer = setTimeout(() => (fileQuery = query), 60);
  }

  async function search() {
    if (!query) return;
    const current = ++request;
    const answering = wanted;
    const options = { glob, matchCase, regex };
    searching = true;
    error = null;
    const folders = folderEditor.open;
    const answers = await Promise.allSettled(
      folders.map((root) => searchFolder(root.id, query, options)),
    );
    if (current !== request) return;
    searching = false;
    searched = answering;
    index = 0;
    truncated = answers.some((answer) => answer.status === "fulfilled" && answer.value.truncated);
    const failed = answers.find((answer) => answer.status === "rejected");
    error = failed ? (failed.reason instanceof Error ? failed.reason.message : String(failed.reason)) : null;
    found = answers.flatMap((answer, at) => {
      const root = folders[at]!;
      return answer.status === "fulfilled"
        ? answer.value.matches.map((match) => ({ folderId: root.id, label: root.label, path: match.path, match }))
        : [];
    });
  }

  function choose(hit: Hit | undefined) {
    if (!hit) return;
    void folderEditor.openFile(hit.folderId, hit.path, hit.match?.line ?? null);
    onClose();
  }

  function enter() {
    if (mode === "files") {
      // The list may still be catching up with what was typed.
      clearTimeout(timer);
      fileQuery = query;
      choose(hits[index]);
    } else if (searched !== wanted) void search();
    else choose(hits[index]);
  }

  function onKeydown(event: KeyboardEvent) {
    if (event.key === "Escape") onClose();
    else if (event.key === "ArrowDown") index = Math.min(index + 1, Math.max(0, hits.length - 1));
    else if (event.key === "ArrowUp") index = Math.max(0, index - 1);
    else if (event.key === "Enter" && !event.isComposing) enter();
    else return;
    event.preventDefault();
    event.stopPropagation();
  }

  function visible(node: HTMLElement, selected: boolean) {
    const update = (now: boolean) => { if (now) node.scrollIntoView({ block: "nearest" }); };
    update(selected);
    return { update };
  }
</script>

<div class="fixed inset-0 z-[120] flex items-start justify-center px-4 pt-[12vh]">
  <button type="button" class="absolute inset-0 bg-black/35" aria-label="Close search" onclick={onClose}></button>
  <div class="relative w-full max-w-2xl overflow-hidden rounded-lg border border-surface-500/50 bg-surface-900 shadow-2xl" role="dialog" aria-modal="true" aria-label={mode === "files" ? "Open a file" : "Find in files"}>
    <div class="flex items-center gap-2 border-b border-surface-500/30 px-3">
      <Search size={14} class="text-content-quiet" />
      <input bind:this={input} class="min-w-0 flex-1 border-0 bg-transparent py-2.5 text-sm text-surface-100 outline-none focus:ring-0" placeholder={mode === "files" ? "File name" : "Find in files"} aria-label={mode === "files" ? "File name" : "Find in files"} spellcheck="false" bind:value={query} oninput={changed} onkeydown={onKeydown} />
      {#if mode === "text"}
        <input class="w-28 border-0 bg-transparent py-2.5 font-mono text-xs text-content-secondary outline-none focus:ring-0" placeholder="*.ts" aria-label="Only in files matching" spellcheck="false" bind:value={glob} onkeydown={onKeydown} />
        <button type="button" class="rounded px-1.5 py-0.5 text-chrome-xs {matchCase ? 'bg-surface-700 text-surface-100' : 'text-content-quiet'}" aria-pressed={matchCase} title="Match case" onclick={() => (matchCase = !matchCase)}>Aa</button>
        <button type="button" class="rounded px-1.5 py-0.5 text-chrome-xs {regex ? 'bg-surface-700 text-surface-100' : 'text-content-quiet'}" aria-pressed={regex} title="Regular expression" onclick={() => (regex = !regex)}>.*</button>
      {/if}
    </div>
    <div class="max-h-[50vh] overflow-y-auto py-1">
      {#if error}
        <p class="px-3 py-2 text-xs text-content-error" role="alert">{error}</p>
      {/if}
      {#if mode === "files"}
        {#each capped as root (root.id)}
          <p class="px-3 py-1 text-chrome-xs text-content-quiet">Showing the first {folderEditor.indexes[root.id]!.paths.length.toLocaleString()} files in {root.label}. Find in files still searches everything.</p>
        {/each}
      {/if}
      {#if searching}
        <p class="px-3 py-3 text-xs text-content-quiet">Searching…</p>
      {:else if mode === "text" && searched !== wanted}
        <p class="px-3 py-3 text-xs text-content-quiet">Press Enter to search.</p>
      {:else if hits.length === 0}
        <p class="px-3 py-3 text-xs text-content-quiet">{loading ? "Reading files…" : "Nothing found."}</p>
      {:else}
        {#each hits as hit, at (`${hit.folderId}:${hit.path}:${hit.match?.line ?? ""}`)}
          {@const previous = hits[at - 1]}
          {#if hit.match && (previous?.path !== hit.path || previous.folderId !== hit.folderId)}
            <p class="truncate px-3 pb-0.5 pt-2 font-mono text-chrome-xs text-content-quiet">{hit.label} / {hit.path}</p>
          {/if}
          <button type="button" use:visible={at === index} class="flex w-full items-center gap-2 px-3 py-1 text-left {at === index ? 'bg-surface-800 text-surface-100' : 'text-content-tertiary hover:bg-surface-900'}" onclick={() => choose(hit)}>
            {#if hit.match}
              <span class="w-10 shrink-0 text-right font-mono text-chrome-xs text-content-faint">{hit.match.line}</span>
              <span class="min-w-0 flex-1 truncate font-mono text-xs">{hit.match.preview}</span>
            {:else}
              <FileCode2 size={12} class="shrink-0 opacity-65" />
              <span class="min-w-0 flex-1 truncate text-xs">{hit.path.split("/").pop()}</span>
              <span class="min-w-0 max-w-[60%] truncate font-mono text-chrome-xs text-content-faint">{hit.label} / {hit.path}</span>
            {/if}
          </button>
        {/each}
        {#if mode === "text" && truncated}
          <p class="px-3 py-2 text-chrome-xs text-content-quiet">There may be more matches. Narrow the search to see them.</p>
        {/if}
      {/if}
    </div>
  </div>
</div>
