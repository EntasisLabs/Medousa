/** @vitest-environment happy-dom */
import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  disk: {} as Record<string, string>,
  listFolders: vi.fn(),
  registerFolder: vi.fn(),
  indexFolder: vi.fn(),
}));

function digest(text: string) {
  return `sha256:${text}`;
}

vi.mock("$lib/daemon/daemonEventStream", () => ({
  openDaemonEventStream: vi.fn(async () => ({ close: vi.fn(), closed: false })),
}));
vi.mock("$lib/daemon/folders", () => {
  class FolderRequestError extends Error {
    constructor(message: string, readonly status: number | null) { super(message); }
  }
  return {
    FolderRequestError,
    ...api,
    forgetFolder: vi.fn(),
    listFolderTree: vi.fn(async () => ({ entries: [], truncated: false })),
    readFolderFile: vi.fn(async (_id: string, path: string) => {
      const content = api.disk[path];
      if (content === undefined) throw new FolderRequestError("missing", 404);
      const line_ending = /\r\n/.test(content) ? (/(^|[^\r])\n/.test(content) ? "mixed" : "crlf") : "lf";
      return { content, digest: digest(content), encoding: "utf-8", line_ending, readonly: false };
    }),
    writeFolderFile: vi.fn(async (_id: string, request: { path: string; content: string; expected_digest: string }) => {
      if (digest(api.disk[request.path] ?? "") !== request.expected_digest) throw new FolderRequestError("conflict", 409);
      api.disk[request.path] = request.content;
      return { digest: digest(request.content) };
    }),
    createFolderEntry: vi.fn(async (_id: string, request: { path: string; content: string }) => {
      if (api.disk[request.path] !== undefined) throw new FolderRequestError("exists", 409);
      api.disk[request.path] = request.content ?? "";
      return { path: request.path };
    }),
    moveFolderEntry: vi.fn(async (_id: string, { path, destination }: { path: string; destination: string }) => {
      api.disk[destination] = api.disk[path]!;
      delete api.disk[path];
      return { path: destination };
    }),
    trashFolderEntry: vi.fn(async (_id: string, path: string) => { delete api.disk[path]; }),
  };
});

import { FolderRequestError } from "$lib/daemon/folders";
import { FolderEditorStore } from "./folderEditor.svelte";

const root = { id: "f", path: "/work", label: "work", git: false };
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

async function opened(text: string) {
  api.disk = { "a.txt": text };
  const store = new FolderEditorStore();
  await store.openFolder("/work");
  return { store, file: await store.openFile("f", "a.txt") };
}

beforeEach(() => {
  localStorage.clear();
  api.listFolders.mockResolvedValue([root]);
  api.registerFolder.mockResolvedValue(root);
  api.indexFolder.mockResolvedValue({ paths: ["a.txt"], truncated: false });
});

describe("folder editor", () => {
  it("saves straight to disk", async () => {
    const { store, file } = await opened("one");
    store.edit(file.id, "two");
    expect(store.dirty(file)).toBe(true);
    expect(await store.save(file)).toBe(true);
    expect(api.disk["a.txt"]).toBe("two");
    expect(store.dirty(file)).toBe(false);
  });

  it("reloads clean files and asks about edited ones", async () => {
    const { store, file } = await opened("one");
    const change = { reset: false, changes: [{ path: "a.txt", kind: "changed" as const }] };
    api.disk["a.txt"] = "outside";
    store.applyChanges("f", change);
    await settle();
    expect(file.draft).toBe("outside");

    store.edit(file.id, "mine");
    api.disk["a.txt"] = "theirs";
    store.applyChanges("f", change);
    await settle();
    expect(file.draft).toBe("mine");
    expect(file.changed).toMatchObject({ content: "theirs" });
    expect(await store.save(file)).toBe(false);
    expect(api.disk["a.txt"]).toBe("theirs");

    store.keepMine(file);
    expect(await store.save(file)).toBe(true);
    expect(api.disk["a.txt"]).toBe("mine");
  });

  it("shows the conflict when a save is refused", async () => {
    const { store, file } = await opened("one");
    store.edit(file.id, "mine");
    api.disk["a.txt"] = "theirs";
    expect(await store.save(file)).toBe(false);
    expect(file.changed).toMatchObject({ content: "theirs" });
    expect(file.error).toBeNull();
    store.reload(file);
    expect(file.draft).toBe("theirs");
  });

  it("can restore a file deleted outside the editor", async () => {
    const { store, file } = await opened("one");
    delete api.disk["a.txt"];
    store.applyChanges("f", { reset: true, changes: [] });
    await settle();
    expect(file.changed).toBe("removed");
    store.keepMine(file);
    expect(await store.save(file)).toBe(true);
    await settle();
    expect(api.disk["a.txt"]).toBe("one");
    expect(file.disk?.digest).toBe(digest("one"));
  });

  it("keeps mixed line endings on lines that did not change", async () => {
    const { store, file } = await opened("a\r\nb\nc\r\nd");
    expect(store.dirty(file)).toBe(false);
    store.edit(file.id, "a\nb\nnew\nc\nd");
    await store.save(file);
    expect(api.disk["a.txt"]).toBe("a\r\nb\nnew\nc\r\nd");
  });

  it("gives an untitled buffer a place and keeps its text", async () => {
    const { store } = await opened("one");
    store.newFile();
    const file = store.active!;
    store.edit(file.id, "draft");
    expect(await store.save(file)).toBe(false);
    expect(store.saveAs).toBe(file.id);
    await store.saveUntitled(file, "f", "new.txt");
    expect(api.disk["new.txt"]).toBe("draft");
    store.edit(file.id, "more");
    expect(await store.save(file)).toBe(true);
    expect(api.disk["new.txt"]).toBe("more");
  });

  it("renames open files with their unsaved text", async () => {
    const { store, file } = await opened("one");
    store.edit(file.id, "two");
    await store.rename("f", "a.txt", "b.txt");
    await settle();
    expect(file).toMatchObject({ path: "b.txt", draft: "two", changed: null });
    await expect(store.trash("f", "b.txt")).rejects.toThrow("unsaved");
  });

  it("autosaves after a delay and stops at a conflict", async () => {
    const { store, file } = await opened("one");
    vi.useFakeTimers();
    try {
      store.setAutosave("delay");
      store.edit(file.id, "two");
      await vi.advanceTimersByTimeAsync(1_000);
      expect(api.disk["a.txt"]).toBe("two");
      api.disk["a.txt"] = "theirs";
      store.edit(file.id, "three");
      await vi.advanceTimersByTimeAsync(5_000);
      expect(api.disk["a.txt"]).toBe("theirs");
      expect(file.changed).toMatchObject({ content: "theirs" });
    } finally {
      vi.useRealTimers();
    }
  });

  it("opens known folders for people who cannot add them", async () => {
    const store = new FolderEditorStore();
    api.registerFolder.mockRejectedValue(new FolderRequestError("forbidden", 403));
    expect(await store.openFolder("/work", root)).toBe(true);
    expect(await store.openFolder("/other")).toBe(false);
    expect(store.open.map((entry) => entry.id)).toEqual(["f"]);
  });

  it("drops everything when the workshop changes", async () => {
    const { store, file } = await opened("one");
    const late = store.pull(file);
    store.resetForWorkshopSwitch();
    await late;
    expect(store.files).toEqual([]);
    expect(store.openIds).toEqual([]);
  });
});
