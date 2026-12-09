<script lang="ts">
  /** Edit files in plain folders. Saves land on the workshop's disk. */
  import { FilePlus2, FolderOpen, Search, X } from "@lucide/svelte";
  import { onMount, tick, untrack } from "svelte";
  import { resolveCodeEditorLanguage } from "$lib/code/codeEditorLanguageRegistry";
  import { folderPicker, openFolderPicker } from "$lib/code/openFolderPicker.svelte";
  import { eventMatchesCommandChord } from "$lib/commands/commandBindings";
  import { codeCommandIdFromEvent } from "$lib/commands/codeCommands";
  import CodeBreadcrumbs from "$lib/components/code/CodeBreadcrumbs.svelte";
  import CodeMirrorHost from "$lib/components/code/CodeMirrorHost.svelte";
  import FolderBrowser from "$lib/components/code/FolderBrowser.svelte";
  import FolderFinder from "$lib/components/code/FolderFinder.svelte";
  import DiffStack from "$lib/components/diff/DiffStack.svelte";
  import CodeFileIcon from "$lib/components/lme/explorers/CodeFileIcon.svelte";
  import { buildTextDiff } from "$lib/diff/buildTextDiff";
  import { editorText } from "$lib/code/folderText";
  import {
    folderEditor,
    folderFileName,
    type FolderAutosave,
    type FolderFile,
  } from "$lib/stores/folderEditor.svelte";

  interface Props {
    interactive?: boolean;
  }

  let { interactive = true }: Props = $props();
  let editor = $state<CodeMirrorHost>();
  let finder = $state<"files" | "text" | null>(null);
  let comparing = $state(false);
  let cursor = $state({ line: 1, column: 1 });
  let destination = $state({ folderId: "", path: "", error: "", busy: false });

  const file = $derived(folderEditor.active);
  const root = $derived(folderEditor.open.find((entry) => entry.id === file?.folderId) ?? null);
  const language = $derived(
    resolveCodeEditorLanguage(file?.path.includes(".") ? file.path.split(".").pop() : null),
  );
  const untitled = $derived(folderEditor.files.find((entry) => entry.id === folderEditor.saveAs) ?? null);
  const ENDINGS = { none: "", lf: "LF", crlf: "CRLF", cr: "CR", mixed: "Mixed endings" };

  onMount(() => {
    void folderEditor.refresh();
    const detach = folderEditor.attach();
    const onCommand = (event: Event) => {
      if (interactive) run(codeCommandIdFromEvent(event));
    };
    window.addEventListener("medousa-code-command", onCommand);
    return () => {
      window.removeEventListener("medousa-code-command", onCommand);
      detach();
    };
  });

  $effect(() => {
    const mounted = editor;
    if (!mounted || !interactive) return;
    const flush = () => mounted.flushChanges();
    folderEditor.flushEditor = flush;
    return () => {
      if (folderEditor.flushEditor === flush) folderEditor.flushEditor = null;
    };
  });

  // A match opened in the file already on screen has no new editor to start there.
  $effect(() => {
    if (!editor || !file?.line) return;
    editor.revealLine(file.line);
    file.line = null;
  });

  $effect(() => {
    void file?.id;
    void file?.changed;
    comparing = false;
  });

  $effect(() => {
    if (!untitled) return;
    destination = untrack(() => ({
      folderId: folderEditor.open[0]?.id ?? "",
      path: untitled.path,
      error: "",
      busy: false,
    }));
  });

  /** Bound to the file now, so late keystrokes can't land in the next one. */
  function report(id: number) {
    return (draft: string) => folderEditor.edit(id, draft);
  }

  function close(target: FolderFile) {
    if (folderEditor.active === target) folderEditor.flushEditor?.();
    if (folderEditor.dirty(target) && !window.confirm(`Discard unsaved changes to ${folderFileName(target)}?`)) return;
    folderEditor.close(target);
  }

  /** `autofocus` does nothing while the editor has focus. */
  function takeFocus(node: HTMLInputElement | HTMLButtonElement) {
    node.focus();
    void tick().then(() => { if (node instanceof HTMLInputElement) node.select(); });
  }

  async function placeUntitled() {
    if (!untitled || destination.busy || !destination.folderId || !destination.path.trim()) return;
    destination.busy = true;
    destination.error = "";
    try {
      await folderEditor.saveUntitled(untitled, destination.folderId, destination.path.trim());
    } catch (cause) {
      destination.error = cause instanceof Error ? cause.message : String(cause);
      destination.busy = false;
    }
  }

  function run(command: string | null): boolean {
    if (command === "workbench.action.quickOpen") finder = "files";
    else if (command === "workbench.action.findInFiles") finder = "text";
    else if (command === "workbench.action.files.saveAll") void folderEditor.saveAll();
    else if (command === "workbench.action.files.newFile") folderEditor.newFile();
    else return false;
    return true;
  }

  function onKeydown(event: KeyboardEvent) {
    if (!interactive || event.defaultPrevented || untitled) return;
    const command = [
      "workbench.action.quickOpen",
      "workbench.action.findInFiles",
      "workbench.action.files.saveAll",
    ].find((id) => eventMatchesCommandChord(event, id));
    if (command) run(command);
    else if ((event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "s") {
      if (file) void folderEditor.save(file);
    } else if (event.key === "Escape" && comparing) comparing = false;
    else return;
    event.preventDefault();
  }
</script>

<svelte:window
  onkeydown={onKeydown}
  onblur={() => { if (interactive) folderEditor.leave(); }}
/>

<div class="flex h-full min-h-0 min-w-0 flex-col" data-debug-label="folder-editor" onfocusout={(event) => { if (interactive && !event.currentTarget.contains(event.relatedTarget as Node | null)) folderEditor.leave(); }}>
  {#if folderEditor.files.length}
    <div class="flex shrink-0 items-center overflow-x-auto border-b border-surface-500/30" role="tablist" aria-label="Open files">
      {#each folderEditor.files as tab (tab.id)}
        <div class="group flex shrink-0 items-center border-r border-surface-500/20 {tab.id === file?.id ? 'bg-surface-800/70 text-surface-50' : 'text-content-quiet'}">
          <button type="button" role="tab" aria-selected={tab.id === file?.id} class="flex items-center gap-1.5 py-1.5 pl-3 pr-1 text-xs" title={tab.path} onclick={() => folderEditor.activate(tab)} onauxclick={(event) => { if (event.button === 1) close(tab); }}>
            <CodeFileIcon path={tab.path} size={13} />
            {folderFileName(tab)}
            {#if folderEditor.dirty(tab)}<span class="text-content-link" aria-label="Unsaved">●</span>{/if}
          </button>
          <button type="button" class="mr-1 rounded p-0.5 opacity-60 hover:opacity-100" aria-label={`Close ${folderFileName(tab)}`} onclick={() => close(tab)}><X size={12} /></button>
        </div>
      {/each}
    </div>
  {/if}

  {#if file}
    <div class="flex shrink-0 items-center gap-2 px-3 py-1">
      {#if root}<span class="shrink-0 text-chrome-sm text-content-quiet" title={root.path}>{root.label} /</span>{/if}
      <CodeBreadcrumbs path={file.path} onPathSegment={(path, isFile) => { if (file.folderId && !isFile) void folderEditor.expand(file.folderId, path); }} />
      <button type="button" class="rounded px-2 py-0.5 text-chrome-sm text-content-secondary hover:bg-surface-800 disabled:opacity-40" disabled={file.folderId !== null && (!folderEditor.canSave(file) || !folderEditor.dirty(file))} onclick={() => void folderEditor.save(file)}>{file.saving ? "Saving…" : file.folderId ? "Save" : "Save As…"}</button>
    </div>
    {#if file.changed}
      <div class="flex shrink-0 flex-wrap items-center gap-2 border-y border-amber-500/35 bg-amber-950/25 px-3 py-1 text-xs text-amber-100" role="alert">
        <span class="flex-1">{file.changed === "removed" ? "Deleted on disk." : "Changed on disk."}</span>
        {#if file.changed === "removed"}
          <button type="button" class="rounded px-2 py-0.5 hover:bg-amber-500/20" onclick={() => close(file)}>Close</button>
        {:else}
          <button type="button" class="rounded px-2 py-0.5 hover:bg-amber-500/20" onclick={() => folderEditor.reload(file)}>Reload</button>
          <button type="button" class="rounded px-2 py-0.5 hover:bg-amber-500/20" onclick={() => (comparing = !comparing)}>{comparing ? "Back to editing" : "Compare"}</button>
        {/if}
        <button type="button" class="rounded px-2 py-0.5 hover:bg-amber-500/20" title="Your text stays unsaved until you save it" onclick={() => folderEditor.keepMine(file)}>Keep mine</button>
      </div>
    {/if}
    {#if file.error}
      <p class="shrink-0 px-3 py-1 text-xs text-content-error" role="alert">{file.error}</p>
    {/if}
    <div class="min-h-0 flex-1 overflow-hidden">
      {#if comparing && file.changed && file.changed !== "removed"}
        <div class="h-full overflow-auto px-3 py-2">
          <DiffStack files={[{ path: file.path, status: "changed", hunks: buildTextDiff(editorText(file.changed.content), file.draft) }]} mode="side" showJumpList={false} />
        </div>
      {:else if file.loaded}
        {#key `${file.id}:${interactive}`}
          <CodeMirrorHost
            bind:this={editor}
            value={file.draft}
            languageId={language}
            readOnly={!interactive || Boolean(file.disk?.readonly)}
            contentSyncKey={file.syncKey}
            onchange={report(file.id)}
            onCursorChanged={(next) => (cursor = next)}
          />
        {/key}
      {:else if file.loading}
        <p class="p-6 text-xs text-content-quiet">Opening…</p>
      {/if}
    </div>
    <footer class="flex shrink-0 items-center gap-4 overflow-hidden whitespace-nowrap border-t border-surface-500/30 px-3 py-0.5 text-chrome-xs text-content-quiet">
      <span>Ln {cursor.line}, Col {cursor.column}</span>
      <span class="flex-1"></span>
      {#if file.disk?.readonly}<span>Read-only</span>{/if}
      <span>{language}</span>
      {#if file.disk}
        <span>{ENDINGS[file.disk.line_ending]}</span>
        <span>{file.disk.encoding === "utf-8-bom" ? "UTF-8 with BOM" : "UTF-8"}</span>
      {/if}
      <label class="flex items-center gap-1">Autosave
        <select class="border-0 bg-transparent py-0 pl-1 pr-5 text-chrome-xs" value={folderEditor.autosave} onchange={(event) => folderEditor.setAutosave(event.currentTarget.value as FolderAutosave)}>
          <option value="off">Off</option>
          <option value="delay">After a delay</option>
          <option value="focus">When focus leaves</option>
        </select>
      </label>
    </footer>
  {:else}
    <div class="m-auto flex w-full max-w-sm flex-col gap-1 p-6 text-sm">
      <button type="button" class="flex items-center gap-2 rounded px-3 py-2 text-left text-surface-100 hover:bg-surface-800" onclick={() => void openFolderPicker()}><FolderOpen size={15} /> Open Folder…</button>
      <button type="button" class="flex items-center gap-2 rounded px-3 py-2 text-left text-surface-100 hover:bg-surface-800" onclick={() => folderEditor.newFile()}><FilePlus2 size={15} /> New File</button>
      {#if folderEditor.open.length}
        <button type="button" class="flex items-center gap-2 rounded px-3 py-2 text-left text-surface-100 hover:bg-surface-800" onclick={() => (finder = "files")}><Search size={15} /> Go to File…</button>
      {/if}
      {#if folderEditor.recent.length}
        <p class="px-3 pb-1 pt-4 text-xs text-content-quiet">Recent</p>
        {#each folderEditor.recent.slice(0, 8) as recent (recent.id)}
          <button type="button" class="truncate rounded px-3 py-1 text-left text-xs text-content-secondary hover:bg-surface-800" title={recent.path} onclick={() => void folderEditor.openFolder(recent.path, recent)}>{recent.label}</button>
        {/each}
      {/if}
      {#if folderEditor.error}<p class="px-3 py-2 text-xs text-content-error" role="alert">{folderEditor.error}</p>{/if}
    </div>
  {/if}
</div>

{#if finder}
  {#key finder}<FolderFinder mode={finder} onClose={() => { finder = null; editor?.focusEditor(); }} />{/key}
{/if}
{#if folderPicker.browsing && interactive}
  <FolderBrowser
    onClose={() => (folderPicker.browsing = false)}
    onChoose={(path) => { folderPicker.browsing = false; void folderEditor.openFolder(path); }}
  />
{/if}
{#if untitled && interactive}
  <div class="fixed inset-0 z-[125] flex items-center justify-center p-4">
    <button type="button" class="absolute inset-0 bg-black/45" aria-label="Cancel saving" onclick={() => (folderEditor.saveAs = null)}></button>
    <form class="relative flex w-full max-w-md flex-col gap-3 rounded-lg border border-surface-500/50 bg-surface-900 p-4 shadow-2xl" aria-label="Save as" onsubmit={(event) => { event.preventDefault(); void placeUntitled(); }}>
      {#if folderEditor.open.length}
        <label class="flex flex-col gap-1 text-xs text-content-secondary">Folder
          <select class="rounded border border-surface-500/40 bg-transparent px-2 py-1 text-xs" bind:value={destination.folderId}>
            {#each folderEditor.open as entry (entry.id)}<option value={entry.id}>{entry.label}</option>{/each}
          </select>
        </label>
        <label class="flex flex-col gap-1 text-xs text-content-secondary">Name
          <input use:takeFocus class="rounded border border-surface-500/40 bg-transparent px-2 py-1 font-mono text-xs text-surface-100" spellcheck="false" bind:value={destination.path} onkeydown={(event) => { if (event.key === "Escape") folderEditor.saveAs = null; }} />
        </label>
      {:else}
        <p class="text-xs text-content-secondary">Open a folder first. Your text stays here.</p>
      {/if}
      {#if destination.error}<p class="text-xs text-content-error" role="alert">{destination.error}</p>{/if}
      <div class="flex justify-end gap-2">
        <button type="button" class="rounded px-2 py-1 text-chrome-sm text-content-secondary hover:bg-surface-800" onclick={() => (folderEditor.saveAs = null)}>Cancel</button>
        {#if folderEditor.open.length}
          <button type="submit" class="rounded bg-primary-500/80 px-2 py-1 text-chrome-sm font-medium text-white disabled:opacity-50" disabled={destination.busy}>Save</button>
        {:else}
          <button use:takeFocus type="button" class="rounded bg-primary-500/80 px-2 py-1 text-chrome-sm font-medium text-white" onclick={() => { folderEditor.saveAs = null; void openFolderPicker(); }}>Open Folder…</button>
        {/if}
      </div>
    </form>
  </div>
{/if}
