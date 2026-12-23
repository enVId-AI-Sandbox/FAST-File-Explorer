import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FileEntry, Listing } from "../../../src/api";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { putInstantListing, trimInstantListingCache } from "../../../src/util/instantListingCache";
import fileViewSrc from "../../../src/components/FileView.tsx?raw";
import {
  capFolderSizeRequestNames,
  createStreamAccumulator,
  FileView,
  mobileRowMetrics,
  pushStreamEntries,
  shouldStartFolderSizes,
} from "../../../src/components/FileView";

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

function sampleEntries(count: number): FileEntry[] {
  return Array.from({ length: count }, (_, i) => ({
    name: i < 3 ? `Folder_${i}` : `Document_${i}.${i % 2 === 0 ? "pdf" : "png"}`,
    isDir: i < 3,
    isSymlink: false,
    isHidden: false,
    size: i < 3 ? 0 : (i + 1) * 4096,
    modified: 1_700_000_000 + i * 60,
    created: 1_699_900_000,
  }));
}

describe("FileView UI Elements, Columns, Filters, View Levels & Virtualization", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => {
    trimInstantListingCache(0);
    teardownUiTestEnv();
  });

  it("computes mobile touch row metrics accurately across densities and zoom scales", () => {
    expect(mobileRowMetrics("ultraCompact", 0, 1)).toEqual({ rowHeight: 46, thumbPx: 28, iconPx: 22 });
    expect(mobileRowMetrics("compact", 0, 1)).toEqual({ rowHeight: 58, thumbPx: 36, iconPx: 28 });
    expect(mobileRowMetrics("spacious", 0, 1)).toEqual({ rowHeight: 74, thumbPx: 44, iconPx: 32 });
    expect(mobileRowMetrics("compact", 20, 1)).toEqual({ rowHeight: 42, thumbPx: 36, iconPx: 28 });
    expect(mobileRowMetrics("compact", 64, 1.5).rowHeight).toBe(96);
  });

  it("renders column headers, resize separators, filter funnels, sorted indicator, and status bar from instant listing", () => {
    const listing: Listing = {
      path: "C:\\Users\\test\\Populated",
      parent: "C:\\Users\\test",
      cached: true,
      entries: sampleEntries(12),
    };
    putInstantListing(listing, false);

    useStore.setState({
      sort: { key: "size", asc: false },
      selection: ["C:\\Users\\test\\Populated\\Document_4.pdf", "C:\\Users\\test\\Populated\\Document_5.png"],
      columnSet: {
        order: ["name", "modified", "type", "size", "frameSize"],
        widths: { name: 280, modified: 160, type: 120, size: 100, frameSize: 120 },
      },
    });

    const html = assertUiRender(
      "FileView/details-populated",
      () => createElement(FileView, { path: listing.path }),
      {
        repeats: 6,
        maxMs: 90,
        maxHeapMb: 14,
        mustContain: [
          "role=\"separator\"",
          "aria-label=\"Resize Name\"",
          "aria-label=\"Filter by Size\"",
          "data-column=\"frameSize\"",
          "data-sorted=\"desc\"",
          "12 items",
          "295 KB in total",
        ],
      },
    );
    expect(html).toContain("data-view=\"details\"");
  });

  it("renders empty-folder banner and active-filter clear banner cleanly", () => {
    putInstantListing(
      { path: "C:\\EmptyDir", parent: "C:\\", cached: true, entries: [] },
      false,
    );
    assertUiRender("FileView/empty-folder", () => createElement(FileView, { path: "C:\\EmptyDir" }), {
      mustContain: ["0 items"],
    });

    putInstantListing(
      { path: "C:\\FilteredDir", parent: "C:\\", cached: true, entries: sampleEntries(5) },
      false,
    );
    const prev = useStore.getState().filter;
    useStore.setState({ filter: { ...prev, text: "zzznomatch999" } });
    assertUiRender("FileView/filter-no-match", () => createElement(FileView, { path: "C:\\FilteredDir" }), {
      mustContain: ["Nothing matches the filter.", "0 items (filtered from 5)"],
    });
    useStore.setState({ filter: prev });
  });

  it("renders all view level data-attributes cleanly across desktop and Linux hosts", () => {
    putInstantListing(
      { path: "C:\\GridDir", parent: "C:\\", cached: true, entries: sampleEntries(6) },
      false,
    );
    const base = structuredClone(useStore.getState().settings!);
    const expectedLevels = ["details", "list", "small", "medium", "large", "xl"];
    for (let lvl = 0; lvl < expectedLevels.length; lvl++) {
      useStore.setState({
        settings: { ...base, appearance: { ...base.appearance, viewLevel: lvl } },
      });
      const html = assertUiRender(`FileView/viewLevel-${lvl}`, () => createElement(FileView, { path: "C:\\GridDir" }));
      expect(html).toContain(`data-level="${expectedLevels[lvl]}"`);
      expect(html).toContain(lvl === 0 ? "data-view=\"details\"" : "data-view=\"grid\"");
    }
  });

  it("accumulates large streamed batches in O(batch) without stack overflow and caps folder-size IPC names", () => {
    const mk = (i: number, isDir: boolean): FileEntry => ({
      name: `${isDir ? "dir" : "file"}_${i}`,
      isDir,
      isSymlink: false,
      isHidden: false,
      size: 0,
      modified: 1_700_000_000_000,
      created: 1_700_000_000_000,
    });
    const acc = createStreamAccumulator();
    const bigBatch = Array.from({ length: 70_000 }, (_, i) => mk(i, i % 2 === 0));
    pushStreamEntries(acc, bigBatch, true);
    expect(acc.entries.length).toBe(70_000);
    expect(acc.foldersDone).toBe(35_000);
    expect(acc.filesDone).toBe(35_000);

    // Incremental batch appends without rescanning existing entries; restart resets cleanly.
    pushStreamEntries(acc, [mk(70_001, true), mk(70_002, false)], false);
    expect(acc.entries.length).toBe(70_002);
    expect(acc.foldersDone).toBe(35_001);
    expect(acc.filesDone).toBe(35_001);

    pushStreamEntries(acc, [mk(0, false)], true);
    expect(acc.entries.length).toBe(1);
    expect(acc.foldersDone).toBe(0);
    expect(acc.filesDone).toBe(1);

    const capped = capFolderSizeRequestNames(bigBatch);
    expect(capped.length).toBe(4_000);
    expect(capped[0]).toBe("dir_0");
    expect(capped.every((n) => n.startsWith("dir_"))).toBe(true);
  });

  it("never restarts folderSizesStart on idle drive ticks or same-directory updates", () => {
    const req = {
      pathKey: "c:/projects",
      namesSig: "Big\0Small",
      allowRemote: true,
      wantSizes: true,
    };
    expect(shouldStartFolderSizes(null, req)).toBe(true);
    // Identical path + subfolders + policy (e.g. drive free-space tick) must not restart folder size walks.
    expect(shouldStartFolderSizes(req, { ...req })).toBe(false);
    // Adding a new subfolder or navigating triggers an incremental check.
    expect(shouldStartFolderSizes(req, { ...req, namesSig: "Big\0New\0Small" })).toBe(true);
    expect(shouldStartFolderSizes(req, { ...req, pathKey: "c:/projects/big" })).toBe(true);
    expect(shouldStartFolderSizes(req, { ...req, wantSizes: false })).toBe(false);

    // Source regression guard: never pass `refresh = same` to folderSizesStart.
    expect(fileViewSrc).toContain("api.folderSizesStart(current.path, names, false, policy)");
    expect(fileViewSrc).toContain("folderSizesFrontierWarm(current.path");
    // Main-thread freeze isolation: large listings & column updates run off the synchronous UI critical path.
    expect(fileViewSrc).toContain("sharedListingWorker.schedule(");
    expect(fileViewSrc).toContain("LISTING_WORKER_THRESHOLD");
    expect(fileViewSrc).toContain("[prefetchOn, loading, selected, path, current?.path]");
    // Inline rename click must never steal focus to scroller or re-select all on subsequent clicks.
    expect(fileViewSrc).toContain('closest?.(".rename-input, input, textarea, select, [contenteditable]")');
    expect(fileViewSrc).toContain("renameInitRef.current !== e.name");
    expect(fileViewSrc).toContain('{ id: "settings", label: "Settings", icon: "settings"');
  });
});
