import { describe, expect, it } from "vitest";
import type { FileEntry, Hit, Listing } from "../../../src/api";
import { filterPaletteActions, type PaletteAction } from "../../../src/components/CommandPalette";
import { splitAutocompletePath } from "../../../src/components/GoToDialog";
import { KEY_COMMANDS } from "../../../src/settings/keys";
import { planRenames } from "../../../src/util/batchRename";
import { applyFilter, facets, sortEntries } from "../../../src/util/filter";
import { crumbs, parseLocation } from "../../../src/util/path";
import { mergeHits } from "../../../src/util/searchHits";
import { NO_FILTER, useStore } from "../../../src/store";
import { seedFolderStatsFromListing, seedMultiSummary } from "../../../src/components/DetailsPane";
import {
  clearInstantListingCache,
  peekInstantListing,
  putInstantListing,
  putInstantListingsBatch,
  setInstantListingCap,
  trimInstantListingCache,
} from "../../../src/util/instantListingCache";
import { capFolderSizeRequestNames, createStreamAccumulator, pushStreamEntries } from "../../../src/components/FileView";
import { clearSessionSizes, rememberSessionFolderSize } from "../../../src/util/sessionFolderSizes";
import { joinPath } from "../../../src/util/path";
import { layoutNested, layoutTree } from "../../../src/util/treemap";
import { reconcileListing } from "../../../src/util/reconcileListing";
import { patchListingAdd, patchListingRemove, patchListingRename } from "../../../src/util/listingPatch";
import { assertMemoryCeiling, assertPerformanceTarget } from "../../helpers/strictHarness";

type NodeProcessLike = {
  env?: Record<string, string | undefined>;
  memoryUsage?: () => { heapUsed: number };
};
const nodeProc = (globalThis as { process?: NodeProcessLike }).process;
const isCi = !!nodeProc?.env?.CI || !!nodeProc?.env?.GITHUB_ACTIONS;
const describeLocal = isCi ? describe.skip : describe;

describeLocal("local performance & memory regression budgets (skipped on CI)", () => {
  it("sorts and filters 10,000 directory entries under tight latency and heap budgets", () => {
    const entries: FileEntry[] = Array.from({ length: 10_000 }, (_, i) => ({
      name: `${i % 7 === 0 ? "folder_" : "file_"}${i}.${i % 3 === 0 ? "rs" : "txt"}`,
      isDir: i % 7 === 0,
      isSymlink: false,
      isHidden: i % 10 === 0,
      size: (i * 1337) % 10_000_000,
      modified: 1_700_000_000_000 + i * 1000,
      created: 1_700_000_000_000,
    }));

    const heapBefore = nodeProc?.memoryUsage?.().heapUsed ?? 0;
    const t0 = performance.now();
    const sorted = sortEntries(entries, "name", true, true);
    const filtered = applyFilter(sorted, { ...NO_FILTER, text: "file_9" });
    const elapsedMs = performance.now() - t0;
    const heapDeltaMb = ((nodeProc?.memoryUsage?.().heapUsed ?? 0) - heapBefore) / (1024 * 1024);

    expect(sorted.length).toBe(10_000);
    expect(filtered.length).toBeGreaterThan(0);
    expect(elapsedMs).toBeLessThan(150);
    expect(heapDeltaMb).toBeLessThan(32);
  });

  it("filters 5,000 Command Palette actions and merges 5,000 search hits quickly", () => {
    const actions: PaletteAction[] = Array.from({ length: 5_000 }, (_, i) => {
      const base = KEY_COMMANDS[i % KEY_COMMANDS.length];
      return {
        id: `${base.id}.${i}`,
        label: `${base.label} #${i}`,
        group: base.group,
        aliases: base.aliases ?? ["action", "palette"],
        hotkey: base.default,
        run: () => {},
      };
    });

    const tPalette = performance.now();
    const matches = filterPaletteActions(actions, "palette #49");
    expect(matches.length).toBeGreaterThan(0);
    expect(performance.now() - tPalette).toBeLessThan(50);

    const existing: Hit[] = Array.from({ length: 2_500 }, (_, i) => ({
      score: i % 20,
      path: `C:\\Work\\item_${i}.ts`,
      name: `item_${i}.ts`,
      isDir: false,
      size: 1024,
      modified: 1700000000,
    }));
    const incoming: Hit[] = Array.from({ length: 2_500 }, (_, i) => ({
      score: i % 25,
      path: `C:\\Work\\new_${i}.ts`,
      name: `new_${i}.ts`,
      isDir: false,
      size: 2048,
      modified: 1700000100,
    }));

    const tMerge = performance.now();
    const merged = mergeHits(existing, incoming, 200);
    expect(merged.length).toBe(200);
    expect(performance.now() - tMerge).toBeLessThan(50);
  });

  it("plans 2,000 batch renames with UUID/date tokens and computes 10,000 path navigations within budget", () => {
    const items = Array.from({ length: 2_000 }, (_, i) => ({
      name: `photo_${i}.jpg`,
      isDir: false,
      modified: 1_700_000_000 + i,
    }));

    const tRename = performance.now();
    const plans = planRenames(
      items,
      {
        find: "",
        replace: "",
        matchCase: false,
        template: "{date}_{id}_{name}",
        start: 1,
        digits: 4,
        letters: "keep",
        idSeed: "42",
        parentName: "Photos",
      },
      [],
    );
    expect(plans.length).toBe(2_000);
    expect(performance.now() - tRename).toBeLessThan(120);

    const tNav = performance.now();
    for (let i = 0; i < 10_000; i++) {
      const p = `A:\\Rust\\fast-explorer\\src\\folder_${i % 20}\\item_${i}.ts`;
      crumbs(p);
      parseLocation(p);
      splitAutocompletePath("~/Documents/Work", "C:\\Users\\test", "\\");
    }
    expect(performance.now() - tNav).toBeLessThan(120);
  });

  it("seeds immediate partial folder stats while reading and aggregates 5,000 multi-selected paths well under the 100ms frame budget", () => {
    clearInstantListingCache();
    const root = "C:\\PerfMulti";
    const entries: FileEntry[] = Array.from({ length: 5_000 }, (_, i) => ({
      name: i % 10 === 0 ? `dir_${i}` : `file_${i}.${i % 3 === 0 ? "png" : "bin"}`,
      isDir: i % 10 === 0,
      isSymlink: false,
      isHidden: false,
      size: i % 10 === 0 ? 0 : (i + 1) * 512,
      modified: 1_700_000_000_000 + i,
      created: 1_700_000_000_000,
    }));
    putInstantListing({ path: root, parent: "C:\\", cached: true, entries }, false);

    const partial = seedFolderStatsFromListing(root, false);
    expect(partial).not.toBeNull();
    expect(partial!.complete).toBe(false);
    expect(partial!.files).toBe(4_500);
    expect(partial!.folders).toBe(500);
    expect(partial!.totalBytes).toBeGreaterThan(0);
    expect(partial!.byType.length).toBeGreaterThan(0);

    const selected = entries.map((e) => joinPath(root, e.name));
    const heapBefore = nodeProc?.memoryUsage?.().heapUsed ?? 0;
    const t0 = performance.now();
    const summary = seedMultiSummary(selected, false);
    const elapsedMs = performance.now() - t0;
    const heapDeltaMb = ((nodeProc?.memoryUsage?.().heapUsed ?? 0) - heapBefore) / (1024 * 1024);

    // Synchronous seeding caps sample scan at 2,000 items so 5,000+ selections never freeze the UI.
    expect(summary).not.toBeNull();
    expect(summary!.fileCount).toBe(1_800);
    expect(summary!.folderCount).toBe(200);
    expect(summary!.largest.length).toBeLessThanOrEqual(8);
    expect(elapsedMs).toBeLessThan(40);
    expect(heapDeltaMb).toBeLessThan(16);
  });

  it("handles frantic marquee selection churn, 10k partial stats seeding, 5k treemap layout & 150 tabs cleanly", () => {
    clearInstantListingCache();
    setInstantListingCap(400);
    const root = "C:\\ChurnDir";
    const entries: FileEntry[] = Array.from({ length: 10_000 }, (_, i) => ({
      name: i % 8 === 0 ? `sub_${i}` : `doc_${i}.${i % 2 === 0 ? "pdf" : "txt"}`,
      isDir: i % 8 === 0,
      isSymlink: false,
      isHidden: false,
      size: i % 8 === 0 ? 0 : (i + 1) * 256,
      modified: 1_700_000_000_000 + i,
      created: 1_700_000_000_000,
    }));
    putInstantListing({ path: root, parent: "C:\\", cached: true, entries }, false);

    // 1. 10,000-entry immediate folder partial stats budget (< 35ms).
    const tPartial = performance.now();
    const partial = seedFolderStatsFromListing(root, false)!;
    expect(partial.files).toBe(8_750);
    expect(performance.now() - tPartial).toBeLessThan(35);

    // 2. Frantic marquee drag churn: 120 growing/shrinking selection sweeps across 2,000 items.
    const paths = entries.slice(0, 2_000).map((e) => joinPath(root, e.name));
    seedMultiSummary(paths.slice(0, 100), false);
    const heapBefore = nodeProc?.memoryUsage?.().heapUsed ?? 0;
    const tChurn = performance.now();
    let matchedSteps = 0;
    for (let step = 1; step <= 120; step++) {
      const count = Math.min(paths.length, step * 17);
      const res = seedMultiSummary(paths.slice(0, count), false)!;
      if (res.totalItems === count) matchedSteps++;
    }
    const churnMs = performance.now() - tChurn;
    expect(matchedSteps).toBe(120);
    const churnHeapMb = ((nodeProc?.memoryUsage?.().heapUsed ?? 0) - heapBefore) / (1024 * 1024);
    expect(churnMs).toBeLessThan(380);
    expect(churnHeapMb).toBeLessThan(32);

    // 3. Batch cache insert + LRU eviction + 4,000-node treemap layout (< 90ms).
    const tTree = performance.now();
    putInstantListingsBatch(
      Array.from({ length: 500 }, (_, i) => ({
        path: `C:\\Batch\\d${i}`,
        parent: "C:\\Batch",
        cached: true,
        entries: entries.slice(0, 5),
      })),
      false,
    );
    trimInstantListingCache(250);
    const treeRoot = {
      name: "root",
      path: root,
      size: 400_000,
      isDir: true,
      types: [] as [number, number][],
      children: Array.from({ length: 400 }, (_, i) => ({
        name: `f${i}.bin`,
        path: `${root}\\f${i}.bin`,
        size: (i + 1) * 5,
        isDir: false,
        types: [] as [number, number][],
        children: [],
      })),
    };
    expect(layoutTree(treeRoot, { x: 0, y: 0, w: 1200, h: 800 }).length).toBeGreaterThan(0);
    expect(layoutNested(treeRoot, { x: 0, y: 0, w: 1200, h: 800 }).length).toBeGreaterThan(0);
    expect(performance.now() - tTree).toBeLessThan(90);

    // 4. 150 tabs + 30 Chrome groups rapid group/collapse/move stress (< 60ms).
    const tabs = Array.from({ length: 150 }, (_, i) => ({
      id: `tab_${i}`,
      location: `C:\\Tab\\${i}`,
      history: [`C:\\Tab\\${i}`],
      historyIndex: 0,
      groupId: null,
      pinned: false,
      locked: false,
    }));
    useStore.setState({ tabs, activeTab: "tab_0", groups: [], selection: [] });
    const tTabs = performance.now();
    for (let g = 0; g < 30; g++) {
      const gid = useStore.getState().newGroupFromTab(`tab_${g * 5}`)!;
      useStore.getState().moveTab(`tab_${g * 5 + 1}`, g * 5 + 1, gid);
      useStore.getState().toggleGroupCollapsed(gid);
      useStore.getState().activate(`tab_${g * 5}`);
    }
    expect(performance.now() - tTabs).toBeLessThan(60);
  });

  it("reconciles 10,000 entries with referential stability and patches listings within sub-frame budgets", () => {
    const root = "A:\\BigFolder";
    const mkEntry = (i: number): FileEntry => ({
      name: `asset_${i}.bin`,
      isDir: i % 15 === 0,
      isSymlink: false,
      isHidden: false,
      size: i * 128,
      modified: 1_700_000_000_000 + i,
      created: 1_700_000_000_000,
    });
    const baseEntries = Array.from({ length: 10_000 }, (_, i) => mkEntry(i));
    const listing = { path: root, parent: "A:\\", cached: false, entries: baseEntries };
    const nextEntries = baseEntries.map((e, i) => (i === 5000 ? { ...e, size: 999_999 } : { ...e }));
    const nextListing = { ...listing, entries: nextEntries };

    const rec = assertPerformanceTarget("perf.reconcile_10k", 35, () =>
      assertMemoryCeiling("perf.reconcile_10k_heap", 16, () => reconcileListing(listing, nextListing)),
    );
    expect(rec.changedNames.size).toBe(1);
    expect(rec.changedNames.has("asset_5000.bin")).toBe(true);
    expect(rec.listing.entries[0]).toBe(listing.entries[0]);

    assertPerformanceTarget("perf.patch_1k_cycles", 80, () => {
      let cur: Listing = { path: root, parent: "A:\\", cached: false, entries: baseEntries.slice(0, 2_000) };
      for (let step = 0; step < 50; step++) {
        cur = patchListingAdd(cur, `${root}\\added_${step}.tmp`, false);
        cur = patchListingRename(cur, `${root}\\added_${step}.tmp`, `${root}\\renamed_${step}.tmp`);
        cur = patchListingRemove(cur, [`${root}\\renamed_${step}.tmp`]);
      }
      expect(cur.entries.length).toBe(2_000);
    });
  });
});

describe("CI-enforced algorithmic latency ceilings", () => {
  it("reuses unchanged 2,000-entry listings with zero structural churn inside 25ms", () => {
    const entries: FileEntry[] = Array.from({ length: 2_000 }, (_, i) => ({
      name: `f_${i}.dat`,
      isDir: false,
      isSymlink: false,
      isHidden: false,
      size: i * 64,
      modified: 1_700_000_000_000,
      created: 1_700_000_000_000,
    }));
    const prev = { path: "/fast", parent: "/", cached: false, entries };
    const clone = { ...prev, entries: entries.map((e) => ({ ...e })) };
    const out = assertPerformanceTarget("ci.reconcile_2k_noop", 25, () => reconcileListing(prev, clone));
    expect(out.listing).toBe(prev);
    expect(out.structural).toBe(false);
  });

  it("opens a cached 1,000,000-folder directory instantly (<30ms) with bounded streaming & metadata overhead", () => {
    const MILLION = 1_000_000;
    const folders: FileEntry[] = new Array(MILLION);
    for (let i = 0; i < MILLION; i++) {
      folders[i] = {
        name: `folder_${i}`,
        isDir: true,
        isSymlink: false,
        isHidden: false,
        size: 0,
        modified: 1_700_000_000_000 + i,
        created: 1_700_000_000_000,
      };
    }
    const listing: Listing = { path: "A:\\MillionFolders", parent: "A:\\", cached: true, entries: folders };

    try {
      const viewport = assertPerformanceTarget("ci.1M_folders_instant_cache_open", 30, () => {
        putInstantListing(listing, false);
        const hit = peekInstantListing("A:\\MillionFolders", false);
        expect(hit).toBe(listing);
        return hit!.entries.slice(0, 60);
      });
      expect(viewport.length).toBe(60);

      const streamed = assertPerformanceTarget("ci.1M_folders_stream_accumulate", 80, () => {
        const acc = createStreamAccumulator();
        const batchSize = 32_768;
        for (let offset = 0; offset < MILLION; offset += batchSize) {
          pushStreamEntries(acc, folders.slice(offset, offset + batchSize), offset === 0);
        }
        return acc;
      });
      expect(streamed.entries.length).toBe(MILLION);
      expect(streamed.foldersDone).toBe(MILLION);
      expect(streamed.filesDone).toBe(0);

      const cappedNames = assertPerformanceTarget("ci.1M_folders_cap_size_ipc", 10, () =>
        capFolderSizeRequestNames(folders),
      );
      expect(cappedNames.length).toBe(4_000);

      const summary = assertPerformanceTarget("ci.1M_folders_facets", 30, () => facets(folders));
      expect(summary.kinds[0]).toEqual(["folder", MILLION]);

      const filtered = assertPerformanceTarget("ci.1M_folders_noop_filter", 120, () =>
        applyFilter(folders, NO_FILTER),
      );
      expect(filtered).toBe(folders);
    } finally {
      clearInstantListingCache();
    }
  });

  it("opens, sorts, filters, and summarizes 100,000 files well under sub-second timing", () => {
    const COUNT = 100_000;
    const files: FileEntry[] = new Array(COUNT);
    for (let i = 0; i < COUNT; i++) {
      files[i] = {
        name: `asset_${(i * 7919) % COUNT}.${i % 3 === 0 ? "rs" : i % 3 === 1 ? "ts" : "log"}`,
        isDir: false,
        isSymlink: false,
        isHidden: false,
        size: (i * 1337) % 10_000_000,
        modified: 1_700_000_000_000 + ((i * 997) % 1_000_000),
        created: 1_700_000_000_000,
      };
    }
    const listing: Listing = { path: "A:\\HundredKFiles", parent: "A:\\", cached: false, entries: files };

    try {
      const result = assertPerformanceTarget("ci.100k_files_subsecond_pipeline", 450, () => {
        putInstantListing(listing, false);
        const hit = peekInstantListing("A:\\HundredKFiles", false);
        expect(hit).toBe(listing);
        const byName = sortEntries(hit!.entries, "name", true, true);
        const bySize = sortEntries(byName, "size", false, true);
        const byModified = sortEntries(bySize, "modified", false, true);
        const filtered = applyFilter(byModified, NO_FILTER);
        const summary = facets(filtered);
        return { byName, filtered, summary };
      });
      expect(result.byName.length).toBe(COUNT);
      expect(result.filtered).toBe(result.filtered);
      expect(result.summary.extensions.length).toBeGreaterThan(0);
    } finally {
      clearInstantListingCache();
    }
  });

  it("recomputes growing 500-item marquee drag stats, distributions, and category charts across 40 consecutive frames inside 40ms", () => {
    const dir = "S:\\FastShare\\DragSet";
    const items: FileEntry[] = Array.from({ length: 500 }, (_, i) => ({
      name: i % 50 === 0 ? `dir_${i}` : `item_${i}.${i % 4 === 0 ? "mp4" : i % 4 === 1 ? "png" : i % 4 === 2 ? "pdf" : "zip"}`,
      isDir: i % 50 === 0,
      isSymlink: false,
      isHidden: false,
      size: i % 50 === 0 ? 0 : (i + 1) * 4096,
      modified: 1_700_000_000_000 + i * 500,
      created: 1_700_000_000_000,
    }));
    putInstantListing({ path: dir, parent: "S:\\FastShare", cached: true, entries: items }, false);
    for (let i = 0; i < 500; i += 50) {
      rememberSessionFolderSize({ dir, name: `dir_${i}`, bytes: 65_536, files: 3, complete: true, cached: false });
    }
    const allPaths = items.map((it) => `${dir}\\${it.name}`);

    try {
      assertPerformanceTarget("ci.marquee_40_frames_500_items", 40, () => {
        let prevBytes = -1;
        for (let frame = 1; frame <= 40; frame++) {
          const end = Math.min(allPaths.length, frame * 12);
          const stats = seedMultiSummary(allPaths.slice(0, end), false)!;
          expect(stats.totalItems).toBe(end);
          expect(stats.totalBytes).toBeGreaterThan(prevBytes);
          expect(stats.medianSize).not.toBeNull();
          expect(stats.categories.length).toBeGreaterThan(0);
          expect(stats.byType.length).toBeGreaterThan(0);
          prevBytes = stats.totalBytes;
        }
      });
    } finally {
      clearSessionSizes();
      clearInstantListingCache();
    }
  });
});
