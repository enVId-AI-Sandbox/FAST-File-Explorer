import { createElement, type ComponentType, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FileEntry, Listing } from "../../../src/api";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { putInstantListing, trimInstantListingCache } from "../../../src/util/instantListingCache";
import { clearSessionSizes, rememberSessionFolderSize } from "../../../src/util/sessionFolderSizes";
import detailsPaneSrc from "../../../src/components/DetailsPane.tsx?raw";
import fileViewSrc from "../../../src/components/FileView.tsx?raw";
import {
  clearDetailsStatsMemos,
  DetailsPane,
  formatReadingFolderPill,
  mergeFolderProgressStats,
  peekFolderStatsSnapshot,
  reconcileFolderStatsResult,
  seedCachedFolderStats,
  seedCachedFolderStatsBatch,
  seedFolderStatsFromListing,
  seedMultiSummary,
} from "../../../src/components/DetailsPane";
import { InspectorPeek } from "../../../src/components/InspectorPeek";

vi.mock("react", async (importOriginal) => {
  const actual = await importOriginal<typeof import("react")>();
  const wrappedSyncExternalStore = <T>(
    subscribe: (onStoreChange: () => void) => () => void,
    getSnapshot: () => T,
  ) => actual.useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return {
    ...actual,
    useSyncExternalStore: wrappedSyncExternalStore,
  };
});

vi.mock("zustand", async (importOriginal) => {
  const actual = await importOriginal<typeof import("zustand")>();
  const makeLiveServerCreate = ((createState?: unknown) => {
    if (!createState) return actual.create;
    const store = (actual.create as (fn: unknown) => {
      subscribe: (l: () => void) => () => void;
      getState: () => unknown;
      setState: (...a: unknown[]) => void;
    })(createState);
    const liveApi = { ...store, getInitialState: store.getState };
    const wrapped = (sel?: (s: unknown) => unknown) =>
      (actual.useStore as (a: unknown, s?: unknown) => unknown)(liveApi, sel);
    Object.assign(wrapped, store);
    return wrapped;
  }) as typeof actual.create;
  return {
    ...actual,
    create: makeLiveServerCreate,
    default: makeLiveServerCreate,
  };
});

vi.mock("react-dom", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-dom")>()),
  createPortal: (node: ReactNode) => node,
}));

const FOLDER_PATH = "C:\\Users\\test\\ProjectBox";
const ENTRIES: FileEntry[] = [
  { name: "src", isDir: true, isSymlink: false, isHidden: false, size: 0, modified: 1_700_000_000, created: 1_699_000_000 },
  { name: "banner.png", isDir: false, isSymlink: false, isHidden: false, size: 120_000, modified: 1_700_100_000, created: 1_699_500_000 },
  { name: "spec.pdf", isDir: false, isSymlink: false, isHidden: false, size: 85_000, modified: 1_700_200_000, created: 1_699_600_000 },
  { name: "clip.mp4", isDir: false, isSymlink: false, isHidden: false, size: 4_500_000, modified: 1_700_300_000, created: 1_699_700_000 },
];

describe("DetailsPane & InspectorPeek UI Elements, Categories, Reading Pill & Summary Seeding", () => {
  beforeEach(() => {
    setupUiTestEnv("windows");
    const listing: Listing = { path: FOLDER_PATH, parent: "C:\\Users\\test", cached: true, entries: ENTRIES };
    putInstantListing(listing, false);
  });
  afterEach(() => {
    clearDetailsStatsMemos();
    clearSessionSizes();
    trimInstantListingCache(0);
    teardownUiTestEnv();
  });

  it("formats Still reading folder progress pill accurately for empty and active scans", () => {
    expect(formatReadingFolderPill(null)).toBe("Still reading folder…");
    expect(formatReadingFolderPill({
      files: 0, folders: 0, totalBytes: 0, maxDepth: 0, largest: [], byType: [], newest: null, oldest: null, emptyFolders: 0, complete: false,
    })).toBe("Still reading folder…");
    expect(formatReadingFolderPill({
      files: 42, folders: 5, totalBytes: 1_048_576, maxDepth: 2, largest: [], byType: [], newest: null, oldest: null, emptyFolders: 0, complete: false,
    })).toContain("42 files, 5 folders");
  });

  it("seeds folder stats and multi-selection summary accurately from instant listing cache", () => {
    const folderStats = seedFolderStatsFromListing(FOLDER_PATH, false);
    expect(folderStats).not.toBeNull();
    expect(folderStats!.files).toBe(3);
    expect(folderStats!.folders).toBe(1);
    expect(folderStats!.totalBytes).toBe(4_705_000);
    expect(folderStats!.complete).toBe(false);

    const multi = seedMultiSummary(
      [`${FOLDER_PATH}\\banner.png`, `${FOLDER_PATH}\\clip.mp4`, `${FOLDER_PATH}\\src`],
      false,
    );
    expect(multi).not.toBeNull();
    expect(multi!.totalItems).toBe(3);
    expect(multi!.folderCount).toBe(1);
    expect(multi!.fileCount).toBe(2);
  });

  it("renders DetailsPane folder breakdown (Space by type/category), single file, and multi-select UI", () => {
    const TypedDetailsPane = DetailsPane as ComponentType<{ paths?: string[]; embedded?: boolean }>;
    useStore.setState({
      tabs: [{ id: "t-det", location: FOLDER_PATH, groupId: null, history: [FOLDER_PATH], historyIndex: 0 }],
      activeTab: "t-det",
      selection: [],
    });

    assertUiRender(
      "DetailsPane/folder-live-seed",
      () => createElement(TypedDetailsPane, { paths: [FOLDER_PATH] }),
      { repeats: 5, maxMs: 90, maxHeapMb: 12, mustContain: ["ProjectBox", "Loading details"] },
    );

    assertUiRender(
      "DetailsPane/single-png-seed",
      () => createElement(TypedDetailsPane, { paths: [`${FOLDER_PATH}\\banner.png`] }),
      { mustContain: ["banner.png", "PNG"] },
    );

    assertUiRender(
      "DetailsPane/multi-select-embedded",
      () => createElement(TypedDetailsPane, { paths: [`${FOLDER_PATH}\\banner.png`, `${FOLDER_PATH}\\spec.pdf`], embedded: true }),
      { repeats: 4, maxMs: 90, mustContain: ["2", "items"] },
    );
  });

  it("renders InspectorPeek in full and compact modes for folders and files", () => {
    assertUiRender(
      "InspectorPeek/folder-compact",
      () => createElement(InspectorPeek, { path: FOLDER_PATH, name: "ProjectBox", isDir: true, size: 0, compact: true }),
      { mustContain: ["Folder peek", "data-compact=\"true\""] },
    );
    assertUiRender(
      "InspectorPeek/pdf-full",
      () => createElement(InspectorPeek, { path: `${FOLDER_PATH}\\spec.pdf`, name: "spec.pdf", isDir: false, size: 85_000, compact: false }),
      { mustContain: ["Content peek", "Viewer", "PDF"] },
    );
  });

  it("preserves Phase 1 sizes/counts across Phase 2 metadata updates without regressing", () => {
    const phase1 = {
      files: 85_627,
      folders: 5_580,
      totalBytes: 294 * 1024 ** 3,
      maxDepth: 0,
      largest: [],
      byType: [],
      newest: null,
      oldest: null,
      emptyFolders: 0,
      complete: false,
    };
    const earlyPhase2 = {
      files: 120,
      folders: 10,
      totalBytes: 4096,
      maxDepth: 4,
      largest: [{ path: `${FOLDER_PATH}\\hero.mp4`, value: 2_048 }],
      byType: [{ extension: "mp4", count: 12, bytes: 2_048 }],
      newest: { path: `${FOLDER_PATH}\\hero.mp4`, value: 1_700_000_000_000 },
      oldest: null,
      emptyFolders: 2,
      complete: false,
    };
    const merged = mergeFolderProgressStats(phase1, earlyPhase2);
    expect(merged.totalBytes).toBe(phase1.totalBytes);
    expect(merged.files).toBe(85_627);
    expect(merged.folders).toBe(5_580);
    expect(merged.byType).toHaveLength(1);
    expect(merged.largest).toHaveLength(1);
    expect(merged.maxDepth).toBe(4);
    expect(merged.emptyFolders).toBe(2);

    const finalComplete = { ...earlyPhase2, totalBytes: phase1.totalBytes + 512, files: 85_628, complete: true };
    const doneMerged = mergeFolderProgressStats(merged, finalComplete);
    expect(doneMerged.complete).toBe(true);
    expect(doneMerged.totalBytes).toBe(phase1.totalBytes + 512);
    expect(doneMerged.files).toBe(85_628);
  });

  it("updates metrics, Size distribution (>250 items), session folder sizes, and remote/mobile selections in real time on frame 0", () => {
    const bulkDir = "F:\\Downloads";
    const bulkEntries: FileEntry[] = Array.from({ length: 350 }, (_, i) => ({
      name: i === 0 ? "ISO_Images" : `pkg_${i}.${i % 3 === 0 ? "zip" : i % 3 === 1 ? "pdf" : "mp4"}`,
      isDir: i === 0,
      isSymlink: false,
      isHidden: false,
      size: i === 0 ? 0 : (i + 1) * 1024,
      modified: 1_700_000_000_000 + i * 1000,
      created: 1_700_000_000_000,
    }));
    putInstantListing({ path: bulkDir, parent: "F:\\", cached: true, entries: bulkEntries }, false);
    rememberSessionFolderSize({ dir: bulkDir, name: "ISO_Images", bytes: 500_000, files: 4, complete: true, cached: false });

    const paths312 = bulkEntries.slice(0, 312).map((e) => `${bulkDir}\\${e.name}`);
    const multi312 = seedMultiSummary(paths312, false)!;
    expect(multi312).not.toBeNull();
    expect(multi312.totalItems).toBe(312);
    expect(multi312.foldersMeasured).toBe(1);
    expect(multi312.folderBytes).toBe(500_000);
    expect(multi312.medianSize).not.toBeNull(); // Median stays live past 250 files
    expect(multi312.categories.length).toBeGreaterThanOrEqual(3);
    expect(multi312.byType.length).toBeGreaterThanOrEqual(3);

    const TypedDetailsPane = DetailsPane as ComponentType<{ paths?: string[]; embedded?: boolean }>;
    const html312 = assertUiRender(
      "DetailsPane/multi-312-realtime",
      () => createElement(TypedDetailsPane, { paths: paths312 }),
      { mustContain: ["312 items selected", "Size distribution", "Median file", "Space by category", "Space by type"] },
    );
    expect(html312).toContain("3 extensions");

    // Remote server & mobile device selections also render frame-0 metrics & Space breakdowns without "Adding up…".
    const mtpDir = "mtp://Pixel 9/DCIM";
    putInstantListing(
      {
        path: mtpDir,
        parent: "mtp://Pixel 9",
        cached: true,
        entries: [
          { name: "Camera", isDir: true, isSymlink: false, isHidden: false, size: 0, modified: null, created: null },
          { name: "shot_1.jpg", isDir: false, isSymlink: false, isHidden: false, size: 4_200_000, modified: null, created: null },
          { name: "clip_1.mp4", isDir: false, isSymlink: false, isHidden: false, size: 18_500_000, modified: null, created: null },
        ],
      },
      false,
    );
    rememberSessionFolderSize({ dir: mtpDir, name: "Camera", bytes: 25_000_000, files: 12, complete: true, cached: false });
    const mtpHtml = assertUiRender(
      "DetailsPane/mobile-realtime",
      () => createElement(TypedDetailsPane, { paths: [`${mtpDir}/Camera`, `${mtpDir}/shot_1.jpg`, `${mtpDir}/clip_1.mp4`] }),
      { mustContain: ["3 items selected", "Size distribution", "Space by category", "Space by type"] },
    );
    expect(mtpHtml).not.toContain("Adding up");

    // Lock down regression guards against freezing selection during drag or skipping remote folder sizes.
    expect(fileViewSrc).toContain("if (!bandActiveRef.current && selected.size > 2_000)");
    expect(detailsPaneSrc).not.toContain("if (!hasRemote && multiState.data) return multiState.data");
  });

  it("preserves cached and in-flight folder stats across select/deselect and 1-up/1-down navigation", () => {
    const TypedDetailsPane = DetailsPane as ComponentType<{ paths?: string[]; embedded?: boolean }>;
    const hundredGb = 100 * 1024 ** 3;
    const partialStats = {
      files: 14_000,
      folders: 320,
      totalBytes: 64 * 1024 ** 3,
      maxDepth: 5,
      largest: [],
      byType: [{ extension: "pak", count: 120, bytes: 64 * 1024 ** 3 }],
      newest: null,
      oldest: null,
      emptyFolders: 0,
      complete: false,
    };

    // 1) In-progress folder scan stays at 64 GB (not 0) when user selects a child item and deselects back.
    seedCachedFolderStats(FOLDER_PATH, partialStats);
    expect(peekFolderStatsSnapshot(FOLDER_PATH)?.totalBytes).toBe(64 * 1024 ** 3);

    // Selecting another item must keep the partial snapshot in memo, and cancelling must never overwrite with 0.
    const canceledZero = {
      files: 0,
      folders: 0,
      totalBytes: 0,
      maxDepth: 0,
      largest: [],
      byType: [],
      newest: null,
      oldest: null,
      emptyFolders: 0,
      complete: false,
    };
    const kept = reconcileFolderStatsResult(peekFolderStatsSnapshot(FOLDER_PATH), canceledZero);
    expect(kept.totalBytes).toBe(64 * 1024 ** 3);

    // 2) Completed 100 GB folder (plus 1-up parent & 1-down child) renders immediately on deselect / Back navigation.
    seedCachedFolderStatsBatch([
      {
        path: "C:\\Users\\test",
        stats: { ...partialStats, totalBytes: 120 * 1024 ** 3, files: 18_000, complete: true },
      },
      {
        path: FOLDER_PATH,
        stats: { ...partialStats, totalBytes: hundredGb, files: 15_000, complete: true },
      },
      {
        path: `${FOLDER_PATH}\\src`,
        stats: { ...partialStats, totalBytes: 2 * 1024 ** 3, files: 400, complete: true },
      },
    ]);
    expect(reconcileFolderStatsResult(peekFolderStatsSnapshot(FOLDER_PATH), canceledZero).totalBytes).toBe(hundredGb);

    useStore.setState({
      tabs: [{ id: "t-det", location: FOLDER_PATH, groupId: null, history: [FOLDER_PATH], historyIndex: 0 }],
      activeTab: "t-det",
      selection: [],
    });
    const html = assertUiRender(
      "DetailsPane/cached-100gb-restored",
      () => createElement(TypedDetailsPane),
      { mustContain: ["ProjectBox", "107 GB", "15,000"] },
    );
    expect(html).not.toContain("Calculate folder size");
    expect(detailsPaneSrc).toContain('on("folder-stats-updated"');
    expect(detailsPaneSrc).toContain("reconcileFolderStatsResult");
  });
});
