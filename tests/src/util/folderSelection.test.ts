import { beforeEach, describe, expect, it } from "vitest";
import { baseName, joinPath, parentPath } from "../../../src/util/path";
import {
  clearFolderSelections,
  getAllSelectedPaths,
  getFolderSelection,
  getOtherSelectionSummary,
  normSelectionDir,
  rememberFolderSelection,
  removeSelectedPaths,
  renameSelectedPath,
} from "../../../src/util/folderSelection";

describe("folderSelection", () => {
  beforeEach(() => {
    clearFolderSelections();
  });

  it("restores selection scoped strictly to each folder without leaking across folders", () => {
    rememberFolderSelection("C:\\Photos\\", ["a.jpg", "b.jpg"]);
    rememberFolderSelection("C:\\Docs", ["report.pdf"]);

    expect([...getFolderSelection("C:/Photos")]).toEqual(["a.jpg", "b.jpg"]);
    expect([...getFolderSelection("C:\\Docs")]).toEqual(["report.pdf"]);
    expect([...getFolderSelection("C:\\Music")]).toEqual([]);

    // Clearing one folder must not touch other folders.
    rememberFolderSelection("C:\\Photos", []);
    expect([...getFolderSelection("C:\\Photos")]).toEqual([]);
    expect([...getFolderSelection("C:\\Docs")]).toEqual(["report.pdf"]);
  });

  it("evicts oldest folder beyond 500 entries and preserves remote URI casing", () => {
    expect(normSelectionDir("mtp://Device/Internal storage/DCIM/")).toBe("mtp://Device/Internal storage/DCIM");
    for (let i = 0; i < 510; i++) {
      rememberFolderSelection(`/dir/${i}`, [`file-${i}`]);
    }
    expect([...getFolderSelection("/dir/0")]).toEqual([]);
    expect([...getFolderSelection("/dir/509")]).toEqual(["file-509"]);
  });

  it("maintains continuous cross-directory selection, summary, prune, and rename", () => {
    rememberFolderSelection("A:\\Videos", ["one.mp4", "two.mp4"]);
    rememberFolderSelection("A:\\Videos\\Sub", ["three.mp4"]);

    expect(getAllSelectedPaths(joinPath)).toEqual([
      "A:\\Videos\\one.mp4",
      "A:\\Videos\\two.mp4",
      "A:\\Videos\\Sub\\three.mp4",
    ]);
    expect(getOtherSelectionSummary("A:\\Videos")).toEqual({ otherCount: 1, otherDirs: 1 });
    expect(getOtherSelectionSummary("A:\\Videos\\Sub")).toEqual({ otherCount: 2, otherDirs: 1 });

    // Rename keeps item selected in its folder.
    expect(renameSelectedPath("A:\\Videos\\two.mp4", "A:\\Videos\\two-final.mp4", parentPath, baseName)).toBe(true);
    expect([...getFolderSelection("A:\\Videos")]).toEqual(["one.mp4", "two-final.mp4"]);

    // Completing an action (move/delete) removes acted-on paths across folders while keeping the rest.
    expect(removeSelectedPaths(["A:\\Videos\\one.mp4", "A:\\Videos\\Sub\\three.mp4"], parentPath, baseName)).toBe(true);
    expect(getAllSelectedPaths(joinPath)).toEqual(["A:\\Videos\\two-final.mp4"]);
    expect([...getFolderSelection("A:\\Videos\\Sub")]).toEqual([]);
  });
});
