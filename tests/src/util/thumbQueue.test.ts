import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  _resetThumbQueueForTest,
  bumpThumbGeneration,
  enqueueThumbJob,
  getCachedThumb,
  pruneThumbsOutsideFrontier,
  rememberThumb,
  setScrollingFast,
  setThumbCacheSize,
  setThumbParallelism,
  setViewportRange,
  thumbDirDepth,
  trimThumbCache,
} from "../../../src/util/thumbQueue";

describe("thumbQueue", () => {
  beforeEach(() => {
    vi.stubGlobal("URL", {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: vi.fn(),
    });
    _resetThumbQueueForTest();
  });

  it("prioritizes viewport center rows non-sequentially ahead of offscreen or earlier rows", async () => {
    setThumbParallelism(1);
    setViewportRange(40, 50);

    const ran: string[] = [];
    let releaseFirst!: () => void;
    // Occupy the single running slot first so subsequent enqueued jobs wait in queue.
    enqueueThumbJob({
      key: "blocker",
      rowIndex: 45,
      run: () => new Promise<void>((res) => { releaseFirst = () => { ran.push("blocker"); res(); }; }),
    });

    enqueueThumbJob({ key: "row-10", rowIndex: 10, run: async () => { ran.push("row-10"); } });
    enqueueThumbJob({ key: "row-45", rowIndex: 45, run: async () => { ran.push("row-45"); } });
    enqueueThumbJob({ key: "row-48", rowIndex: 48, run: async () => { ran.push("row-48"); } });
    enqueueThumbJob({ key: "row-41", rowIndex: 41, run: async () => { ran.push("row-41"); } });

    releaseFirst();
    await vi.waitFor(() => expect(ran.length).toBeGreaterThanOrEqual(4));
    // row-10 is pruned by setViewportRange(40, 50) (margin=6 -> range [34, 56])? No, setViewportRange was called before enqueue;
    // Center is 45, so row-45 runs right after blocker, then row-48 (dist 3), then row-41 (dist 4), then row-10 (dist 35).
    expect(ran.slice(0, 4)).toEqual(["blocker", "row-45", "row-48", "row-41"]);
  });

  it("bursts up to parallelism slots immediately without serial timers", () => {
    setThumbParallelism(6);
    setViewportRange(0, 20);
    let active = 0;
    let peak = 0;
    const resolvers: Array<() => void> = [];
    for (let i = 0; i < 6; i++) {
      enqueueThumbJob({
        key: `k-${i}`,
        rowIndex: i,
        run: () => {
          active += 1;
          peak = Math.max(peak, active);
          return new Promise<void>((res) => {
            resolvers.push(() => {
              active -= 1;
              res();
            });
          });
        },
      });
    }
    expect(peak).toBe(6);
    resolvers.forEach((r) => r());
  });

  it("reuses larger decoded thumbnails for smaller requested sizes and honors up to 25k cache entries", () => {
    setThumbCacheSize(25_000);
    rememberThumb("C:/photo.jpg", 123, 256, 10, "blob:large");
    expect(getCachedThumb("C:/photo.jpg", 123, 64, 10)).toBe("blob:large");
    expect(getCachedThumb("C:/photo.jpg", 123, 256, 10)).toBe("blob:large");
    // A larger request (512) must NOT reuse a smaller 256 thumbnail.
    expect(getCachedThumb("C:/photo.jpg", 123, 512, 10)).toBeUndefined();
  });

  it("pauses queued work during fast flings and discards stale generations on navigation", async () => {
    setThumbParallelism(2);
    setViewportRange(0, 10);
    setScrollingFast(true);
    const ran: string[] = [];
    enqueueThumbJob({ key: "a", rowIndex: 1, run: async () => { ran.push("a"); } });
    await Promise.resolve();
    expect(ran).toEqual([]);

    bumpThumbGeneration();
    setScrollingFast(false);
    await Promise.resolve();
    // "a" belonged to old generation and was cleared on navigation.
    expect(ran).toEqual([]);
  });

  it("evicts decoded blob URLs down to keep limit and supports 0-entry barebones cap", () => {
    setThumbCacheSize(100);
    rememberThumb("C:/a.jpg", 1, 64, 10, "blob:a");
    rememberThumb("C:/b.jpg", 1, 64, 10, "blob:b");
    rememberThumb("C:/c.jpg", 1, 64, 10, "blob:c");
    trimThumbCache(1);
    expect(getCachedThumb("C:/a.jpg", 1, 64, 10)).toBeUndefined();
    expect(getCachedThumb("C:/b.jpg", 1, 64, 10)).toBeUndefined();
    expect(getCachedThumb("C:/c.jpg", 1, 64, 10)).toBe("blob:c");

    setThumbCacheSize(0);
    expect(getCachedThumb("C:/c.jpg", 1, 64, 10)).toBeUndefined();
  });

  it("evicts decoded thumbnails beyond the configured folder depth frontier", () => {
    expect(thumbDirDepth("C:/Photos/a.jpg", "C:/Photos")).toBe(0);
    expect(thumbDirDepth("C:/Photos/2026/b.jpg", "C:/Photos")).toBe(1);
    expect(thumbDirDepth("C:/Photos/2026/Jan/c.jpg", "C:/Photos")).toBe(2);

    setThumbCacheSize(100);
    rememberThumb("C:/Photos/a.jpg", 1, 64, 10, "blob:d0");
    rememberThumb("C:/Photos/2026/b.jpg", 1, 64, 10, "blob:d1");
    rememberThumb("C:/Photos/2026/Jan/c.jpg", 1, 64, 10, "blob:d2");
    pruneThumbsOutsideFrontier("C:/Photos", 1);

    expect(getCachedThumb("C:/Photos/a.jpg", 1, 64, 10)).toBe("blob:d0");
    expect(getCachedThumb("C:/Photos/2026/b.jpg", 1, 64, 10)).toBe("blob:d1");
    expect(getCachedThumb("C:/Photos/2026/Jan/c.jpg", 1, 64, 10)).toBeUndefined();
  });
});
