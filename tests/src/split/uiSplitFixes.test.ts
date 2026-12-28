import { describe, expect, it } from "vitest";
import { zoneAt } from "../../../src/util/splitLayout";

describe("split-pane layout and tab-bar consistency guards", () => {
  it("removes the 75% max-width cap on split-leaf extra panes and matches tab-bar metrics", async () => {
    const nodeFs = "node:fs";
    const fs = await import(/* @vite-ignore */ nodeFs);
    const appCss = fs.readFileSync(new URL("../../../src/styles/app.css", import.meta.url), "utf8") as string;
    const splitTsx = fs.readFileSync(new URL("../../../src/components/Split.tsx", import.meta.url), "utf8") as string;

    expect(appCss).toMatch(/\.split-leaf\s*>\s*\.second-pane\s*\{[^}]*max-width:\s*none/);
    expect(appCss).toMatch(/\.pane-tabs\s*\{[^}]*min-height:\s*40px/);
    expect(appCss).toMatch(/\.split-main-tabs\s+\.tab-bar\s*\{[^}]*min-height:\s*40px/);
    expect(appCss).toMatch(/\.pane-tab\s*\{[^}]*height:\s*var\(--tab-height,\s*34px\)/);
    expect(appCss).toMatch(/\.split-leaf\[data-merge\]::after\s*\{[^}]*content:\s*"Add tab to this pane"/);
    // Single-leaf preview must hide emptied panes instead of stacking both at inset: 0.
    expect(splitTsx).toContain("slot === shownBase.tree ? { inset: 0 } : { display: \"none\" }");
  });

  it("treats the broad center of a pane as a merge zone to add a tab to that pane", () => {
    const rects = { 0: { left: 0, top: 0, width: 500, height: 400 } };
    const can = { split: () => true, merge: () => true };
    expect(zoneAt(250, 200, rects, can)).toEqual({ target: 0, side: "merge" });
    expect(zoneAt(125, 125, rects, can)).toEqual({ target: 0, side: "merge" });
    expect(zoneAt(20, 200, rects, can)).toEqual({ target: 0, side: "left" });
    expect(zoneAt(480, 200, rects, can)).toEqual({ target: 0, side: "right" });
  });
});
