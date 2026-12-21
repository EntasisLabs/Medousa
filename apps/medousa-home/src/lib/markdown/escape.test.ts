import { describe, expect, it } from "vitest";
import { escapeAttr, escapeHtml } from "./escape";

describe("shared HTML escaping", () => {
  it("preserves the existing text and attribute contexts", () => {
    const input = `&<>"' &amp;`;
    expect(escapeHtml(input)).toBe(`&amp;&lt;&gt;&quot;' &amp;amp;`);
    expect(escapeAttr(input)).toBe("&amp;&lt;&gt;&quot;&#39; &amp;amp;");
  });
});
