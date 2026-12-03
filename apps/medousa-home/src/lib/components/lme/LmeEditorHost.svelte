<script lang="ts">
  import FilePreviewHeader from "$lib/files/FilePreviewHeader.svelte";
  import LazyFeatureView from "$lib/components/layout/LazyFeatureView.svelte";
  import ShellSidebarExpandButton from "$lib/components/layout/ShellSidebarExpandButton.svelte";
  import VaultAttachmentPreviewContent from "$lib/components/vault/VaultAttachmentPreviewContent.svelte";
  import { artifacts } from "$lib/stores/artifacts.svelte";
  import { chat } from "$lib/stores/chat.svelte";
  import { layout } from "$lib/runtime/layout.svelte";
  import { lmeWorkspace, type LmeTab } from "$lib/stores/lmeWorkspace.svelte";
  import { noteEditorRuntimes } from "$lib/vault/noteEditorRuntimes.svelte";
  import { vault } from "$lib/stores/vault.svelte";
  import { openAttachmentPath } from "$lib/utils/vaultAttachmentPicker";
  import { attachmentFileName } from "$lib/utils/vaultAttachments";
  import {
    loadArtifactLibraryPreview,
    loadFolderEditor,
    loadLmeAgentEditor,
    loadLmeFlowEditor,
    loadLmeScheduleEditor,
    loadLmeScriptEditor,
    loadUndertakingsPanel,
    loadVaultEditor,
  } from "$lib/runtime/viewLoaders";

  interface Props {
    visible?: boolean;
    /** Focused pane may edit; background panes render read-only. */
    interactive?: boolean;
    /** Shell-bound LME tab — when set, resolve content from that tab (not global active). */
    lmeTabId?: string | null;
    useActiveTabWhenUnbound?: boolean;
    emptyMessage?: string;
    onOpenChat: () => void;
    onOpenActivity: () => void;
    onSelectCard: (id: string) => void | Promise<void>;
  }

  let {
    visible = true,
    interactive = true,
    lmeTabId = null,
    useActiveTabWhenUnbound = true,
    emptyMessage = "Open something from the side panel.",
    onOpenChat,
    onOpenActivity,
    onSelectCard,
  }: Props = $props();

  /** Soft cap for live TipTap hosts in the focused pane (ADR-006 keep-alive). */
  const MAX_LIVE_NOTE_HOSTS = 10;

  type NoteTab = Extract<LmeTab, { kind: "note" }>;

  const active = $derived.by(() => {
    const id = lmeTabId?.trim();
    if (id) {
      return lmeWorkspace.tabs.find((tab) => tab.tabId === id) ?? null;
    }
    return useActiveTabWhenUnbound ? lmeWorkspace.activeTab : null;
  });

  const notePath = $derived(
    active?.kind === "note" ? active.path : null,
  );

  // Keep background note panes populated without stealing vault focus.
  $effect(() => {
    const path = notePath;
    if (!path || !visible) return;
    if (vault.isFocusedPath(path)) return;
    void vault.warmBuffer(path);
  });

  const openNoteTabs = $derived(
    lmeWorkspace.tabs.filter((tab): tab is NoteTab => tab.kind === "note"),
  );

  /**
   * TipTap keep-alive pool. Focused pane: active note + LRU.
   * Background panes: single host, still keepAlive (inert TipTap — not preview).
   */
  const keepAliveNoteTabs = $derived.by(() => {
    void noteEditorRuntimes.revision;
    if (!interactive) {
      return active?.kind === "note" ? [active] : [];
    }
    const activeNote = active?.kind === "note" ? active : null;
    const ranked = [...openNoteTabs].sort(
      (a, b) =>
        noteEditorRuntimes.lastFocusedAt(b.path) -
        noteEditorRuntimes.lastFocusedAt(a.path),
    );
    const picked: NoteTab[] = [];
    const seen = new Set<string>();
    if (activeNote) {
      picked.push(activeNote);
      seen.add(activeNote.tabId);
    }
    for (const tab of ranked) {
      if (picked.length >= MAX_LIVE_NOTE_HOSTS) break;
      if (seen.has(tab.tabId)) continue;
      picked.push(tab);
      seen.add(tab.tabId);
    }
    return picked;
  });

  const fileAttachment = $derived.by(() => {
    if (active?.kind !== "file") return null;
    if (vault.previewingAttachmentPath === active.path) {
      return vault.previewingAttachment;
    }
    return {
      path: active.path,
      label: active.title,
      mime: undefined as string | undefined,
    };
  });

  const deckArtifact = $derived(
    active?.kind === "deck" ? artifacts.selectedArtifact : null,
  );

  let deckPanelOpen = $state(false);

  async function openFileExternal() {
    if (active?.kind !== "file") return;
    await openAttachmentPath(active.path);
  }
</script>

<div
  class="lme-editor-host relative flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
  data-debug-label="lme-editor-host"
>
  {#if !active}
    <div class="flex flex-1 flex-col">
      {#if !layout.shellSidebarExpanded}
        <div class="flex items-center px-2 pt-1.5">
          <ShellSidebarExpandButton label="Show workspace browser" />
        </div>
      {/if}
      <div class="flex flex-1 items-center justify-center p-8 text-sm text-content-quiet">
        {emptyMessage}
      </div>
    </div>
  {:else}
    <!-- Note keep-alive pool: hide inactive hosts; do not destroy TipTap on activate. -->
    {#each keepAliveNoteTabs as tab (tab.tabId)}
      {@const isActiveNote = active.kind === "note" && active.tabId === tab.tabId}
      <div
        class="absolute inset-0 flex min-h-0 min-w-0 flex-col overflow-hidden"
        class:invisible={!isActiveNote}
        class:pointer-events-none={!isActiveNote}
        aria-hidden={!isActiveNote}
        inert={!isActiveNote ? true : undefined}
      >
        <LazyFeatureView
          loader={loadVaultEditor}
          visible={visible && isActiveNote}
          interactive={interactive && isActiveNote}
          keepAlive={true}
          path={tab.path}
          {onOpenChat}
          {onOpenActivity}
          {onSelectCard}
        />
      </div>
    {/each}

    {#if active.kind === "script"}
      <div class="relative z-10 flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <LazyFeatureView loader={loadLmeScriptEditor} {visible} />
      </div>
    {:else if active.kind === "file"}
      <div class="external-file-library-preview relative z-10 flex h-full min-h-0 min-w-0 flex-1 flex-col">
        {#if !fileAttachment}
          <div class="flex flex-1 items-center justify-center p-6 text-sm text-content-quiet">
            Select a file to preview.
          </div>
        {:else}
          <FilePreviewHeader path={fileAttachment.path} title={fileAttachment.label || attachmentFileName(fileAttachment)} onOpenExternal={openFileExternal} />
          <div class="min-h-0 flex-1 overflow-hidden">
            <VaultAttachmentPreviewContent attachment={fileAttachment} fill={true} editable={interactive} />
          </div>
        {/if}
      </div>
    {:else if active.kind === "code"}
      <div class="relative z-10 flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        {#key `${chat.workshopScopeId}:${active.workId}:${active.resource.kind}`}
        {#if active.resource.kind === "hosted_review"}
          <svelte:boundary>
          {#await import("$lib/components/work/HostedReviewPanel.svelte")}
            <div class="p-6 text-sm text-content-quiet">Loading review…</div>
          {:then { default: HostedReviewPanel }}
            <HostedReviewPanel reference={active.resource.reference} connectionId={active.resource.connectionId} scope={chat.workshopScopeId} />
          {:catch}
            <div class="p-6 text-sm text-content-error" role="alert">Couldn’t load this review. Reopen the tab to try again.</div>
          {/await}
          {#snippet failed(_error, reset)}
            <div class="p-6 text-sm text-content-error" role="alert"><p>Couldn’t display this review.</p><button type="button" onclick={reset}>Retry</button></div>
          {/snippet}
          </svelte:boundary>
        {:else if active.resource.kind === "folders"}
        <LazyFeatureView loader={loadFolderEditor} {interactive} />
        {:else}
        <LazyFeatureView
          loader={loadUndertakingsPanel}
          showBrowser={false}
          workId={active.workId}
          resource={active.resource}
          reviewScope={chat.workshopScopeId}
          {interactive}
        />
        {/if}
        {/key}
      </div>
    {:else if active.kind === "deck"}
      <div class="relative z-10 flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        {#await loadArtifactLibraryPreview()}
          <div class="flex h-full items-center justify-center p-8 text-sm text-content-quiet">
            Loading…
          </div>
        {:then { default: ArtifactLibraryPreview }}
          <ArtifactLibraryPreview
            artifact={deckArtifact}
            sessionTitle={deckArtifact ? artifacts.sessionTitle(deckArtifact.session_id) : ""}
            bind:panelOpen={deckPanelOpen}
            {onOpenChat}
            onOpenSession={(sessionId) => {
              chat.sessionId = sessionId;
              onOpenChat();
            }}
          />
        {/await}
      </div>
    {:else if active.kind === "manuscript"}
      <div class="relative z-10 flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <LazyFeatureView loader={loadLmeAgentEditor} {onOpenChat} />
      </div>
    {:else if active.kind === "flow"}
      <div class="relative z-10 flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <LazyFeatureView loader={loadLmeFlowEditor} />
      </div>
    {:else if active.kind === "schedule"}
      <div class="relative z-10 flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <LazyFeatureView loader={loadLmeScheduleEditor} />
      </div>
    {/if}
  {/if}
</div>
