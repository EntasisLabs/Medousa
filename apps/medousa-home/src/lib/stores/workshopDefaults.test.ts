import { beforeEach, expect, it, vi } from "vitest";
import { WorkshopDefaultsStore } from "./workshopDefaults.svelte";

const mocks = vi.hoisted(() => ({ get: vi.fn(), put: vi.fn(), status: vi.fn() }));
vi.mock("$lib/daemon", () => ({
  getEngineTuiDefaults: mocks.get,
  migrateGlobalTuiDefaultsToEngine: async () => false,
  putEngineTuiDefaults: mocks.put,
}));
vi.mock("$lib/messaging", () => ({
  boundedMessagingSecretStatus: mocks.status,
  messagingSaveSecret: vi.fn(),
  messagingClearSecret: vi.fn(),
}));
vi.mock("$lib/window", () => ({ isTauri: () => true }));

beforeEach(() => {
  vi.resetAllMocks();
  mocks.get.mockResolvedValue({ shellAgentToolsEnabled: false });
  mocks.put.mockResolvedValue(undefined);
});

it("loads and saves Shell settings while credential status is pending", async () => {
  let settle!: (status: null) => void;
  const status = new Promise<null>((resolve) => { settle = resolve; });
  mocks.status.mockReturnValue(status);
  const store = new WorkshopDefaultsStore();
  await store.load();
  expect(store.loaded).toBe(true);
  expect(store.credentialStatus).toBe("loading");
  store.draft.shellAgentToolsEnabled = true;
  await store.save();
  expect(mocks.put).toHaveBeenCalledWith(expect.objectContaining({ shellAgentToolsEnabled: true }));
  settle(null);
  await vi.waitFor(() => expect(store.credentialStatus).toBe("unavailable"));
});

it("blocks writes after a defaults read error and allows retry", async () => {
  mocks.get.mockRejectedValueOnce(new Error("unreadable defaults"));
  mocks.status.mockResolvedValue(false);
  const store = new WorkshopDefaultsStore();
  await store.load();
  expect(store.loadError).toBe("unreadable defaults");
  expect(store.loaded).toBe(false);
  await store.save();
  expect(mocks.put).not.toHaveBeenCalled();
  expect(mocks.status).not.toHaveBeenCalled();
  await store.load(true);
  expect(store.loadError).toBeNull();
  expect(store.loaded).toBe(true);
});
