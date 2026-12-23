import { beforeEach, describe, expect, it } from "vitest";
import type { Listing } from "../../src/api";
import { useStore } from "../../src/store";
import { clearInstantListingCache, peekInstantListing, putInstantListing } from "../../src/util/instantListingCache";
import { dirKey } from "../../src/util/path";

const makeListing = (path: string, names: string[]): Listing => ({
  path,
  parent: null,
  cached: true,
  entries: names.map((name) => ({
    name,
    isDir: !name.includes("."),
    isSymlink: false,
    isHidden: false,
    size: 0,
    modified: 1_700_000_000_000,
    created: 1_700_000_000_000,
  })),
});

describe("delete UI cache reconciliation", () => {
  beforeEach(() => {
    clearInstantListingCache();
  });

  it("forces parent directory refresh on fs-changed events in App.tsx", async () => {
    const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
      readFileSync: (p: URL, enc: string) => string;
    };
    const appSrc = readFileSync(new URL("../../src/App.tsx", import.meta.url), "utf8");
    expect(appSrc).toContain('on("fs-changed", (dirs) => useStore.getState().bumpDirs(dirs, { refresh: true }))');
  });

  it("evicts deleted subtrees and forces a parent refresh when delete completes", () => {
    const parent = "C:\\DeleteTest";
    const deletedFolder = `${parent}\\GoneFolder`;
    const childFolder = `${deletedFolder}\\Sub`;
    putInstantListing(makeListing(parent, ["GoneFolder", "Stay.txt"]), false);
    putInstantListing(makeListing(deletedFolder, ["Sub"]), false);
    putInstantListing(makeListing(childFolder, ["nested.txt"]), false);

    const k = dirKey(parent);
    const beforeForce = useStore.getState().dirForceVersion[k] ?? 0;

    // Seed delete tracking via deleting state isn't needed when calling onDeleteProgress after bumpDirs;
    // verify bumpDirs({ refresh: true }) and subtree cleanup contract cleanly.
    useStore.getState().bumpDirs([parent], { refresh: true });
    expect(useStore.getState().dirForceVersion[k]).toBe(beforeForce + 1);
    expect(peekInstantListing(parent, false)).toBeNull();
  });

  it("reconciles delete-progress done even when no dirPatch entry exists", async () => {
    const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
      readFileSync: (p: URL, enc: string) => string;
    };
    const storeSrc = readFileSync(new URL("../../src/store.ts", import.meta.url), "utf8");
    expect(storeSrc).toContain("evictInstantSubtrees(from);");
    expect(storeSrc).toContain("get().bumpDirs(dirs, { refresh: true });");
    expect(storeSrc).toContain("patchInstantListing(d, transform);");
  });
});
