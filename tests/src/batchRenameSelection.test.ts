import { describe, expect, it } from "vitest";
import type { Listing } from "../../src/api";
import { patchListingRenames } from "../../src/util/listingPatch";

const mkListing = (path: string, names: string[]): Listing => ({
  path,
  parent: null,
  cached: false,
  entries: names.map((name) => ({
    name,
    isDir: false,
    isSymlink: false,
    isHidden: false,
    size: 10,
    modified: 1,
    created: 1,
  })),
});

describe("patchListingRenames", () => {
  it("applies chain renames simultaneously without collapsing entries", () => {
    const start = mkListing("C:\\Docs", ["a.txt", "b.txt", "c.txt", "keep.txt"]);
    const next = patchListingRenames(start, [
      { from: "C:\\Docs\\a.txt", to: "C:\\Docs\\b.txt" },
      { from: "C:\\Docs\\b.txt", to: "C:\\Docs\\c.txt" },
      { from: "C:\\Docs\\c.txt", to: "C:\\Docs\\d.txt" },
    ]);
    expect(next.entries.map((e) => e.name)).toEqual(["b.txt", "c.txt", "d.txt", "keep.txt"]);
  });

  it("applies swap renames simultaneously", () => {
    const start = mkListing("/tmp/files", ["one.png", "two.png"]);
    const next = patchListingRenames(start, [
      { from: "/tmp/files/one.png", to: "/tmp/files/two.png" },
      { from: "/tmp/files/two.png", to: "/tmp/files/one.png" },
    ]);
    expect(next.entries.map((e) => e.name)).toEqual(["two.png", "one.png"]);
  });

  it("matches case-insensitively on Windows paths", () => {
    const start = mkListing("C:\\Docs", ["OLD.TXT"]);
    const next = patchListingRenames(start, [{ from: "C:\\Docs\\old.txt", to: "C:\\Docs\\new.txt" }]);
    expect(next.entries.map((e) => e.name)).toEqual(["new.txt"]);
  });
});
