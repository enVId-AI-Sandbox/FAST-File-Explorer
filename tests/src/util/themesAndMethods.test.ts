import { describe, expect, it } from "vitest";
import { makeTestSettings } from "../../helpers/uiTestHarness";
import { assertPerformanceTarget } from "../../helpers/strictHarness";
import { cacheRules, RULES_KEY } from "../../../src/util/cacheRules";
import { ALL_METHODS, METHOD_NAME, METHOD_NOTE, jobGroup, noteMethod } from "../../../src/util/methods";
import { THEMES } from "../../../src/util/themes";
import { viewLevelOf } from "../../../src/util/viewLevel";

describe("themes, copy methods, cacheRules & viewLevel invariants", () => {
  it("validates every built-in theme id, name and valid 4-color hex swatch", () => {
    const seen = new Set<string>();
    const hex = /^#[0-9a-f]{6}$/i;
    for (const theme of THEMES) {
      expect(seen.has(theme.id), `Duplicate theme id ${theme.id}`).toBe(false);
      seen.add(theme.id);
      expect(theme.name.trim().length).toBeGreaterThan(0);
      expect(theme.swatch).toHaveLength(4);
      for (const color of theme.swatch) {
        expect(color).toMatch(hex);
      }
    }
    expect(seen.has("win7-light")).toBe(true);
    expect(seen.has("win95-light")).toBe(true);
    expect(seen.has("mac-glass-dark")).toBe(true);
  });

  it("maps all copy methods, job groups and memoized method notes strictly", () => {
    for (const m of ALL_METHODS) {
      expect(METHOD_NAME[m].trim().length).toBeGreaterThan(0);
      expect(METHOD_NOTE[m].trim().length).toBeGreaterThan(0);
    }
    expect(jobGroup("delete", true)).toBe("Delete");
    expect(jobGroup("delete", false)).toContain("Trash");
    expect(jobGroup("compress", false)).toBe("Compress");
    expect(jobGroup("extract", false)).toBe("Unpack");
    expect(jobGroup("pack", false)).toContain("archive");
    expect(jobGroup("unknown", false)).toContain("Servers");

    let state = { lastMethods: {} as Record<string, { method: string; what: string }> };
    let writes = 0;
    const set = (p: typeof state) => {
      state = p;
      writes++;
    };
    noteMethod(() => state, set, "local", "robocopy", "SSD -> NAS");
    noteMethod(() => state, set, "local", "robocopy", "SSD -> NAS");
    expect(writes).toBe(1);
    noteMethod(() => state, set, "local", "rclone", "SSD -> NAS");
    expect(writes).toBe(2);
  });

  it("filters blank/non-string cacheRules and resolves per-folder viewLevel at high speed", () => {
    const s = makeTestSettings({
      advanced: {
        ...makeTestSettings().advanced,
        [RULES_KEY]: ["C:\\Temp", "", "   ", 42, "Z:\\"],
        "files.scope.view": "folder",
      },
    });
    expect(cacheRules(s)).toEqual(["C:\\Temp", "Z:\\"]);
    expect(cacheRules(null)).toEqual([]);

    expect(viewLevelOf(s, 3)).toBe(3);
    expect(viewLevelOf(s, null)).toBe(0);
    s.advanced["files.scope.view"] = "shared";
    s.appearance.viewLevel = 4;
    expect(viewLevelOf(s, 1)).toBe(4);

    assertPerformanceTarget("viewLevel.20k_resolve", 25, () => {
      let sum = 0;
      for (let i = 0; i < 20_000; i++) sum += viewLevelOf(s, i % 6);
      expect(sum).toBe(80_000);
    });
  });
});
