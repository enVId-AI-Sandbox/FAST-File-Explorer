import { describe, expect, it, vi } from "vitest";
import type { CacheEntry } from "../../../src/api";
import {
  StorageActivityStore,
  describeClearCache,
  formatBytesRate,
  formatItemsRate,
  formatWritesRate,
  pushCacheSample,
} from "../../../src/util/storageActivity";

const makeRow = (overrides: Partial<CacheEntry> = {}): CacheEntry => ({
  id: "index",
  label: "Search index",
  description: "Names of files on your drives.",
  diskBytes: 1000,
  memoryBytes: 2000,
  items: 100,
  rebuildable: true,
  active: false,
  ...overrides,
});

describe("storageActivity rates & cell-granular store", () => {
  it("formats byte and item write rates in appropriate units", () => {
    expect(formatBytesRate(0)).toBe("0 B/s");
    expect(formatBytesRate(512)).toBe("512 B/s");
    expect(formatBytesRate(2500)).toBe("2.50 KB/s");
    expect(formatBytesRate(5_200_000)).toBe("5.20 MB/s");

    expect(formatItemsRate(0)).toBe("0 items/s");
    expect(formatItemsRate(1)).toBe("1 item/s");
    expect(formatItemsRate(0.25)).toBe("15 items/min");
    expect(formatItemsRate(4520)).toBe("4,520 items/s");

    expect(formatWritesRate(0)).toBe("0 writes/min");
    expect(formatWritesRate(1)).toBe("1 write/min");
    expect(formatWritesRate(24)).toBe("24 writes/min");
  });

  it("computes positive per-second rates and clamps drops (such as Clear) to zero", () => {
    const s1 = pushCacheSample(undefined, makeRow({ diskBytes: 1000, memoryBytes: 2000, items: 100, active: true }), 1000);
    const s2 = pushCacheSample(s1, makeRow({ diskBytes: 3000, memoryBytes: 6000, items: 300, active: true }), 2000);
    expect(s2.diskRate).toBe(2000);
    expect(s2.memoryRate).toBe(4000);
    expect(s2.itemsRate).toBe(200);
    expect(s2.diskHistory).toEqual([0, 2000]);

    const cleared = pushCacheSample(s2, makeRow({ diskBytes: 0, memoryBytes: 0, items: 0, active: false }), 3000);
    expect(cleared.diskRate).toBe(0);
    expect(cleared.memoryRate).toBe(0);
    expect(cleared.itemsRate).toBe(0);
  });

  it("tracks live scanItems and scanBytes during background index rebuilds before commit", () => {
    const s1 = pushCacheSample(
      undefined,
      makeRow({ diskBytes: 389_000_000, memoryBytes: 540_000_000, items: 4_460_119, active: true, scanItems: 10_000, scanBytes: 500_000 }),
      1000,
    );
    const s2 = pushCacheSample(
      s1,
      makeRow({ diskBytes: 389_000_000, memoryBytes: 540_000_000, items: 4_460_119, active: true, scanItems: 60_000, scanBytes: 3_000_000 }),
      2000,
    );
    expect(s2.itemsRate).toBe(50_000);
    expect(s2.memoryRate).toBe(2_500_000);
    expect(s2.diskRate).toBe(0);
  });

  it("notifies only the exact changed column cell and row activity without touching unrelated cells", () => {
    const store = new StorageActivityStore();
    store.setAll(
      [
        makeRow({ id: "index", diskBytes: 1000, memoryBytes: 2000, items: 100 }),
        makeRow({ id: "thumbnails", label: "Thumbnails", diskBytes: 500, memoryBytes: 0, items: 10 }),
      ],
      1000,
    );

    const onIndexDisk = vi.fn();
    const onIndexMem = vi.fn();
    const onIndexItems = vi.fn();
    const onThumbItems = vi.fn();
    const onIndexActivity = vi.fn();

    store.subscribeCell("index", "disk", onIndexDisk);
    store.subscribeCell("index", "memory", onIndexMem);
    store.subscribeCell("index", "items", onIndexItems);
    store.subscribeCell("thumbnails", "items", onThumbItems);
    store.subscribeActivity("index", onIndexActivity);

    // Only index.items increases (disk & memory unchanged, thumbnails untouched).
    store.applyUpdates([makeRow({ id: "index", diskBytes: 1000, memoryBytes: 2000, items: 600, active: true })], 2000);

    expect(onIndexItems).toHaveBeenCalledTimes(1);
    expect(onIndexActivity).toHaveBeenCalledTimes(1);
    expect(onIndexDisk).not.toHaveBeenCalled();
    expect(onIndexMem).not.toHaveBeenCalled();
    expect(onThumbItems).not.toHaveBeenCalled();
    expect(store.getCellSnapshot("index", "items").rate).toBe(500);

    store.applyUpdates([makeRow({ id: "index", diskBytes: 1000, memoryBytes: 2000, items: 1600, active: true })], 3000);
    expect(onIndexItems).toHaveBeenCalledTimes(2);
    expect(onIndexDisk).not.toHaveBeenCalled();
    expect(onIndexMem).not.toHaveBeenCalled();
    expect(onThumbItems).not.toHaveBeenCalled();
    expect(store.getCellSnapshot("index", "items").rate).toBe(1000);
  });

  it("describes which cache will be cleared and what clearing it does", () => {
    const idxInfo = describeClearCache(makeRow({ id: "index", diskBytes: 1000, memoryBytes: 2000, items: 400 }));
    expect(idxInfo.title).toContain("search index");
    expect(idxInfo.target).toContain("Search index");
    expect(idxInfo.target).toContain("400 items");
    expect(idxInfo.effect).toMatch(/search/i);

    const allInfo = describeClearCache(null, { diskBytes: 5000, memoryBytes: 1000 });
    expect(allInfo.title).toContain("Clear all caches");
    expect(allInfo.effect).toMatch(/kept/i);
  });

  it("keeps graph toggles available for every section and tracks write frequency & peak rates", () => {
    const store = new StorageActivityStore();
    store.setAll([makeRow({ id: "thumbnails", label: "Thumbnails", writeCount: 2 })], 1000);
    const snap0 = store.getActivitySnapshot("thumbnails");
    expect(snap0.visible).toBe(true);
    expect(snap0.totalWrites).toBe(2);

    store.applyUpdates(
      [makeRow({ id: "thumbnails", label: "Thumbnails", diskBytes: 3000, writeCount: 5 })],
      2000,
    );
    const snap1 = store.getActivitySnapshot("thumbnails");
    expect(snap1.writesRate).toBe(180);
    expect(snap1.totalWrites).toBe(5);
    expect(snap1.diskPeak).toBe(2000);
  });
});
