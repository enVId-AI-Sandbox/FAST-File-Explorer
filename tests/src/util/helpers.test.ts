import { describe, expect, it } from "vitest";
import type { Settings } from "../../../src/api";
import { cacheRules, RULES_KEY } from "../../../src/util/cacheRules";
import { cachedFill, clearFolderFillCache } from "../../../src/util/folderFill";
import { isPerFolder, scopeKey, scopeOf, scopesSignature } from "../../../src/util/folderMemory";
import { isTooBig, stageRemote, tooBigMb } from "../../../src/util/stageRemote";
import { viewLevelOf } from "../../../src/util/viewLevel";

const mkSettings = (advMap: Record<string, unknown> = {}, viewLevel = 3): Settings =>
  ({
    appearance: { viewLevel },
    advanced: advMap,
  }) as unknown as Settings;

describe("folderMemory, viewLevel, cacheRules, and remote staging", () => {
  it("resolves per-folder vs shared memory scopes including legacy keys", () => {
    const def = mkSettings();
    expect(scopeOf(def, "sort")).toBe("folder");
    expect(scopeOf(def, "filter")).toBe("folder");
    expect(scopeOf(def, "columns")).toBe("folder");
    expect(scopeOf(def, "view")).toBe("shared");
    expect(isPerFolder(def, "view")).toBe(false);
    expect(scopesSignature(def)).toBe("fffs");

    const custom = mkSettings({
      [scopeKey("view")]: "folder",
      "files.perFolderView": false,
    });
    expect(scopeOf(custom, "sort")).toBe("shared");
    expect(scopeOf(custom, "view")).toBe("folder");
    expect(viewLevelOf(custom, 2)).toBe(2);
    expect(viewLevelOf(def, 2)).toBe(3);
  });

  it("extracts valid cache exclusion paths", () => {
    expect(cacheRules(null)).toEqual([]);
    expect(cacheRules(mkSettings({ [RULES_KEY]: ["C:\\Temp", "", 123, "D:\\Scratch"] }))).toEqual([
      "C:\\Temp",
      "D:\\Scratch",
    ]);
  });

  it("resolves remote staging modes and parses too-big error strings", () => {
    expect(stageRemote(mkSettings({ "clipboard.stageRemote": false }))).toEqual({ mode: "off" });
    expect(stageRemote(mkSettings({ "clipboard.stageRemote": "any" }))).toEqual({ mode: "any" });
    expect(stageRemote(mkSettings({ "clipboard.stageRemote": true, "clipboard.stageRemoteMb": 120 }))).toEqual({
      mode: "small",
      mb: 120,
    });
    expect(isTooBig("too-big-to-stage:250")).toBe(true);
    expect(tooBigMb("too-big-to-stage:250")).toBe(250);
  });

  it("tracks folder fill cache entries cleanly", () => {
    clearFolderFillCache();
    expect(cachedFill("A:\\Rust\\test")).toBeUndefined();
  });
});
