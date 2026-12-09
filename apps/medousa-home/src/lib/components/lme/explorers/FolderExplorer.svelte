<script lang="ts">
  import { ChevronDown, ChevronRight, FilePlus2, FolderOpen, RefreshCw, X } from "@lucide/svelte";
  import { tick, untrack } from "svelte";
  import CodeFileIcon from "$lib/components/lme/explorers/CodeFileIcon.svelte";
  import BodyPortal from "$lib/components/ui/BodyPortal.svelte";
  import { openFolderPicker } from "$lib/code/openFolderPicker.svelte";
  import { folderEditor, parentPath } from "$lib/stores/folderEditor.svelte";
  import { lmeWorkspace } from "$lib/stores/lmeWorkspace.svelte";
  import type { FolderEntry, FolderRoot } from "$lib/types/generated/daemon_api";
  import { portLmeDock } from "$lib/utils/lmeDockHost";
  import { activeWorkshopId } from "$lib/utils/workshopLocality";

  type Target = { folderId: string; path: string; directory: boolean };
  type Naming = Target & { action: "file" | "directory" | "rename"; value: string; error: string | null; busy: boolean };

  let menu = $state<(Target & { x: number; y: number }) | null>(null);
  let menuEl = $state<HTMLDivElement | null>(null);
  let naming = $state<Naming | null>(null);

  $effect(() => {
    void activeWorkshopId();
    untrack(() => void folderEditor.refresh());
  });

  function show() {
    lmeWorkspace.openFolders();
  }

  function openFile(folderId: string, path: string) {
    show();
    void folderEditor.openFile(folderId, path);
  }

  function showMenu(event: MouseEvent, target: Target) {
    event.preventDefault();
    menu = {
      ...target,
      x: Math.min(event.clientX, window.innerWidth - 200),
      y: Math.min(event.clientY, window.innerHeight - 180),
    };
    void tick().then(() => menuEl?.querySelector<HTMLElement>("button")?.focus());
  }

  function start(action: Naming["action"]) {
    if (!menu) return;
    const { folderId, path, directory } = menu;
    menu = null;
    naming = {
      folderId, path, directory, action, error: null, busy: false,
      value: action === "rename" ? (path.split("/").pop() ?? "") : "",
    };
    if (action !== "rename" && directory) void folderEditor.expand(folderId, path);
  }

  async function finishName() {
    const form = naming;
    const name = form?.value.trim();
    if (!form || !name || form.busy) return;
    const parent = form.action === "rename" || !form.directory ? parentPath(form.path) : form.path;
    const path = parent ? `${parent}/${name}` : name;
    if (form.action === "rename" && path === form.path) {
      naming = null;
      return;
    }
    form.busy = true;
    try {
      if (form.action === "rename") await folderEditor.rename(form.folderId, form.path, path);
      else await folderEditor.create(form.folderId, path, form.action);
      if (form.action === "file") show();
      naming = null;
    } catch (cause) {
      form.busy = false;
      form.error = cause instanceof Error ? cause.message : String(cause);
    }
  }

  async function trash() {
    if (!menu) return;
    const { folderId, path } = menu;
    menu = null;
    if (!window.confirm(`Move “${path}” to the Trash on the workshop’s machine?`)) return;
    try {
      await folderEditor.trash(folderId, path);
    } catch (cause) {
      folderEditor.error = cause instanceof Error ? cause.message : String(cause);
    }
  }

  function closeFolder(root: FolderRoot) {
    const dirty = folderEditor.dirtyIn(root.id).length;
    if (dirty && !window.confirm(`Discard unsaved changes to ${dirty} ${dirty === 1 ? "file" : "files"} in ${root.label}?`)) return;
    folderEditor.closeFolder(root.id);
  }

  function focus(node: HTMLInputElement) {
    node.focus();
    const dot = node.value.lastIndexOf(".");
    node.setSelectionRange(0, dot > 0 ? dot : node.value.length);
  }
</script>

<svelte:window
  onpointerdown={(event) => { if (menu && !menuEl?.contains(event.target as Node)) menu = null; }}
  onkeydown={(event) => { if (event.key === "Escape") menu = null; }}
/>

{#snippet nameForm(depth: number)}
  {#if naming}
    <form style:padding-left="{depth * 12 + 24}px" class="py-0.5 pr-2" onsubmit={(event) => { event.preventDefault(); void finishName(); }}>
      <input use:focus class="w-full rounded border border-primary-400/60 bg-transparent px-1 py-0.5 text-xs text-surface-100 outline-none" aria-label={naming.action === "rename" ? "New name" : naming.action === "file" ? "File name" : "Folder name"} spellcheck="false" bind:value={naming.value} onkeydown={(event) => { if (event.key === "Escape") { event.stopPropagation(); naming = null; } }} />
      {#if naming.error}<p class="pt-0.5 text-chrome-xs text-content-error" role="alert">{naming.error}</p>{/if}
    </form>
  {/if}
{/snippet}

{#snippet branch(folderId: string, path: string, depth: number)}
  {@const tree = folderEditor.trees[folderEditor.treeKey(folderId, path)]}
  {#if naming && naming.action !== "rename" && naming.folderId === folderId && (naming.directory ? naming.path : parentPath(naming.path)) === path}
    {@render nameForm(depth)}
  {/if}
  {#if tree?.error}
    <p class="px-3 py-1 text-chrome-xs text-content-error" role="alert">{tree.error}</p>
  {/if}
  {#each tree?.entries ?? [] as entry (entry.path)}
    {#if naming?.action === "rename" && naming.folderId === folderId && naming.path === entry.path}
      {@render nameForm(depth)}
    {:else}
      {@render row(folderId, entry, depth)}
    {/if}
  {/each}
  {#if tree?.truncated}
    <p class="px-3 py-1 text-chrome-xs text-content-quiet">More files aren't listed. Use Quick Open.</p>
  {/if}
{/snippet}

{#snippet row(folderId: string, entry: FolderEntry, depth: number)}
  {@const directory = entry.kind === "directory"}
  {@const openHere = directory && folderEditor.expanded[folderEditor.treeKey(folderId, entry.path)]}
  {@const active = folderEditor.active?.folderId === folderId && folderEditor.active.path === entry.path}
  <button
    type="button"
    class="flex w-full items-center gap-1.5 py-0.5 pr-2 text-left text-xs {active ? 'bg-surface-800 text-surface-50' : 'text-content-secondary hover:bg-surface-900'}"
    class:opacity-50={entry.ignored}
    style:padding-left="{depth * 12 + 8}px"
    aria-expanded={directory ? Boolean(openHere) : undefined}
    disabled={!directory && entry.kind !== "file"}
    title={entry.path}
    onclick={() => directory ? void folderEditor.toggle(folderId, entry.path) : openFile(folderId, entry.path)}
    oncontextmenu={(event) => showMenu(event, { folderId, path: entry.path, directory })}
  >
    {#if directory}
      {#if openHere}<ChevronDown size={12} class="shrink-0" />{:else}<ChevronRight size={12} class="shrink-0" />{/if}
    {:else}
      <CodeFileIcon path={entry.path} size={13} />
    {/if}
    <span class="truncate">{entry.name}</span>
  </button>
  {#if openHere}{@render branch(folderId, entry.path, depth + 1)}{/if}
{/snippet}

<aside class="flex h-full min-h-0 w-full flex-col" aria-label="Folders">
  <header class="lme-side-rail-dock lme-code-dock" use:portLmeDock>
    <span class="min-w-0 flex-1 truncate px-1 text-xs text-content-secondary">Folders</span>
    <button type="button" class="vault-dock-icon-btn" aria-label="New file" title="New file" onclick={() => { show(); folderEditor.newFile(); }}><FilePlus2 size={15} strokeWidth={1.75} /></button>
    <button type="button" class="vault-dock-icon-btn" aria-label="Open folder" title="Open folder…" onclick={() => { show(); void openFolderPicker(); }}><FolderOpen size={15} strokeWidth={1.75} /></button>
    <button type="button" class="vault-dock-icon-btn" aria-label="Refresh folders" title="Refresh" onclick={() => { void folderEditor.refresh(); for (const root of folderEditor.open) folderEditor.applyChanges(root.id, { reset: true, changes: [] }); }}><RefreshCw size={14} strokeWidth={1.75} /></button>
  </header>
  {#if folderEditor.error}
    <p class="m-2 rounded border border-amber-500/35 bg-amber-950/25 px-2 py-1 text-chrome-xs text-amber-100" role="alert">{folderEditor.error}</p>
  {/if}
  <div class="min-h-0 flex-1 overflow-y-auto py-1">
    {#each folderEditor.open as root (root.id)}
      {@const openRoot = folderEditor.expanded[folderEditor.treeKey(root.id, "")]}
      <div class="group flex items-center pr-1">
        <button type="button" class="flex min-w-0 flex-1 items-center gap-1.5 px-2 py-1 text-left text-xs font-medium text-surface-100" aria-expanded={Boolean(openRoot)} title={root.path} onclick={() => void folderEditor.toggle(root.id, "")} oncontextmenu={(event) => showMenu(event, { folderId: root.id, path: "", directory: true })}>
          {#if openRoot}<ChevronDown size={12} class="shrink-0" />{:else}<ChevronRight size={12} class="shrink-0" />{/if}
          <span class="truncate">{root.label}</span>
        </button>
        <button type="button" class="rounded p-1 text-content-quiet opacity-0 hover:text-surface-100 focus-visible:opacity-100 group-hover:opacity-100" aria-label={`Close ${root.label}`} title="Close folder" onclick={() => closeFolder(root)}><X size={12} /></button>
      </div>
      {#if openRoot}{@render branch(root.id, "", 1)}{/if}
    {/each}
    {#if folderEditor.recent.length}
      <p class="px-3 pb-1 pt-3 text-chrome-xs text-content-quiet">Recent</p>
      {#each folderEditor.recent as root (root.id)}
        <div class="group flex items-center pr-1">
          <button type="button" class="min-w-0 flex-1 truncate px-3 py-1 text-left text-xs text-content-secondary hover:text-surface-100" title={root.path} onclick={() => { show(); void folderEditor.openFolder(root.path, root); }}>{root.label}</button>
          <button type="button" class="rounded p-1 text-content-quiet opacity-0 hover:text-surface-100 focus-visible:opacity-100 group-hover:opacity-100" aria-label={`Remove ${root.label} from Recent`} title="Remove from Recent" onclick={() => void folderEditor.forget(root.id)}><X size={12} /></button>
        </div>
      {/each}
    {/if}
    {#if !folderEditor.roots.length}
      <p class="px-3 py-5 text-center text-xs text-content-quiet">Open a folder to edit its files directly.</p>
    {/if}
  </div>
</aside>

{#if menu}
  <BodyPortal>
    <div bind:this={menuEl} class="vault-context-menu" role="menu" style:left="{menu.x}px" style:top="{menu.y}px">
      <button type="button" class="vault-context-menu-item" role="menuitem" onclick={() => start("file")}>New File…</button>
      <button type="button" class="vault-context-menu-item" role="menuitem" onclick={() => start("directory")}>New Folder…</button>
      {#if menu.path}
        <div class="vault-context-menu-sep" aria-hidden="true"></div>
        <button type="button" class="vault-context-menu-item" role="menuitem" onclick={() => start("rename")}>Rename…</button>
        <button type="button" class="vault-context-menu-item" role="menuitem" onclick={() => void trash()}>Delete</button>
      {/if}
    </div>
  </BodyPortal>
{/if}
