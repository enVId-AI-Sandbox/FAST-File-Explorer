import { beforeEach, describe, expect, it } from "vitest";
import type { FileEntry } from "../api";
import { formatReadingFolderPill, seedFolderStatsFromListing, seedMultiSummary } from "./DetailsPane";
import detailsPaneSrc from "./DetailsPane.tsx?raw";
import { clearInstantListingCache, putInstantListing } from "../util/instantListingCache";
import { joinPath } from "../util/path";

const makeEntry = (name: string, size: number, isDir = false, modified = 1_700_000_000_000, isSymlink = false): FileEntry => ({
  name,
  isDir,
  isSymlink,
  isHidden: false,
  size,
  modified,
  created: modified - 1000,
});

describe("DetailsPane live partial stats & synchronous multi-selection seeding", () => {
  beforeEach(() => {
    clearInstantListingCache();
  });

  it("seeds immediate partial folder stats from cached listing while recursive walk runs", () => {
    const dir = "C:\\SampleDocs";
    putInstantListing(
      {
        path: dir,
        parent: "C:\\",
        cached: true,
        entries: [
          makeEntry("SubA", 0, true),
          makeEntry("SubB", 0, true),
          makeEntry("report.pdf", 4_000_000, false, 1_700_000_050_000),
          makeEntry("notes.txt", 1_000, false, 1_700_000_010_000),
          makeEntry("README", 500, false, 1_700_000_020_000),
        ],
      },
      false,
    );

    expect(seedFolderStatsFromListing("C:\\Uncached", false)).toBeNull();
    const partial = seedFolderStatsFromListing(dir, false)!;
    expect(partial).not.toBeNull();
    expect(partial.complete).toBe(false);
    expect(partial.files).toBe(3);
    expect(partial.folders).toBe(2);
    expect(partial.totalBytes).toBe(4_001_500);
    expect(partial.maxDepth).toBe(1);
    expect(partial.byType.map((t) => t.extension)).toEqual(["pdf", "txt", "(none)"]);
    expect(partial.largest[0].path).toBe(joinPath(dir, "report.pdf"));
    expect(partial.newest?.path).toBe(joinPath(dir, "report.pdf"));
    expect(partial.oldest?.path).toBe(joinPath(dir, "notes.txt"));
  });

  it("aggregates mixed files, zero-byte files, symlinks, folders, extensions, and sample cap in seedMultiSummary", () => {
    expect(seedMultiSummary([], false)).toBeNull();

    const dirA = "C:\\MixA";
    const dirB = "C:\\MixB";
    putInstantListing(
      {
        path: dirA,
        parent: "C:\\",
        cached: true,
        entries: [
          makeEntry("alpha.png", 10_000, false, 1_700_000_100_000),
          makeEntry("zero.log", 0, false, 1_700_000_020_000),
          makeEntry("link.txt", 256, false, 1_700_000_030_000, true),
          makeEntry("sub", 0, true),
        ],
      },
      false,
    );
    putInstantListing(
      {
        path: dirB,
        parent: "C:\\",
        cached: true,
        entries: [makeEntry("beta.png", 20_000, false, 1_700_000_200_000)],
      },
      false,
    );

    const mixed = seedMultiSummary(
      [
        joinPath(dirA, "alpha.png"),
        joinPath(dirA, "zero.log"),
        joinPath(dirA, "link.txt"),
        joinPath(dirA, "sub"),
        joinPath(dirB, "beta.png"),
      ],
      false,
    )!;
    expect(mixed.fileCount).toBe(4);
    expect(mixed.folderCount).toBe(1);
    expect(mixed.zeroByteCount).toBe(1);
    expect(mixed.symlinkCount).toBe(1);
    expect(mixed.directFileBytes).toBe(30_256);
    expect(mixed.minSize).toBe(0);
    expect(mixed.maxSize).toBe(20_000);
    expect(mixed.medianSize).toBe(10_000);
    expect(mixed.uniqueParents).toBe(2);
    expect(mixed.commonParent).toBeNull();
    expect(mixed.complete).toBe(false);
    expect(mixed.byType.find((t) => t.extension === "png")?.bytes).toBe(30_000);
  });

  it("caps synchronous multi-select scanning at 2,000 items and keeps totalItems accurate", () => {
    const root = "C:\\HugeSelection";
    const entries: FileEntry[] = Array.from({ length: 3_500 }, (_, i) =>
      makeEntry(`item_${i}.bin`, 1_024, false, 1_700_000_000_000 + i),
    );
    putInstantListing({ path: root, parent: "C:\\", cached: true, entries }, false);
    const selected = entries.map((e) => joinPath(root, e.name));
    const stats = seedMultiSummary(selected, false)!;
    expect(stats.totalItems).toBe(3_500);
    expect(stats.fileCount).toBe(2_000);
    expect(stats.commonParent).toBe(root);
    expect(stats.medianSize).toBeNull(); // skips synchronous O(N log N) size sort above 250 items
  });

  it("guards hook ordering before early returns and prevents self-cancelling double folderStats calls", () => {
    const seededPos = detailsPaneSrc.indexOf("const seededPartial = useMemo");
    const firstEarlyReturn = detailsPaneSrc.indexOf("if (selection.length > 1)");
    expect(seededPos).toBeGreaterThan(0);
    expect(seededPos).toBeLessThan(firstEarlyReturn);
    expect(detailsPaneSrc).toContain("statsInFlightFor.current === targetKey");
    expect(detailsPaneSrc).toContain("Still reading folder");
  });

  it("seeds hiddenCount from cached entries and keeps MultiSummary stable while refreshing", () => {
    const root = "C:\\HiddenMix";
    putInstantListing(
      {
        path: root,
        parent: "C:\\",
        cached: true,
        entries: [
          { ...makeEntry("secret.txt", 512), isHidden: true },
          makeEntry("visible.txt", 1024),
        ],
      },
      true,
    );
    const stats = seedMultiSummary([joinPath(root, "secret.txt"), joinPath(root, "visible.txt")], true)!;
    expect(stats.hiddenCount).toBe(1);
    expect(detailsPaneSrc).toContain("if (!hasRemote && multiState.data) return multiState.data;");
    const catPos = detailsPaneSrc.indexOf("<strong>Space by category</strong>");
    const attrPos = detailsPaneSrc.indexOf("<strong>Attributes</strong>");
    expect(catPos).toBeGreaterThan(0);
    expect(attrPos).toBeGreaterThan(catPos);
  });

  it("formats live indexed counts and bytes into the pulsing reading status pill and matches paths case-insensitively", () => {
    expect(formatReadingFolderPill(null)).toBe("Still reading folder…");
    expect(
      formatReadingFolderPill({
        totalBytes: 0,
        files: 0,
        folders: 0,
        emptyFolders: 0,
        maxDepth: 0,
        largest: [],
        byType: [],
        newest: null,
        oldest: null,
        complete: false,
      }),
    ).toBe("Still reading folder…");

    const pill = formatReadingFolderPill({
      totalBytes: 2_097_152,
      files: 12,
      folders: 1,
      emptyFolders: 0,
      maxDepth: 2,
      largest: [],
      byType: [],
      newest: null,
      oldest: null,
      complete: false,
    });
    expect(pill).toContain("Still reading folder…");
    expect(pill).toContain("12 files");
    expect(pill).toContain("1 folder");
    expect(detailsPaneSrc).toContain("dirKey(p.path) === targetKey");
    expect(detailsPaneSrc).toContain("const statsLoading = stats === \"loading\" || manualRefreshing;");
  });
});
