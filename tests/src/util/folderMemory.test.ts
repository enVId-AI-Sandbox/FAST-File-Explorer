import { describe, expect, it } from "vitest";
import { makeTestSettings } from "../../helpers/uiTestHarness";
import { assertPerformanceTarget } from "../../helpers/strictHarness";
import { MEMORY_ASPECTS, isPerFolder, scopeKey, scopeOf, scopesSignature } from "../../../src/util/folderMemory";

describe("folderMemory per-folder vs shared aspect scoping", () => {
  it("resolves explicit per-aspect choices and legacy fallbacks consistently", () => {
    const base = makeTestSettings();
    expect(scopeOf(base, "sort")).toBe("folder");
    expect(scopeOf(base, "filter")).toBe("folder");
    expect(scopeOf(base, "columns")).toBe("folder");
    expect(scopeOf(base, "view")).toBe("shared");
    expect(scopesSignature(base)).toBe("fffs");

    base.advanced[scopeKey("view")] = "folder";
    expect(isPerFolder(base, "view")).toBe(true);
    expect(scopesSignature(base)).toBe("ffff");

    const legacy = makeTestSettings({
      advanced: {
        ...base.advanced,
        [scopeKey("sort")]: undefined,
        "files.perFolderView": false,
      },
    });
    expect(scopeOf(legacy, "sort")).toBe("shared");
    for (const aspect of MEMORY_ASPECTS) {
      expect(["shared", "folder"]).toContain(scopeOf(legacy, aspect));
    }
  });

  it("evaluates 10,000 scope signatures within 60ms perf budget", () => {
    const s = makeTestSettings();
    let ok = 0;
    assertPerformanceTarget("folderMemory.10k_signatures", 60, () => {
      for (let i = 0; i < 10_000; i++) {
        if (scopesSignature(s) === "fffs") ok++;
      }
    });
    expect(ok).toBe(10_000);
  });
});
