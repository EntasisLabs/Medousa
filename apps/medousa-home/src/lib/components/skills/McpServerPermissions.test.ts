/** @vitest-environment happy-dom */
import { expect, it } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import McpServerPermissions from "./McpServerPermissions.svelte";

it("preserves custom permissions until the user picks a preset", async () => {
  const target = document.createElement("div");
  let saved = ["external_read", "external_write"];
  const component = mount(McpServerPermissions, {
    target,
    props: {
      disabled: false,
      get effects() { return saved; },
      set effects(value: string[] | undefined) { saved = value ?? []; },
    },
  });
  try {
    flushSync();
    expect(target.textContent).toContain("custom permissions");
    expect(target.querySelector('[aria-pressed="true"]')).toBeNull();
    const choose = (label: string) => {
      const button = [...target.querySelectorAll("button")].find(
        (entry) => entry.querySelector("span")?.textContent === label,
      );
      button!.click();
      flushSync();
    };
    choose("Full access");
    expect(saved).toEqual(["external_read:allow", "external_write:allow", "external_side_effect:allow"]);
    choose("Ask before changes");
    expect(saved).toEqual(["external_read", "external_write:ask", "external_side_effect:ask"]);
    choose("Read only");
    expect(saved).toEqual(["external_read"]);
    choose("Default");
    expect(saved).toEqual(["external_read", "external_write", "external_side_effect"]);
  } finally {
    await unmount(component);
  }
});
