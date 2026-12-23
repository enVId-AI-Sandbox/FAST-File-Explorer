import { describe, expect, it } from "vitest";
import type { FileEntry } from "../../../src/api";
import { NO_FILTER } from "../../../src/store";
import { applyFilter, compareEntryNames, configureSort, facets, isFiltering, sortEntries, toSearchQuery } from "../../../src/util/filter";
import { assertMemoryCeiling, assertPerformanceTarget } from "../../helpers/strictHarness";

const e = (name: string, isDir = false, size = 10, modified = Date.now()): FileEntry => ({ name, isDir, size, modified } as FileEntry);
const list = [e("docs", true), e("a.png", false, 5), e("b.txt", false, 0), e("old.log", false, 200 * 1024 * 1024, 1000), e("backup.zip", false, 3 * 1024 * 1024)];
const names = (f: Partial<typeof NO_FILTER>) => applyFilter(list, { ...NO_FILTER, ...f }).map((x) => x.name);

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

describe("inverse filters", () => {
  it("is not a folder", () => expect(names({ notKinds: ["folder"] })).toEqual(["a.png", "b.txt", "old.log", "backup.zip"]));
  it("is not an image", () => expect(names({ notKinds: ["image"] })).not.toContain("a.png"));
  it("extension is not", () => expect(names({ notExtensions: ["txt", "log"] })).toEqual(["docs", "a.png", "backup.zip"]));
  it("name does not contain", () => expect(names({ notText: "BACK" })).not.toContain("backup.zip"));
  it("size is not (folders are not sized, so they stay)", () => {
    expect(names({ notSize: "empty" })).toEqual(["docs", "a.png", "old.log", "backup.zip"]);
    expect(names({ notSize: "large" })).not.toContain("old.log");
  });
  it("date is not", () => expect(names({ notModified: "older" })).not.toContain("old.log"));
  it("combines with the positive filters", () => expect(names({ kinds: ["archive", "code"], notExtensions: ["zip"] })).toEqual([]));
  it("counts as filtering", () => {
    expect(isFiltering(NO_FILTER)).toBe(false);
    expect(isFiltering({ ...NO_FILTER, notKinds: ["folder"] })).toBe(true);
    expect(isFiltering({ ...NO_FILTER, notSize: "small" })).toBe(true);
  });
});

describe("filter and natural sort behavior and performance budgets", () => {
  it("sorts naturally, places blanks accurately on extra columns, and translates toSearchQuery", () => {
    configureSort({ natural: true, caseSensitive: false });
    const items = [mk("item10.txt"), mk("dirA", { isDir: true }), mk("item2.txt")];
    const asc = sortEntries(items, "name", true, true);
    expect(asc.map((x) => x.name)).toEqual(["dirA", "item2.txt", "item10.txt"]);

    const extra = { kind: "number" as const, get: (item: FileEntry) => (item.name === "item10.txt" ? "10" : undefined) };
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

  it("compareEntryNames preserves natural numeric ordering, case parity, and Unicode fallback", () => {
    configureSort({ natural: true, caseSensitive: false });
    expect(compareEntryNames("file2.txt", "file10.txt")).toBeLessThan(0);
    expect(compareEntryNames("file01.txt", "file1.txt")).toBeGreaterThan(0);
    expect(compareEntryNames("Alpha", "beta")).toBeLessThan(0);
    expect(compareEntryNames("same", "same")).toBe(0);
    // Unicode fallback delegates cleanly to Intl.Collator (base sensitivity equates accents; distinct words stay antisymmetric).
    expect(compareEntryNames("café", "cafe")).toBe(0);
    const ab = compareEntryNames("über", "zebra");
    const ba = compareEntryNames("zebra", "über");
    expect(Math.sign(ab)).toBe(-Math.sign(ba));
    expect(ab).not.toBe(0);
    // Case-first flag flips case preference and accent sensitivity cleanly.
    configureSort({ natural: true, caseSensitive: true });
    expect(compareEntryNames("Alpha", "alpha")).toBeLessThan(0);
    expect(compareEntryNames("café", "cafe")).not.toBe(0);
    configureSort({ natural: true, caseSensitive: false });
  });

  it("fast common-prefix head-key natural sort matches exact compareEntryNames ordering across >256 items", () => {
    configureSort({ natural: true, caseSensitive: false });
    const samples = [
      ...Array.from({ length: 260 }, (_, i) => mk(`asset_${(i * 197) % 260}.txt`)),
      mk("asset_0.txt"),
      mk("asset_01.txt"),
      mk("asset_001.txt"),
      mk("asset_10000000000000.txt"),
      mk("asset_café.txt"),
      mk("asset_cafe.txt"),
      mk("asset_!bang.txt"),
      mk("asset_-dash.txt"),
    ];
    const fastAsc = sortEntries(samples, "name", true, true).map((x) => x.name);
    const exactAsc = samples.slice().sort((a, b) => compareEntryNames(a.name, b.name)).map((x) => x.name);
    expect(fastAsc).toEqual(exactAsc);

    const fastDesc = sortEntries(samples, "name", false, true).map((x) => x.name);
    const exactDesc = samples.slice().sort((a, b) => -compareEntryNames(a.name, b.name)).map((x) => x.name);
    expect(fastDesc).toEqual(exactDesc);
  });

  it("handles null modified timestamps cleanly with notModified 'older' and keeps rare extensions in 100k facets", () => {
    const nullDate = mk("unknown_date.txt", { modified: null });
    const oldDate = mk("old.txt", { modified: new Date(2000, 0, 1).getTime() });
    const kept = applyFilter([nullDate, oldDate], { ...NO_FILTER, notModified: "older" });
    expect(kept.map((x) => x.name)).toEqual(["unknown_date.txt"]);

    const corpus: FileEntry[] = Array.from({ length: 100_000 }, (_, i) => mk(`item_${i}.txt`));
    corpus[99_999] = mk("rare.pdf");
    const f = assertPerformanceTarget("filter.facets_100k_exact", 120, () => facets(corpus));
    expect(f.extensions.some(([x, c]) => x === "pdf" && c === 1)).toBe(true);
    expect(f.extensions.some(([x, c]) => x === "txt" && c === 99_999)).toBe(true);
  });
});
