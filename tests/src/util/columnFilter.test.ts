import { describe, expect, it } from "vitest";
import type { FileEntry } from "../../../src/api";
import { columnDef } from "../../../src/util/columns";
import { BLANK, applyColumnFilters, columnFacets, dateBucket, sizeBucket } from "../../../src/util/columnFilter";
import { assertPerformanceTarget } from "../../helpers/strictHarness";

const NOW = new Date("2026-12-10T14:00:00Z").getTime();

function item(name: string, size: number, modified: number, isDir = false): FileEntry {
  return { name, isDir, isSymlink: false, isHidden: false, size, modified, created: modified };
}

describe("columnFilter buckets, facets & multi-column filter perf", () => {
  it("classifies size and date buckets accurately including zero and negative bounds", () => {
    expect(sizeBucket(0)).toBe("Empty");
    expect(sizeBucket(-5)).toBe("Empty");
    expect(sizeBucket(4096)).toBe("Tiny (up to 16 KB)");
    expect(sizeBucket(500 * 1024)).toBe("Small (up to 1 MB)");
    expect(sizeBucket(50 * 1024 * 1024)).toBe("Medium (up to 128 MB)");
    expect(sizeBucket(512 * 1024 * 1024)).toBe("Large (up to 1 GB)");
    expect(sizeBucket(3 * 1024 ** 3)).toBe("Huge (over 1 GB)");

    expect(dateBucket(NOW, NOW)).toBe("Today");
    expect(dateBucket(NOW - 86_400_000, NOW)).toBe("Yesterday");
    expect(dateBucket(NOW - 400 * 86_400_000, NOW)).toBe("A long time ago");
  });

  it("computes facets and applies multi-column filters on 5,000 items within 80ms budget", () => {
    const entries: FileEntry[] = Array.from({ length: 5_000 }, (_, i) =>
      item(`file_${i}.${i % 2 === 0 ? "png" : "pdf"}`, i % 3 === 0 ? 0 : (i % 5 + 1) * 4096, NOW - (i % 10) * 86_400_000, i % 25 === 0),
    );
    const extra: Record<string, Record<string, string>> = {};
    const sizeDef = columnDef("size")!;
    const modDef = columnDef("modified")!;

    assertPerformanceTarget("columnFilter.5k_facets_and_filter", 80, () => {
      const facets = columnFacets(sizeDef, entries, extra, NOW);
      expect(facets.some(([label]) => label === BLANK)).toBe(true);
      const filtered = applyColumnFilters(
        entries,
        { size: ["Tiny (up to 16 KB)"], modified: ["Today"] },
        columnDef,
        extra,
        NOW,
      );
      expect(filtered.length).toBeGreaterThan(0);
      expect(columnFacets(modDef, filtered, extra, NOW)[0][0]).toBe("Today");
    });
  });
});
