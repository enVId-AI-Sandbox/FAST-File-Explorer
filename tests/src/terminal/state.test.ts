import { describe, expect, it } from "vitest";
import { parseSaved } from "../../../src/terminal/state";

describe("terminal state saved session sanitization", () => {
  it("falls back safely on null, non-JSON, and structurally broken payloads", () => {
    for (const raw of [null, "", "{broken", "[]", "123", JSON.stringify({ open: true, tabs: "not-array" })]) {
      expect(parseSaved(raw)).toEqual({ open: false, active: null, tabs: [] });
    }
  });

  it("keeps valid tabs while filtering out malformed or panelless tab records", () => {
    const raw = JSON.stringify({
      open: true,
      active: "t-ok",
      tabs: [
        null,
        { id: 42, active: "p1", panes: [{ id: "p1", sid: null, title: "cmd", cwd: "C:\\", elevated: false }] },
        { id: "empty-panes", active: "p0", panes: [] },
        { id: "t-ok", active: "p1", panes: [{ id: "p1", sid: "s1", title: "pwsh", cwd: "A:\\Work", elevated: false }] },
      ],
    });
    const parsed = parseSaved(raw);
    expect(parsed.open).toBe(true);
    expect(parsed.active).toBe("t-ok");
    expect(parsed.tabs.map((t) => t.id)).toEqual(["t-ok"]);
  });
});
