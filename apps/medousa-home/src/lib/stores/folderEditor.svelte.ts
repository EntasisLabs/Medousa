/**
 * Plain folder editing: open folders, their trees and the files being edited.
 * Saves go straight to the workshop's disk, guarded by the digest last read.
 */

import { editorText, keepLineEndings } from "$lib/code/folderText";
import { openDaemonEventStream, type DaemonEventConnection } from "$lib/daemon/daemonEventStream";
import {
  createFolderEntry,
  FolderRequestError,
  forgetFolder,
  indexFolder,
  listFolders,
  listFolderTree,
  moveFolderEntry,
  readFolderFile,
  registerFolder,
  trashFolderEntry,
  writeFolderFile,
} from "$lib/daemon/folders";
import type {
  FolderChangeBatch,
  FolderCreateKind,
  FolderEntry,
  FolderFileResponse,
  FolderIndexResponse,
  FolderRoot,
} from "$lib/types/generated/daemon_api";
import { workshopScopedStorageKey } from "$lib/utils/workshopLocality";

type FolderText = Extract<FolderFileResponse, { content: string }>;

export type FolderAutosave = "off" | "delay" | "focus";

export type FolderFile = {
  id: number;
  /** `null` until an untitled buffer is saved somewhere. */
  folderId: string | null;
  path: string;
  /** Last content read from or written to disk, with `\n` line endings. */
  saved: string;
  draft: string;
  /** What is on disk as far as we know. `null` means the file isn't there. */
  disk: FolderText | null;
  /** A version we did not write, waiting for a decision. */
  changed: FolderText | "removed" | null;
  loading: boolean;
  /** The text came from disk (or is new), so writing it back is safe. */
  loaded: boolean;
  saving: boolean;
  error: string | null;
  /** Bumped when the text is replaced from outside the editor. */
  syncKey: number;
  line: number | null;
  /** Bumped by each save, so reads that overlapped it are dropped. */
  revision: number;
};

type Tree = { entries: FolderEntry[]; truncated: boolean; error: string | null };
type Index = FolderIndexResponse & { at: number; stale: boolean };

const OPEN_KEY = "medousa-home-open-folders";
const AUTOSAVE_KEY = "medousa-home-folder-autosave";
const AUTOSAVE_DELAY = 1_000;
const INDEX_INTERVAL = 10_000;
const RETRY = 3_000;

export function folderFileName(file: FolderFile): string {
  return file.path.split("/").pop() || file.path;
}

export function parentPath(path: string): string {
  return path.slice(0, Math.max(0, path.lastIndexOf("/")));
}

function message(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

function within(path: string, parent: string): boolean {
  return path === parent || path.startsWith(`${parent}/`);
}

function readAutosave(): FolderAutosave {
  const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(AUTOSAVE_KEY);
  return raw === "delay" || raw === "focus" ? raw : "off";
}

export class FolderEditorStore {
  roots = $state<FolderRoot[]>([]);
  openIds = $state<string[]>([]);
  files = $state<FolderFile[]>([]);
  activeId = $state<number | null>(null);
  trees = $state<Record<string, Tree>>({});
  expanded = $state<Record<string, boolean>>({});
  indexes = $state.raw<Record<string, Index>>({});
  autosave = $state<FolderAutosave>(readAutosave());
  error = $state<string | null>(null);
  /** Untitled buffer waiting for a place to be saved. */
  saveAs = $state<number | null>(null);

  open = $derived(
    this.openIds
      .map((id) => this.roots.find((root) => root.id === id))
      .filter((root): root is FolderRoot => Boolean(root)),
  );
  recent = $derived(this.roots.filter((root) => !this.openIds.includes(root.id)));
  active = $derived(this.files.find((file) => file.id === this.activeId) ?? null);

  /** Hands over keystrokes the mounted editor has not reported yet. */
  flushEditor: (() => void) | null = null;

  private nextId = 1;
  private nextUntitled = 1;
  private epoch = 0;
  private loadedKey: string | null = null;
  private viewers = 0;
  private streams = new Map<string, { connection: DaemonEventConnection | null }>();
  private timers = new Map<number, ReturnType<typeof setTimeout>>();

  // Folders

  private key() {
    return workshopScopedStorageKey(OPEN_KEY);
  }

  async refresh() {
    const epoch = this.epoch;
    try {
      const roots = await listFolders();
      if (epoch !== this.epoch) return;
      this.roots = roots;
      if (this.loadedKey !== this.key()) {
        this.loadedKey = this.key();
        try {
          const saved: unknown = JSON.parse(localStorage.getItem(this.key()) ?? "[]");
          this.openIds = Array.isArray(saved) ? saved.filter((id) => typeof id === "string") : [];
        } catch {
          this.openIds = [];
        }
        for (const root of this.open) void this.expand(root.id, "");
        this.watchOpen();
      }
      this.error = null;
    } catch (cause) {
      if (epoch === this.epoch) this.error = message(cause);
    }
  }

  private setOpen(ids: string[]) {
    this.openIds = ids;
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(this.key(), JSON.stringify(ids));
    }
    this.watchOpen();
  }

  /** Register `path` again even when known: its disk may have been remounted. */
  async openFolder(path: string, known?: FolderRoot) {
    const epoch = this.epoch;
    this.error = null;
    try {
      const root = await registerFolder(path).catch((cause: unknown) => {
        // People who can edit but not add folders still open known ones.
        if (known && cause instanceof FolderRequestError && cause.status === 403) return known;
        throw cause;
      });
      const roots = await listFolders();
      if (epoch !== this.epoch) return false;
      this.roots = roots;
      this.loadedKey = this.key();
      if (!this.openIds.includes(root.id)) this.setOpen([...this.openIds, root.id]);
      await this.expand(root.id, "");
      return true;
    } catch (cause) {
      if (epoch === this.epoch) this.error = message(cause);
      return false;
    }
  }

  dirtyIn(folderId: string, path = ""): FolderFile[] {
    this.flushEditor?.();
    return this.files.filter(
      (file) =>
        file.folderId === folderId && (!path || within(file.path, path)) && this.dirty(file),
    );
  }

  /** Close a folder here. Its files and registration stay. */
  closeFolder(folderId: string) {
    for (const file of this.files.filter((file) => file.folderId === folderId)) this.close(file);
    this.setOpen(this.openIds.filter((id) => id !== folderId));
  }

  async forget(folderId: string) {
    const epoch = this.epoch;
    try {
      await forgetFolder(folderId);
      if (epoch !== this.epoch) return;
      this.closeFolder(folderId);
      this.roots = this.roots.filter((root) => root.id !== folderId);
    } catch (cause) {
      if (epoch === this.epoch) this.error = message(cause);
    }
  }

  // Explorer

  treeKey(folderId: string, path: string) {
    return `${folderId}\n${path}`;
  }

  async loadTree(folderId: string, path: string) {
    const epoch = this.epoch;
    const key = this.treeKey(folderId, path);
    try {
      const { entries, truncated } = await listFolderTree(folderId, path);
      if (epoch !== this.epoch) return;
      entries.sort(
        (a, b) =>
          Number(b.kind === "directory") - Number(a.kind === "directory") ||
          a.name.localeCompare(b.name, undefined, { numeric: true }),
      );
      this.trees[key] = { entries, truncated, error: null };
    } catch (cause) {
      if (epoch !== this.epoch) return;
      this.trees[key] = { entries: [], truncated: false, error: message(cause) };
    }
  }

  async expand(folderId: string, path: string) {
    this.expanded[this.treeKey(folderId, path)] = true;
    await this.loadTree(folderId, path);
  }

  async toggle(folderId: string, path: string) {
    const key = this.treeKey(folderId, path);
    if (this.expanded[key]) this.expanded[key] = false;
    else await this.expand(folderId, path);
  }

  async create(folderId: string, path: string, kind: FolderCreateKind) {
    const epoch = this.epoch;
    await createFolderEntry(folderId, { path, kind, content: null });
    if (epoch !== this.epoch) return;
    this.staleIndex(folderId);
    await this.expand(folderId, parentPath(path));
    if (kind === "file") await this.openFile(folderId, path);
  }

  async rename(folderId: string, path: string, destination: string) {
    const epoch = this.epoch;
    const moving = this.files.filter(
      (file) => file.folderId === folderId && within(file.path, path),
    );
    if (moving.some((file) => file.saving)) throw new Error("Wait for the save to finish.");
    await moveFolderEntry(folderId, { path, destination });
    if (epoch !== this.epoch) return;
    for (const file of moving) {
      file.path = destination + file.path.slice(path.length);
      file.revision += 1;
      void this.pull(file);
    }
    this.staleIndex(folderId);
    await Promise.all(
      [...new Set([parentPath(path), parentPath(destination)])].map((parent) =>
        this.loadTree(folderId, parent),
      ),
    );
  }

  async trash(folderId: string, path: string) {
    const epoch = this.epoch;
    const open = this.files.filter((file) => file.folderId === folderId && within(file.path, path));
    if (this.dirtyIn(folderId, path).length) throw new Error("Save or close its unsaved files first.");
    const exact = open.find((file) => file.path === path);
    await trashFolderEntry(folderId, path, exact?.disk?.digest);
    if (epoch !== this.epoch) return;
    for (const file of open) this.close(file);
    this.staleIndex(folderId);
    await this.loadTree(folderId, parentPath(path));
  }

  // Files

  dirty(file: FolderFile): boolean {
    return file.draft !== file.saved;
  }

  hasDirty(): boolean {
    this.flushEditor?.();
    return this.files.some((file) => this.dirty(file));
  }

  private add(folderId: string | null, path: string, line: number | null): FolderFile {
    this.files.push({
      id: this.nextId++,
      folderId,
      path,
      saved: "",
      draft: "",
      disk: null,
      changed: null,
      loading: folderId !== null,
      loaded: folderId === null,
      saving: false,
      error: null,
      syncKey: 0,
      line,
      revision: 0,
    });
    return this.files[this.files.length - 1]!;
  }

  activate(file: FolderFile) {
    if (this.activeId !== file.id) this.leave();
    this.activeId = file.id;
  }

  async openFile(folderId: string, path: string, line: number | null = null) {
    const existing = this.files.find((file) => file.folderId === folderId && file.path === path);
    const file = existing ?? this.add(folderId, path, line);
    if (existing && line) existing.line = line;
    this.activate(file);
    if (!existing) await this.pull(file);
    return file;
  }

  newFile() {
    this.activate(this.add(null, `Untitled-${this.nextUntitled++}`, null));
  }

  close(file: FolderFile) {
    const index = this.files.findIndex((entry) => entry.id === file.id);
    if (index < 0) return;
    clearTimeout(this.timers.get(file.id));
    this.timers.delete(file.id);
    this.files.splice(index, 1);
    if (this.saveAs === file.id) this.saveAs = null;
    if (this.activeId === file.id) {
      this.activeId = (this.files[index] ?? this.files[index - 1])?.id ?? null;
    }
  }

  edit(id: number, draft: string) {
    const file = this.files.find((entry) => entry.id === id);
    if (!file || file.draft === draft) return;
    file.draft = draft;
    if (this.autosave === "delay") this.saveSoon(file);
  }

  private adopt(file: FolderFile, disk: FolderText) {
    const text = editorText(disk.content);
    if (file.draft !== text) file.syncKey += 1;
    file.draft = text;
    file.saved = text;
    file.disk = disk;
    file.changed = null;
    file.error = null;
    file.loaded = true;
  }

  /** Compare a file with the disk: reload it when clean, ask when it isn't. */
  async pull(file: FolderFile) {
    if (!file.folderId || file.saving) return;
    const { revision, folderId, path } = file;
    const epoch = this.epoch;
    const current = () =>
      epoch === this.epoch && file.revision === revision && this.files.includes(file);
    try {
      const disk = await readFolderFile(folderId, path);
      if (!current()) return;
      if (!("content" in disk)) {
        file.error = "binary" in disk ? "This isn't a text file." : "This file is too large to edit.";
      } else {
        if (this.activeId === file.id) this.flushEditor?.();
        const text = editorText(disk.content);
        if (file.loaded && text === file.saved) {
          file.disk = disk;
          file.changed = null;
        } else if (!this.dirty(file) || file.draft === text) {
          this.adopt(file, disk);
        } else {
          file.changed = disk;
        }
      }
    } catch (cause) {
      if (!current()) return;
      const missing = cause instanceof FolderRequestError && cause.status === 404;
      if (missing && file.loaded) file.changed = "removed";
      else if (file.loading) file.error = message(cause);
    } finally {
      if (current()) file.loading = false;
    }
  }

  reload(file: FolderFile) {
    if (file.changed && file.changed !== "removed") this.adopt(file, file.changed);
  }

  /** Accept the disk's version as seen. The draft still needs saving. */
  keepMine(file: FolderFile) {
    if (!file.changed) return;
    const disk = file.changed === "removed" ? null : file.changed;
    file.disk = disk;
    file.saved = disk ? editorText(disk.content) : "";
    file.changed = null;
    file.error = null;
  }

  canSave(file: FolderFile): boolean {
    return file.loaded && !file.saving && !file.changed && !file.disk?.readonly;
  }

  async save(file: FolderFile): Promise<boolean> {
    if (this.activeId === file.id) this.flushEditor?.();
    if (!file.folderId) {
      this.saveAs = file.id;
      return false;
    }
    if (file.disk && !this.dirty(file)) return true;
    if (!this.canSave(file)) return false;
    const { draft, disk, folderId, path } = file;
    const epoch = this.epoch;
    file.saving = true;
    file.revision += 1;
    let saved = false;
    const content = disk?.line_ending === "mixed" ? keepLineEndings(disk.content, draft) : draft;
    try {
      if (disk) {
        const { digest } = await writeFolderFile(folderId, {
          path,
          content,
          expected_digest: disk.digest,
        });
        const ending = disk.line_ending === "none" && draft.includes("\n") ? "lf" : disk.line_ending;
        if (epoch === this.epoch) file.disk = { ...disk, content, digest, line_ending: ending };
      } else {
        await createFolderEntry(folderId, { path, kind: "file", content });
      }
      if (epoch !== this.epoch) return false;
      file.saved = draft;
      file.error = null;
      saved = true;
    } catch (cause) {
      if (epoch === this.epoch) file.error = message(cause);
    } finally {
      file.saving = false;
      file.revision += 1;
    }
    if (epoch !== this.epoch) return saved;
    // Catches changes reported during the save, and why one was refused.
    const checked = this.pull(file);
    if (!saved) {
      await checked;
      // The bar says what happened; the raw refusal adds nothing.
      if (file.changed) file.error = null;
    }
    return saved;
  }

  async saveAll() {
    this.flushEditor?.();
    for (const file of this.files.filter((file) => file.folderId && this.dirty(file))) {
      await this.save(file);
    }
  }

  /** Give an untitled buffer a place, then keep editing it as that file. */
  async saveUntitled(file: FolderFile, folderId: string, path: string) {
    const epoch = this.epoch;
    this.flushEditor?.();
    const content = file.draft;
    await createFolderEntry(folderId, { path, kind: "file", content });
    if (epoch !== this.epoch) return;
    file.folderId = folderId;
    file.path = path;
    file.saved = content;
    this.saveAs = null;
    this.staleIndex(folderId);
    await Promise.all([this.pull(file), this.loadTree(folderId, parentPath(path))]);
  }

  // Autosave

  setAutosave(mode: FolderAutosave) {
    this.autosave = mode;
    localStorage.setItem(AUTOSAVE_KEY, mode);
  }

  private saveSoon(file: FolderFile) {
    if (!file.folderId) return;
    clearTimeout(this.timers.get(file.id));
    this.timers.set(
      file.id,
      setTimeout(() => {
        this.timers.delete(file.id);
        if (!this.dirty(file) || file.changed) return;
        if (file.saving || file.loading) this.saveSoon(file);
        else void this.save(file);
      }, AUTOSAVE_DELAY),
    );
  }

  /** The editor, its tab or the app lost focus. */
  leave() {
    if (this.autosave !== "focus") return;
    this.flushEditor?.();
    const file = this.active;
    if (!file?.folderId || !this.dirty(file) || file.changed) return;
    if (file.saving) this.saveSoon(file);
    else void this.save(file);
  }

  // Quick Open

  private staleIndex(folderId: string) {
    const index = this.indexes[folderId];
    if (index) this.indexes = { ...this.indexes, [folderId]: { ...index, stale: true } };
  }

  /** Stale lists stay usable while a new one loads. */
  async loadIndexes() {
    const epoch = this.epoch;
    await Promise.all(
      this.openIds.map(async (id) => {
        const known = this.indexes[id];
        if (known && (!known.stale || Date.now() - known.at < INDEX_INTERVAL)) return;
        try {
          const index = await indexFolder(id);
          if (epoch !== this.epoch) return;
          this.indexes = { ...this.indexes, [id]: { ...index, at: Date.now(), stale: false } };
        } catch (cause) {
          if (epoch === this.epoch) this.error = message(cause);
        }
      }),
    );
  }

  // Changes on disk

  /** Follow open folders while something shows them. */
  attach(): () => void {
    this.viewers += 1;
    this.watchOpen();
    return () => {
      this.viewers -= 1;
      if (!this.viewers) this.watchOpen();
    };
  }

  private watchOpen() {
    const wanted = this.viewers ? this.openIds : [];
    for (const [id, stream] of this.streams) {
      if (wanted.includes(id)) continue;
      this.streams.delete(id);
      stream.connection?.close();
    }
    for (const id of wanted) if (!this.streams.has(id)) void this.watch(id);
  }

  private async watch(id: string) {
    const stream: { connection: DaemonEventConnection | null } = { connection: null };
    this.streams.set(id, stream);
    const current = () => this.streams.get(id) === stream;
    let ended = false;
    const retry = () => {
      if (ended) return;
      ended = true;
      setTimeout(() => {
        if (current()) void this.watch(id);
      }, RETRY);
    };
    try {
      const connection = await openDaemonEventStream<FolderChangeBatch>({
        operation: "folders.by_id.stream.get",
        pathParams: { id },
        browserUrl: () => Promise.reject(new Error("Folder changes need the desktop app.")),
        browserEvent: "message",
        onEvent: (batch) => {
          if (current()) this.applyChanges(id, batch);
        },
        onError: retry,
      });
      if (current()) stream.connection = connection;
      else connection.close();
    } catch {
      retry();
    }
  }

  applyChanges(folderId: string, batch: FolderChangeBatch) {
    const paths = new Set(batch.changes.flatMap((change) => [change.path, change.from ?? change.path]));
    for (const file of this.files) {
      if (file.folderId !== folderId) continue;
      if (batch.reset || [...paths].some((path) => within(file.path, path))) void this.pull(file);
    }
    const listed = batch.reset || batch.changes.some((change) => change.kind !== "changed");
    if (!listed) return;
    this.staleIndex(folderId);
    const parents = new Set([...paths].map(parentPath));
    for (const key of Object.keys(this.trees)) {
      const [id, path = ""] = key.split("\n");
      if (id !== folderId || !this.expanded[key]) continue;
      if (batch.reset || parents.has(path)) void this.loadTree(folderId, path);
    }
  }

  resetForWorkshopSwitch() {
    this.epoch += 1;
    for (const stream of this.streams.values()) stream.connection?.close();
    this.streams.clear();
    for (const timer of this.timers.values()) clearTimeout(timer);
    this.timers.clear();
    this.roots = [];
    this.openIds = [];
    this.files = [];
    this.activeId = null;
    this.trees = {};
    this.expanded = {};
    this.indexes = {};
    this.saveAs = null;
    this.error = null;
    this.loadedKey = null;
  }
}

export const folderEditor = new FolderEditorStore();
