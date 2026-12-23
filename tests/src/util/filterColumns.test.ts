import { describe, expect, it } from "vitest";
import type { FileEntry, Hit } from "../../../src/api";
import { NO_FILTER } from "../../../src/store";
import { DEFAULT_ORDER, hideColumn, moveColumn, moveColumnTo, normalizeSet, setFromLegacyWidths, showColumn } from "../../../src/util/columns";
import { applyFilter, facets, isFiltering, sortEntries } from "../../../src/util/filter";
import { mergeHits, rankHits } from "../../../src/util/searchHits";
import { emptyGroup, groupMatches, nameTest, parseSize } from "../../../src/util/selectGroup";

const entry = (name: string, opts: Partial<FileEntry> = {}): FileEntry => ({
  name,
  isDir: false,
  isSymlink: false,
  isHidden: false,
  size: 100,
  modified: 1_700_000_000_000,
  created: 1_700_000_000_000,
  ...opts,
});

describe("columns normalization and manipulation", () => {
  it("always keeps name first, deduplicates, and clamps column widths", () => {
    const normalized = normalizeSet({
      order: ["size", "name", "size", "unknown_col", "modified"],
      widths: { name: 99999, size: 5 },
    });
    expect(normalized.order).toEqual(["name", "size", "modified"]);
    expect(normalized.widths.name).toBe(1200);
    expect(normalized.widths.size).toBe(50);

    const legacy = setFromLegacyWidths({ name: 300, modified: 180 });
    expect(legacy.order).toEqual(DEFAULT_ORDER);
    expect(legacy.widths.name).toBe(300);

    const shown = showColumn(normalized, "type");
    expect(shown.order).toContain("type");
    expect(hideColumn(shown, "name").order[0]).toBe("name");
    expect(moveColumn(shown, "type", -1).order.indexOf("type")).toBe(2);
    expect(moveColumnTo(shown, "type", 1).order[1]).toBe("type");
  });
});

describe("filtering, sorting, facets, and group matching", () => {
  const sample: FileEntry[] = [
    entry("src", { isDir: true, size: 0 }),
    entry("file10.txt", { size: 500 }),
    entry("file2.txt", { size: 50 }),
    entry("photo.jpg", { size: 2_000_000 }),
  ];

  it("sorts naturally with folders first and builds extension/kind facets", () => {
    const sorted = sortEntries(sample, "name", true, true);
    expect(sorted.map((e) => e.name)).toEqual(["src", "file2.txt", "file10.txt", "photo.jpg"]);

    const f = facets(sample);
    expect(f.kinds.some(([k]) => k === "folder")).toBe(true);
    expect(f.extensions.some(([ext]) => ext === "txt")).toBe(true);
  });

  it("applies include and exclusion filters and Total-Commander group globs", () => {
    const filter = { ...NO_FILTER, text: "file", notText: "10" };
    expect(isFiltering(filter)).toBe(true);
    expect(applyFilter(sample, filter).map((e) => e.name)).toEqual(["file2.txt"]);

    const pred = nameTest("*.txt;*.jpg|photo*", false, false)!;
    expect(pred("file2.txt")).toBe(true);
    expect(pred("photo.jpg")).toBe(false);
    expect(parseSize("2 KB")).toBe(2048);

    const matched = groupMatches(sample, { ...emptyGroup, pattern: "*.txt", minSize: 100 });
    expect(matched?.map((e) => e.name)).toEqual(["file10.txt"]);
  });

  it("deduplicates and ranks streamed search hits", () => {
    const a: Hit = { score: 10, path: "C:\\a\\long_name.txt", name: "long_name.txt", isDir: false, size: 1, modified: 1 };
    const b: Hit = { score: 10, path: "C:\\a\\hi.txt", name: "hi.txt", isDir: false, size: 1, modified: 1 };
    expect(rankHits(b, a)).toBeLessThan(0);
    const merged = mergeHits([a], [a, b], 5);
    expect(merged.map((h) => h.name)).toEqual(["hi.txt", "long_name.txt"]);
  });
});
