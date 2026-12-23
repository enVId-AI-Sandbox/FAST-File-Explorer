import { beforeEach, describe, expect, it } from "vitest";
import type { Listing } from "../../../src/api";
import {
  clearInstantListingCache,
  evictInstantListing,
  evictInstantSubtrees,
  hydrateBootListing,
  instantListingCount,
  patchInstantListing,
  peekInstantListing,
  putInstantListing,
  putInstantListingsBatch,
  saveBootListing,
  setInstantListingCap,
} from "../../../src/util/instantListingCache";
import { patchListingRemove } from "../../../src/util/listingPatch";
import { assertPerformanceTarget } from "../../helpers/strictHarness";

const makeListing = (path: string, count = 20): Listing => ({
  path,
  parent: null,
  cached: true,
  entries: Array.from({ length: count }, (_, i) => ({
    name: `item-${i}.txt`,
    isDir: i % 5 === 0,
    isSymlink: false,
    isHidden: false,
    size: i * 1024,
    modified: 1_700_000_000_000,
    created: 1_700_000_000_000,
  })),
});

describe("instantListingCache", () => {
  beforeEach(() => {
    setInstantListingCap(96);
    clearInstantListingCache();
  });

  it("switches directories synchronously in sub-millisecond time when warm", () => {
    const folder = "C:\\Work\\Projects";
    putInstantListing(makeListing(folder, 500), false);
    const hit = assertPerformanceTarget("instantListingCache.warm_hit", 5, () =>
      peekInstantListing("c:/work/projects/", false),
    );
    expect(hit?.entries.length).toBe(500);
  });

  it("evicts LRU past cap and drops forced-refresh or compacted entries", () => {
    setInstantListingCap(2);
    putInstantListing(makeListing("C:\\A"), false);
    putInstantListing(makeListing("C:\\B"), false);
    putInstantListing(makeListing("C:\\C"), false);
    expect(instantListingCount()).toBe(2);
    expect(peekInstantListing("C:\\A", false)).toBeNull();
    expect(peekInstantListing("C:\\C", false)).not.toBeNull();

    putInstantListingsBatch([makeListing("C:\\B"), makeListing("C:\\D")], false);
    evictInstantListing("C:\\D");
    expect(peekInstantListing("C:\\D", false)).toBeNull();
  });

  it("hydrates boot listing when localStorage is available", () => {
    const store = new Map<string, string>();
    const orig = globalThis.localStorage;
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      value: {
        getItem: (k: string) => store.get(k) ?? null,
        setItem: (k: string, v: string) => void store.set(k, v),
      },
    });
    try {
      saveBootListing(makeListing("C:\\Users\\Dev", 450), false);
      clearInstantListingCache();
      const hydrated = hydrateBootListing(false);
      expect(hydrated?.path).toBe("C:\\Users\\Dev");
      expect(hydrated?.entries.length).toBe(350);
      expect(peekInstantListing("C:\\Users\\Dev", false)?.entries.length).toBe(350);
    } finally {
      Object.defineProperty(globalThis, "localStorage", { configurable: true, value: orig });
    }
  });

  it("evicts deleted subtrees and patches instant cache entries case-insensitively on Windows", () => {
    putInstantListing(makeListing("C:\\Work\\Gone"), false);
    putInstantListing(makeListing("C:\\Work\\Gone\\Nested"), false);
    putInstantListing(makeListing("C:\\Work\\GoneElsewhere"), false);
    putInstantListing(makeListing("C:\\Work"), false);

    patchInstantListing("c:/work", (l) => patchListingRemove(l, ["C:\\Work\\item-0.txt"]));
    expect(peekInstantListing("C:\\Work", false)?.entries.some((e) => e.name === "item-0.txt")).toBe(false);

    evictInstantSubtrees(["c:/work/gone"]);
    expect(peekInstantListing("C:\\Work\\Gone", false)).toBeNull();
    expect(peekInstantListing("C:\\Work\\Gone\\Nested", false)).toBeNull();
    expect(peekInstantListing("C:\\Work\\GoneElsewhere", false)).not.toBeNull();
  });
});
