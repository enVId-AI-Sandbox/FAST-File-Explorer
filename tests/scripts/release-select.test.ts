import { describe, expect, it } from "vitest";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  collectInstallerFiles,
  computeUniqueMode,
  findVersionMeta,
  formatDisplayVersion,
  pickFallbackCandidates,
  pickLatestForPlatform,
  PLATFORMS,
} from "../../scripts/release-select.mjs";

describe("release-select", () => {
  it("formats display versions matching existing release tag conventions", () => {
    expect(formatDisplayVersion("44.10.0")).toBe("44.10");
    expect(formatDisplayVersion("44.9.1")).toBe("44.9.1");
    expect(formatDisplayVersion("0.37.12")).toBe("0.37.12");
  });

  it("keeps all 8 updater artifact names intact", () => {
    expect(PLATFORMS.map((p) => p.artifact)).toEqual([
      "fast-file-explorer-build-linux-x64",
      "fast-file-explorer-build-windows-x64",
      "fast-file-explorer-build-macos-arm64",
      "fast-file-explorer-build-macos-x64",
      "fast-file-explorer-build-windows-arm64",
      "fast-file-explorer-build-linux-arm64",
      "fast-file-explorer-android",
      "fast-file-explorer-ios-unsigned",
    ]);
  });

  it("picks unique mode when majority agrees and excludes mismatched platforms", () => {
    const result = computeUniqueMode([
      { platform: "windows-x64", version: "44.10.0", files: ["a.exe"], source: "current" },
      { platform: "linux-x64", version: "44.10.0", files: ["b.AppImage"], source: "current" },
      { platform: "macos-arm64", version: "44.10.0", files: ["c.dmg"], source: "fallback" },
      { platform: "android", version: "44.9.0", files: ["d.apk"], source: "fallback" },
    ]);

    expect(result.reason).toBe("ok");
    expect(result.mode).toBe("44.10.0");
    expect(result.displayVersion).toBe("44.10");
    expect(result.tag).toBe("v44.10");
    expect(result.matching.map((m) => m.platform)).toEqual([
      "windows-x64",
      "linux-x64",
      "macos-arm64",
    ]);
    expect(result.excluded.map((e) => e.platform)).toEqual(["android"]);
  });

  it("refuses to publish on a tie or when all platform versions differ", () => {
    const twoWayTie = computeUniqueMode([
      { platform: "windows-x64", version: "44.10.0", files: ["a.exe"] },
      { platform: "linux-x64", version: "44.10.0", files: ["b.AppImage"] },
      { platform: "macos-arm64", version: "44.9.0", files: ["c.dmg"] },
      { platform: "macos-x64", version: "44.9.0", files: ["d.dmg"] },
    ]);
    expect(twoWayTie.mode).toBeNull();
    expect(twoWayTie.reason).toBe("tie");

    const allDifferent = computeUniqueMode([
      { platform: "windows-x64", version: "44.10.0", files: ["a.exe"] },
      { platform: "linux-x64", version: "44.9.0", files: ["b.AppImage"] },
      { platform: "macos-arm64", version: "44.8.0", files: ["c.dmg"] },
    ]);
    expect(allDifferent.mode).toBeNull();
    expect(allDifferent.reason).toBe("tie");

    const empty = computeUniqueMode([]);
    expect(empty.mode).toBeNull();
    expect(empty.reason).toBe("empty");
  });

  it("filters out expired artifacts, current run ID, and sorts fallback candidates newest first", () => {
    const candidates = pickFallbackCandidates(
      [
        {
          id: 1,
          name: "fast-file-explorer-build-windows-x64",
          expired: true,
          created_at: "2026-12-13T10:00:00Z",
          workflow_run: { id: 10, head_branch: "main" },
        },
        {
          id: 2,
          name: "fast-file-explorer-build-windows-x64",
          expired: false,
          created_at: "2026-12-13T12:00:00Z",
          workflow_run: { id: 99, head_branch: "main" },
        },
        {
          id: 3,
          name: "fast-file-explorer-build-windows-x64",
          expired: false,
          created_at: "2026-12-13T09:00:00Z",
          workflow_run: { id: 11, head_branch: "feature/v44.10" },
        },
        {
          id: 4,
          name: "fast-file-explorer-build-windows-x64",
          expired: false,
          created_at: "2026-12-13T11:00:00Z",
          workflow_run: { id: 12, head_branch: "main" },
        },
      ],
      { artifactName: "fast-file-explorer-build-windows-x64", excludeRunId: 99 },
    );

    expect(candidates.map((c) => c.id)).toEqual([4, 3]);
  });

  it("collects only installer extensions and ignores version.json", () => {
    const dir = mkdtempSync(join(tmpdir(), "fast-release-select-"));
    mkdirSync(join(dir, "nested"));
    writeFileSync(join(dir, "version.json"), JSON.stringify({ version: "44.10.0" }));
    writeFileSync(join(dir, "FAST.exe"), "x");
    writeFileSync(join(dir, "nested", "FAST.AppImage"), "y");
    writeFileSync(join(dir, "nested", "debug.pdb"), "z");

    const files = collectInstallerFiles(dir);
    expect(files.length).toBe(2);
    expect(findVersionMeta(dir)?.version).toBe("44.10.0");

    const latest = pickLatestForPlatform([
      { version: "44.9.0", files: ["old.exe"], source: "fallback" },
      { version: "44.10.0", files: ["new.exe"], source: "current" },
    ]);
    expect(latest?.version).toBe("44.10.0");
  });
});
