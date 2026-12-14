import { describe, expect, it } from "vitest";
import type { FileEntry } from "../api";
import { NO_FILTER } from "../store";
import { applyFilter, configureSort, facets, sortEntries, toSearchQuery } from "./filter";
import { assertMemoryCeiling, assertPerformanceTarget } from "../test/strictHarness";

const mk = (name: string, opts: Partial<FileEntry> = {}): FileEntry => ({
  name,
  isDir: false,
  isSymlink: false,
  isHidden: false,
  size: 100,
  modified: 1_700_000_000_000,
  created: 1_700_000_000_000,
  ...opts,
});

describe("filter and natural sort behavior and performance budgets", () => {
  it("sorts naturally, places blanks accurately on extra columns, and translates toSearchQuery", () => {
    configureSort({ natural: true, caseSensitive: false });
    const items = [mk("item10.txt"), mk("dirA", { isDir: true }), mk("item2.txt")];
    const asc = sortEntries(items, "name", true, true);
    expect(asc.map((x) => x.name)).toEqual(["dirA", "item2.txt", "item10.txt"]);

    const extra = { kind: "number" as const, get: (e: FileEntry) => (e.name === "item10.txt" ? "10" : undefined) };
    const extraAsc = sortEntries([mk("item2.txt"), mk("item10.txt")], "name", true, false, extra);
    expect(extraAsc.map((x) => x.name)).toEqual(["item10.txt", "item2.txt"]);

    const filtered = applyFilter(
      [mk("keep.rs", { size: 512 }), mk("skip.log", { size: 512 }), mk("empty.txt", { size: 0 })],
      { ...NO_FILTER, notText: "skip", notSize: "empty" },
    );
    expect(filtered.map((x) => x.name)).toEqual(["keep.rs"]);

    expect(toSearchQuery({ ...NO_FILTER, text: "report", kinds: ["folder"], size: "medium" })).toContain("type:folder");
    expect(facets([mk("a.txt"), mk("b.txt"), mk("dir", { isDir: true })]).extensions[0]).toEqual(["txt", 2]);
  });

  it("sorts and filters 5,000 entries and extracts facets inside tight CPU and memory budgets", () => {
    const corpus: FileEntry[] = Array.from({ length: 5_000 }, (_, i) =>
      mk(`file_${i}.${i % 4 === 0 ? "png" : "rs"}`, { size: (i * 97) % 2_000_000, isDir: i % 11 === 0 }),
    );
    assertPerformanceTarget("filter.sort_filter_facets_5k", 90, () =>
      assertMemoryCeiling("filter.5k_heap", 16, () => {
        const sorted = sortEntries(corpus, "size", false, true);
        const filtered = applyFilter(sorted, { ...NO_FILTER, extensions: ["rs"], notText: "99" });
        const summary = facets(filtered);
        expect(filtered.length).toBeGreaterThan(2_000);
        expect(summary.kinds.length).toBeGreaterThan(0);
      }),
    );
  });
});
