// The folder view: a virtualized details list or thumbnail grid. Only the
// rows on screen (plus a small overscan) exist in the DOM, so a folder with
// 100,000 files scrolls as smoothly as one with ten.

import { sk, skShift } from "../util/shortcutText";
import { useChrome } from "../util/chrome";
import { viewLevelOf } from "../util/viewLevel";
import { VIDEO_EXTS } from "../util/thumbKinds";
import { createNotice, createPacer, loadingNotice, recallVisit, refreshMinMs, rememberVisit } from "../util/progressive";
import { wheelSteps } from "../util/zoomKeys";
import { useVirtualizer } from "@tanstack/react-virtual";
import { SelectGroup } from "./SelectGroup";
import { fileToolsItems } from "./toolsOpen";
import { startTransition, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { computeTileMoveMs, type TilePos } from "../util/tileMotion";
import { changedSince, followFiles, useLive } from "../util/liveFiles";
import { api, on, type FileEntry, type FolderSize, type Listing } from "../api";
import {
  ICON_PX,
  VIEW_LEVELS,
  createPath,
  compressPaths,
  deletePaths,
  extractAndOpenTerminal,
  extractArchive,
  isArchiveName,
  openFile,
  openSshFile,
  promptText,
  renamePath,
  showPermissions,
  showProperties,
  useStore,
} from "../store";
import { useSelectionBand } from "./useSelectionBand";
import { facets as facetsOf, isFiltering } from "../util/filter";
import { LISTING_WORKER_THRESHOLD, nextListingSeq, runListingPipelineSync, sharedListingWorker } from "../util/listingPipeline";
import { useSplit } from "../split/state";
import { formatDuration, formatSize, kindOf } from "../util/format";
import { cellValue } from "../util/cellValue";
import { flipRange, toggled } from "../util/checkSelect";
import { columnDef, hideColumn, moveColumn, moveColumnTo, showColumn, widthOf, type ColumnDef } from "../util/columns";
import { columnFacets } from "../util/columnFilter";
import { columnsPerFolder } from "../folderViews";
import { ColumnFilter } from "./ColumnFilter";
import { getSplitScroll, getTabScroll, rememberSplitScroll, rememberTabScroll } from "../util/scrollMemory";
import { pruneThumbsOutsideFrontier } from "../util/thumbQueue";
import { peekInstantListing, putInstantListing, putInstantListingsBatch, saveBootListing } from "../util/instantListingCache";
import {
  clearSessionSizes,
  mergeFolderSizeEvent,
  peekSessionFolderSizes,
  rememberSessionFolderSize,
  rememberSessionFolderSizesBatch,
  trimSessionSizes,
} from "../util/sessionFolderSizes";
import { seedCachedFolderStatsBatch } from "./DetailsPane";
import {
  canAutoCalculateRemoteFolderSizes,
  isServerNetworkOrMobilePath,
} from "../util/remoteSizingPolicy";
import { adv } from "../settings/advanced";
import { closestIndex, nextText } from "../util/typeFind";
import { taskFromSelection } from "./tasksUtil";

/** Pure helper computing mobile touch row height & thumbnail/icon sizes by density tier. */
export function mobileRowMetrics(
  density: string | undefined,
  customRow: number,
  zoom: number,
): { rowHeight: number; thumbPx: number; iconPx: number } {
  const base = density === "ultraCompact" ? 46 : density === "compact" ? 58 : 74;
  const thumbBase = density === "ultraCompact" ? 28 : density === "compact" ? 36 : 44;
  const iconBase = density === "ultraCompact" ? 22 : density === "compact" ? 28 : 32;
  const target = customRow > 0 ? Math.max(42, customRow) : base;
  return {
    rowHeight: Math.round(target * zoom),
    thumbPx: Math.max(24, Math.round(thumbBase * zoom)),
    iconPx: Math.max(18, Math.round(iconBase * zoom)),
  };
}
import { LockedCard } from "./Locks";
import { MacAccessHelp } from "./MacAccess";
import { grantMobileConsent, isMobileConsented, isMobilePath, mobileDeviceRoot } from "../util/mobileConsent";
import { commandsFor, keyFor } from "../settings/keys";
import { beginDrag, cancelPendingDrag, type DragPayload } from "../dnd";
import { createDoublePressTracker, resolveFolderOpenClicks, type ClickCount } from "../util/doublePress";
import { analyzeLocation, archiveUrl, dirKey, insideArchive, isArchiveFile, isArchiveLoc, isRemote, isSshLoc, baseName, joinPath, parentPath, remoteLabel, splitArchive } from "../util/path";
import { classifyRemoteFile } from "../util/remoteFileKind";
import { useTerminal } from "../terminal/state";
import { takeSelection } from "../util/unload";
import {
  getAllSelectedPaths,
  getFolderSelection,
  getOtherSelectionSummary,
  rememberFolderSelection,
} from "../util/folderSelection";
import { reconcileListing } from "../util/reconcileListing";
import {
  attributeDeviceError,
  disconnectedBannerCopy,
  disconnectedDeviceForPath,
  looksLikeDisconnectErrorText,
  markPathLive,
  unmarkPathLive,
} from "../util/deviceConnection";
import { usePulse } from "../util/pulse";
import { COLUMN_MAX_WIDTH } from "../util/limits";
import { openGlobalContextMenu, updateGlobalContextMenu, type MenuItem } from "./ContextMenu";
import { Thumb } from "./Thumb";
import { ScrollVelocityTracker, adaptiveScrollPlan } from "../util/scrollVelocity";
import { bumpThumbGeneration, setScrollingFast, setViewportRange, syncThumbGeneration } from "../util/thumbQueue";
import { prefetchShell, sameShell, useShellItems } from "./shellMenu";
import { shellPrefetch } from "../util/shellCache";
import { loadOpener, openerApplies, openerHint, peekOpener, showOpener } from "../util/opener";
import { Icon } from "./Icons";
import { shareOutside, useMobile } from "../util/device";
import { clampUiIconSize } from "../util/limits";

/** How each icon level lays out its items. */
function layoutFor(level: string, thumbPx: number, scale = 1, baseIcon = 16) {
  if (level === "list") {
    const icon = Math.round(baseIcon * scale);
    return { mode: "inline" as const, w: Math.round(230 * scale) + Math.max(0, icon - 16), h: Math.max(Math.round(24 * scale), icon + 8), icon };
  }
  if (level === "small") return { mode: "inline" as const, w: 270, h: 44, icon: 32 };
  return { mode: "tile" as const, w: thumbPx + 28, h: thumbPx + 50, icon: thumbPx };
}

export { clearSessionSizes, trimSessionSizes };

const EMPTY_SEL = new Set<string>();
const MAX_LIVE_DIFF_ENTRIES = 50_000;
const MAX_SIZE_IPC_NAMES = 4_000;

export interface StreamAccumulator {
  entries: FileEntry[];
  foldersDone: number;
  filesDone: number;
}

export function createStreamAccumulator(): StreamAccumulator {
  return { entries: [], foldersDone: 0, filesDone: 0 };
}

/** O(batch) incremental stream accumulation (avoids O(N^2) scans and argument-spread stack limits). */
export function pushStreamEntries(acc: StreamAccumulator, batch: FileEntry[], restart: boolean): void {
  if (restart) {
    acc.entries = batch.slice();
    let folders = 0;
    let files = 0;
    for (let i = 0; i < acc.entries.length; i++) {
      if (acc.entries[i].isDir) folders++;
      else files++;
    }
    acc.foldersDone = folders;
    acc.filesDone = files;
    return;
  }
  for (let i = 0; i < batch.length; i++) {
    const e = batch[i];
    acc.entries.push(e);
    if (e.isDir) acc.foldersDone++;
    else acc.filesDone++;
  }
}

/** Pure helper deciding whether FileView should invoke `folderSizesStart` (never re-triggering on idle drive ticks or unchanged subfolder lists). */
export function shouldStartFolderSizes(
  prev: { pathKey: string; namesSig: string; allowRemote: boolean; wantSizes: boolean } | null,
  next: { pathKey: string; namesSig: string; allowRemote: boolean; wantSizes: boolean },
): boolean {
  if (!next.wantSizes) return false;
  if (!prev) return true;
  return (
    prev.pathKey !== next.pathKey ||
    prev.namesSig !== next.namesSig ||
    prev.allowRemote !== next.allowRemote ||
    prev.wantSizes !== next.wantSizes
  );
}

/** Cap initial folder-size IPC probes on massive directories so 1M folders open without JSON IPC stalls. */
export function capFolderSizeRequestNames(entries: FileEntry[], limit = MAX_SIZE_IPC_NAMES): string[] {
  const names: string[] = [];
  for (let i = 0; i < entries.length && names.length < limit; i++) {
    const e = entries[i];
    if (e.isDir && !e.isSymlink) names.push(e.name);
  }
  return names;
}

let listTickets = 0;

export function FileView({
  path,
  paneSlot = 0,
  paneTabId,
  paneHistoryIndex,
  onPaneNavigate,
  onPaneNewTab,
}: {
  path: string;
  paneSlot?: number;
  paneTabId?: string;
  paneHistoryIndex?: number;
  onPaneNavigate?: (p: string) => void;
  onPaneNewTab?: (p: string, opts?: { background?: boolean }) => void;
}) {
  const paneFocused = useSplit((s) => (s.allowed ? (s.history[0] ?? 0) === paneSlot : paneSlot === 0));
  const settings = useStore((s) => s.settings)!;
  const budgetIntensity = useStore((s) => s.budget?.intensity ?? 50);
  const key = dirKey(path);
  const version = useStore((s) => s.dirVersion[key] ?? 0);
  const forceVersion = useStore((s) => s.dirForceVersion[key] ?? 0);
  const dirPatch = useStore((s) => s.dirPatch[key]);
  const devices = useStore((s) => s.devices);
  const devicesLoaded = useStore((s) => s.devicesLoaded);
  const drivesLoaded = useStore((s) => s.drivesLoaded);
  const info = useStore((s) => s.info);
  const clipboard = useStore((s) => s.clipboard);
  const pins = useStore((s) => s.pins);
  const drives = useStore((s) => s.drives);
  const connectionState = useStore((s) => s.connectionState);
  const allowRemoteSizes = canAutoCalculateRemoteFolderSizes(settings, connectionState);
  const places = useStore((s) => s.places);
  const sort = useStore((s) => s.sort);
  const filter = useStore((s) => s.filter);
  const command = useStore((s) => s.command);
  const pendingSelect = useStore((s) => s.pendingSelect);
  const pendingSelectMore = useStore((s) => s.pendingSelectMore);
  const storeNav = useStore.getState().navigate;
  const storeNewTab = useStore.getState().newTab;
  const { setSelection, setClipboard, startTransfer, pasteInto, togglePin, addRecent, showToast, setSort, setViewLevel } =
    useStore.getState();
  const navigate = useCallback(
    (p: string, opts?: { replace?: boolean }) => {
      if (paneSlot > 0 && onPaneNavigate && !p.startsWith("fast://")) {
        onPaneNavigate(p);
        return;
      }
      storeNav(p, opts);
    },
    [paneSlot, onPaneNavigate, storeNav],
  );
  const newTab = useCallback(
    (p?: string, opts?: { background?: boolean }) => {
      if (paneSlot > 0 && onPaneNewTab && p && !p.startsWith("fast://")) {
        onPaneNewTab(p, opts);
        return;
      }
      storeNewTab(p, opts);
    },
    [paneSlot, onPaneNewTab, storeNewTab],
  );

  const folderView = useStore((s) => s.folderView);
  const level = VIEW_LEVELS[Math.max(0, Math.min(VIEW_LEVELS.length - 1, viewLevelOf(settings, folderView)))];
  const thumbPx = ICON_PX[level] ?? settings.performance.thumbnailSize;
  // Details and List have sizes of their own (zooming changes them before it changes the view).
  const sizePct = adv<number>(settings, level === "details" ? "view.zoomDetails" : "view.zoomList");
  const phoneLayout = useMobile();
  const baseUiIcon = clampUiIconSize(adv<number>(settings, "ui.iconSize"));
  const zoom = (level === "details" || level === "list") && !phoneLayout ? Math.max(0.5, Math.min(2, sizePct / 100)) : 1;
  const tileLayout = layoutFor(level, thumbPx, zoom, baseUiIcon);
  // The phone layout has two shapes: a list of two-line rows, and a grid of icons.
  const mobile = useMobile();
  const details = level === "details" || (mobile && (level === "list" || level === "small"));
  const selecting = useStore((s) => s.selecting);
  const setSelecting = (on: boolean) => useStore.setState({ selecting: on });

  const [listing, setListingRaw] = useState<Listing | null>(() => peekInstantListing(path, settings.general.showHidden));
  const listingRef = useRef<Listing | null>(listing);
  const partialStreamRef = useRef(false);
  const tabScrollMeta = useStore((s) => {
    if (paneSlot > 0) return "";
    const t = s.tabs.find((tab) => tab.id === s.activeTab);
    return t ? `${t.id}\0${t.historyIndex}` : "";
  });
  const scrollCtx = useMemo(() => {
    if (paneSlot > 0) {
      if (paneTabId) return { isSplit: false as const, id: `pane:${paneSlot}:${paneTabId}`, idx: paneHistoryIndex ?? 0 };
      return { isSplit: true as const, id: `split:${paneSlot}:${dirKey(path)}`, idx: 0 };
    }
    const sep = tabScrollMeta.indexOf("\0");
    if (sep < 0) return { isSplit: false as const, id: "", idx: 0 };
    return { isSplit: false as const, id: tabScrollMeta.slice(0, sep), idx: Number(tabScrollMeta.slice(sep + 1)) };
  }, [paneSlot, paneTabId, paneHistoryIndex, path, tabScrollMeta]);
  const scrollKey = scrollCtx.isSplit ? scrollCtx.id : `${scrollCtx.id}:${scrollCtx.idx}`;
  const scrollCtxRef = useRef(scrollCtx);
  scrollCtxRef.current = scrollCtx;
  const pendingScrollRef = useRef<number | null>(null);
  const restoringScrollRef = useRef(false);
  const prevScrollKeyRef = useRef<string | null>(null);
  const loadingRef = useRef(false);
  const setListing = useCallback((updater: Listing | null | ((prev: Listing | null) => Listing | null)) => {
    setListingRaw((prev) => {
      const next = typeof updater === "function" ? updater(prev) : updater;
      listingRef.current = next;
      return next;
    });
  }, []);
  const instantHit = peekInstantListing(path, settings.general.showHidden);
  const [error, setError] = useState<string | null>(null);
  const [focusName, setFocusName] = useState<string | null>(null);
  const [selState, setSelState] = useState<{ dir: string; names: Set<string> }>(() => ({
    dir: path,
    names: getFolderSelection(path),
  }));
  const selected = selState.dir === path ? selState.names : EMPTY_SEL;
  const setSelected = useCallback(
    (update: Set<string> | ((prev: Set<string>) => Set<string>)) => {
      setSelState((cur) => {
        const base = cur.dir === path ? cur.names : EMPTY_SEL;
        const next = typeof update === "function" ? update(base) : update;
        rememberFolderSelection(path, next);
        return { dir: path, names: next };
      });
    },
    [path],
  );
  const clearAllSelections = useCallback(() => {
    useStore.getState().clearAllSelection();
    setSelState({ dir: path, names: EMPTY_SEL });
    setFocusName(null);
    lastSet.current = EMPTY_SEL;
    base.current = new Set();
  }, [path]);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [group, setGroup] = useState<"select" | "deselect" | null>(null);
  // The selection from before the last time it was cleared or replaced as a whole, for "Restore selection" (Num /).
  const lastSelection = useRef<{ now: Set<string>; before: Set<string> }>({ now: new Set(), before: new Set() });
  const [width, setWidth] = useState(800);
  // The columns this folder shows: its own choice, else the one for all folders (always that one when "same columns in every folder" is on).
  const chrome = useChrome();
  const ownColumns = columnsPerFolder(settings);
  const rawColumnSet = useStore((s) => (ownColumns ? s.folderViews[path]?.columns : undefined) ?? s.columnSet);
  const columnSet = useMemo(
    () => (chrome === "simplified" && !ownColumns ? { ...rawColumnSet, order: ["name", "size", "modified"] } : rawColumnSet),
    [chrome, ownColumns, rawColumnSet],
  );
  const [colFilterOpen, setColFilterOpen] = useState<{ id: string; x: number; y: number } | null>(null);
  const [dragCol, setDragCol] = useState<{ id: string; to: number } | null>(null);
  const headerRef = useRef<HTMLDivElement>(null);
  const justDragged = useRef(false);
  const [liveWidths, setLiveWidths] = useState<Record<string, number>>({});
  const checks = adv<boolean>(settings, "files.checkboxes") && !mobile;
  const continuousSelect = adv<string>(settings, "files.selectionMode") === "continuous" && !checks && !mobile;
  const folderOpenClicks = resolveFolderOpenClicks(
    settings.advanced["files.folderOpenClicks"],
    adv<boolean>(settings, "files.singleClickFolders"),
    adv<boolean>(settings, "files.singleClickOpen"),
    Object.prototype.hasOwnProperty.call(settings.advanced, "files.folderOpenClicks"),
  );
  const clicksToOpen = (e: FileEntry): ClickCount => (e.isDir ? folderOpenClicks : adv<boolean>(settings, "files.singleClickOpen") ? 1 : 2);
  const singleOpen = (e: FileEntry) => clicksToOpen(e) === 1;
  const anchor = useRef(0);
  const cursor = useRef(0);
  const scroller = useRef<HTMLDivElement>(null);
  const typeahead = useRef({ text: "", at: 0 });
  // Type to find (off unless switched on): the typed text, shown in a small label while it lasts.
  const typeFind = adv<boolean>(settings, "files.typeFind");
  const [findText, setFindText] = useState("");
  const findTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const menuTicket = useRef(0);
  const { fetchFor, peek } = useShellItems();

  const [extra, setExtra] = useState<Record<string, Record<string, string>>>({});
  const asked = useRef(new Set<string>());
  const applyReconciledListing = useCallback(
    (incoming: Listing) => {
      putInstantListing(incoming, settings.general.showHidden);
      if (useStore.getState().tabs.find((t) => t.id === useStore.getState().activeTab)?.location === incoming.path) {
        saveBootListing(incoming, settings.general.showHidden);
      }
      setListing((prev) => {
        const res = reconcileListing(prev, incoming);
        if (res.listing === prev) return prev;
        if (res.changedNames.size > 0) {
          for (const key of [...asked.current]) {
            const sep = key.indexOf("\0");
            const name = sep >= 0 ? key.slice(0, sep) : key;
            if (res.changedNames.has(name)) asked.current.delete(key);
          }
          setExtra((old) => {
            let mutated = false;
            const next = { ...old };
            for (const name of res.changedNames) {
              if (name in next) {
                delete next[name];
                mutated = true;
              }
            }
            return mutated ? next : old;
          });
        }
        return res.listing;
      });
    },
    [setListing, settings.general.showHidden],
  );

  // ---- Loading ------------------------------------------------------------
  const progressive = adv<boolean>(settings, "files.progressiveLoad");
  const [loading, setLoading] = useState(false);
  loadingRef.current = loading;
  const refreshMs = refreshMinMs(settings);
  const seenForceRef = useRef<Record<string, number>>({});
  const seenShowHiddenRef = useRef(settings.general.showHidden);
  useEffect(() => {
    let alive = true;
    let off: (() => void) | undefined;
    const forceRefresh = forceVersion > (seenForceRef.current[key] ?? 0);
    seenForceRef.current[key] = forceVersion;
    if (forceRefresh) {
      const ctx = scrollCtxRef.current;
      const saved = ctx.isSplit ? getSplitScroll(ctx.id) : getTabScroll(ctx.id, ctx.idx);
      const curTop = scroller.current?.scrollTop ?? 0;
      const keepTop = Math.max(curTop, saved);
      if (keepTop > 0) pendingScrollRef.current = keepTop;
    }
    const hiddenChanged = seenShowHiddenRef.current !== settings.general.showHidden;
    seenShowHiddenRef.current = settings.general.showHidden;
    const hotHit = !forceRefresh && !hiddenChanged ? peekInstantListing(path, settings.general.showHidden) : null;
    if (hotHit && (!listingRef.current || dirKey(listingRef.current.path) !== key)) {
      setListing(hotHit);
    }
    const isSameDirQuiet = ((!!listingRef.current && dirKey(listingRef.current.path) === key) || !!hotHit) && !hiddenChanged && !forceRefresh;
    const ticket = progressive && !isSameDirQuiet ? ++listTickets : undefined;
    setError(null);
    const startedAt = Date.now();
    const visit = recallVisit(path);
    const pacer = createPacer(refreshMs);
    let over = false;
    const finish = () => {
      // Every item is in: nothing may announce "still loading" afterwards (the notice's timer, a waiting redraw).
      over = true;
      notice.stop();
      pacer.cancel();
      setLoading(false);
      if (useStore.getState().loadingDir?.path === path) useStore.setState({ loadingDir: null });
    };
    if (isSameDirQuiet) {
      // Quietly reconcile updated/added/removed files in the background without wiping columns, showing loading bars, or resetting interaction.
      void (async () => {
        try {
          const l = await api.listDir(path, undefined, forceRefresh);
          if (alive) {
            partialStreamRef.current = false;
            applyReconciledListing(l);
            if (isSshLoc(l.path)) void useTerminal.getState().openForSsh(l.path);
          }
        } catch (e) {
          const msg = String(e);
          if (looksLikeDisconnectErrorText(msg)) useStore.getState().refreshDrives();
          if (alive && !listingRef.current) setError(msg);
        }
      })();
      return () => {
        alive = false;
        pacer.cancel();
      };
    }
    // A folder that takes a moment says so (a phone hands its list over all at once, so nothing else would show):
    // not for one that opens at once, which would only flash.
    const show = () => {
      if (!alive || over || useStore.getState().loadingDir?.path === path) return;
      useStore.setState({ loadingDir: { path, done: 0, total: visit?.count ?? 0, totalFrom: visit ? "last-visit" : undefined, lastMs: visit?.ms, startedAt } });
    };
    const notice = createNotice(show);
    void (async () => {
      if (ticket !== undefined) {
        try {
          // Listen before asking, so the first batch cannot be missed.
          const streamAcc = createStreamAccumulator();
          let paintedInitialLargeStream = false;
          const un = await on("dir-chunk", (c) => {
            if (!alive || c.ticket !== ticket) return;
            pushStreamEntries(streamAcc, c.entries, !!c.restart);
            const fromSystem = c.total > 0;
            const total = fromSystem ? c.total : visit && visit.count > c.done ? visit.count : 0;
            if (c.entries.length === 0) {
              if (!over && total > 0) {
                setLoading(true);
                useStore.setState({
                  loadingDir: {
                    path,
                    done: c.done,
                    foldersDone: streamAcc.foldersDone,
                    filesDone: streamAcc.filesDone,
                    total,
                    totalFrom: fromSystem ? "system" : "last-visit",
                    lastMs: visit?.ms,
                    startedAt,
                  },
                });
              }
              return;
            }
            // Batches are drawn at a steady pace, the latest one standing for those skipped, so a fast device cannot
            // keep a slow computer busy redrawing. Past 50k items, paint initial rows immediately then keep updating
            // the progress counter in O(1) without repeatedly re-sorting huge partial arrays mid-flight.
            pacer.push(() => {
              if (!alive || over) return;
              const t = performance.now();
              partialStreamRef.current = true;
              if (streamAcc.entries.length <= MAX_LIVE_DIFF_ENTRIES || !paintedInitialLargeStream) {
                const capPreview = streamAcc.entries.length > MAX_LIVE_DIFF_ENTRIES;
                paintedInitialLargeStream = capPreview;
                const snapshot = capPreview ? streamAcc.entries.slice(0, MAX_LIVE_DIFF_ENTRIES) : streamAcc.entries.slice();
                setListing({ path, parent: parentPath(path), entries: snapshot, cached: false });
              }
              setLoading(true);
              useStore.setState({
                loadingDir: {
                  path,
                  done: c.done,
                  foldersDone: streamAcc.foldersDone,
                  filesDone: streamAcc.filesDone,
                  total,
                  totalFrom: total ? (fromSystem ? "system" : "last-visit") : undefined,
                  lastMs: visit?.ms,
                  startedAt,
                },
              });
              requestAnimationFrame(() => pacer.drew(performance.now() - t));
            });
          });
          if (!alive) {
            un();
            return;
          }
          off = un;
          const l = await api.listDir(path, ticket, forceRefresh);
          pacer.cancel();
          if (alive) {
            partialStreamRef.current = false;
            const finalEntries = l.streamed ? streamAcc.entries : l.entries;
            applyReconciledListing({ ...l, entries: finalEntries });
            if (isSshLoc(l.path)) void useTerminal.getState().openForSsh(l.path);
            if (Date.now() - startedAt > 800) rememberVisit(path, finalEntries.length, Date.now() - startedAt);
          }
        } catch (e) {
          pacer.cancel();
          const msg = String(e);
          if (msg.includes("Cancelled.")) return;
          if (looksLikeDisconnectErrorText(msg)) useStore.getState().refreshDrives();
          if (alive) setError(msg);
        } finally {
          off?.();
          off = undefined;
          if (alive) finish();
        }
        return;
      }
      try {
        const l = await api.listDir(path, ticket, forceRefresh);
        pacer.cancel();
        if (alive) {
          partialStreamRef.current = false;
          applyReconciledListing(l);
          if (isSshLoc(l.path)) void useTerminal.getState().openForSsh(l.path);
          if (Date.now() - startedAt > 800) rememberVisit(path, l.entries.length, Date.now() - startedAt);
        }
      } catch (e) {
        pacer.cancel();
        const msg = String(e);
        if (msg.includes("Cancelled.")) return;
        if (looksLikeDisconnectErrorText(msg)) useStore.getState().refreshDrives();
        if (alive) setError(msg);
      } finally {
        if (alive) finish();
      }
    })();
    return () => {
      alive = false;
      pacer.cancel();
      off?.();
      if (ticket !== undefined) void api.listDirCancel(ticket).catch(() => {});
      finish();
    };
  }, [path, version, settings.general.showHidden, progressive]);

  // Apply background watcher & cache-revalidation pushes silently in-place without calling listDir again.
  const seenPatchSeqRef = useRef<Map<string, number>>(new Map());
  useEffect(() => {
    if (!dirPatch || dirKey(dirPatch.listing.path) !== key) return;
    if ((seenPatchSeqRef.current.get(key) ?? 0) >= dirPatch.seq) return;
    seenPatchSeqRef.current.set(key, dirPatch.seq);
    if (seenPatchSeqRef.current.size > 128) {
      const oldest = seenPatchSeqRef.current.keys().next().value;
      if (oldest !== undefined) seenPatchSeqRef.current.delete(oldest);
    }
    partialStreamRef.current = false;
    applyReconciledListing(dirPatch.listing);
  }, [dirPatch, key, applyReconciledListing]);

  const prevNavPath = useRef<string | null>(null);
  useEffect(() => {
    if (prevNavPath.current !== null && prevNavPath.current !== path) {
      bumpThumbGeneration();
      void api.thumbsCancelGeneration().then(syncThumbGeneration).catch(() => {});
    }
    prevNavPath.current = path;
    // Restore selection scoped strictly to this folder (with suspend-resume taking priority if set).
    const resumed = takeSelection(path, parentPath, baseName);
    const restored = resumed ? new Set(resumed) : getFolderSelection(path);
    if (resumed) rememberFolderSelection(path, restored);
    lastSelection.current = { now: restored, before: new Set() };
    base.current = new Set(restored);
    lastSet.current = null;
    setFocusName(null);
    setSelState({ dir: path, names: restored });
    setRenaming(null);
    useStore.setState({ selecting: false });
    // On a phone, focusing would do nothing useful and can bring up the keyboard's accessory bar.
    // Only focus when this pane is the active split pane so slot 0 never steals focus from split panes.
    if (!mobile && paneFocused) scroller.current?.focus();
  }, [path]); // eslint-disable-line react-hooks/exhaustive-deps

  // Save/restore scroll offset per (tabId, historyIndex) — covers tab switches, back/forward, Ctrl+Shift+T, and refresh.
  useLayoutEffect(() => {
    if (prevScrollKeyRef.current === scrollKey) return;
    prevScrollKeyRef.current = scrollKey;
    const saved = scrollCtx.isSplit ? getSplitScroll(scrollCtx.id) : getTabScroll(scrollCtx.id, scrollCtx.idx);
    pendingScrollRef.current = saved > 0 ? saved : null;
    const el = scroller.current;
    if (el) {
      restoringScrollRef.current = true;
      el.scrollTop = saved;
      restoringScrollRef.current = false;
    }
  }, [scrollKey, scrollCtx]);
  // Leaving the folder view (to Settings, another page) ends select mode.
  useEffect(() => () => { if (paneSlot === 0) useStore.setState({ selecting: false }); }, [paneSlot]);

  const current = (listing && dirKey(listing.path) === key ? listing : null) ?? instantHit;

  // Warm parent & immediate subfolders only after the active folder finishes loading so cold loads stay instant.
  useEffect(() => {
    if (!current || loading || isRemote(current.path) || isArchiveLoc(current.path)) return;
    let alive = true;
    const timer = setTimeout(() => {
      void api
        .listDirFrontierWarm(current.path, 12)
        .then((batch) => {
          if (alive && batch.length > 0) {
            putInstantListingsBatch(batch, settings.general.showHidden);
          }
        })
        .catch(() => {});
      void api
        .folderSizesFrontierWarm(current.path, 24)
        .then((warm) => {
          if (!alive) return;
          if (warm.folderSizes.length > 0) {
            rememberSessionFolderSizesBatch(warm.folderSizes);
            setFolderSizes((prev) => {
              let changed = false;
              const next = { ...prev };
              for (const m of warm.folderSizes) {
                if (dirKey(m.dir) !== key) continue;
                const merged = mergeFolderSizeEvent(next[m.name], m);
                if (merged !== next[m.name]) {
                  next[m.name] = merged;
                  changed = true;
                }
              }
              return changed ? next : prev;
            });
          }
          if (warm.folderStats.length > 0) {
            seedCachedFolderStatsBatch(warm.folderStats);
          }
        })
        .catch(() => {});
    }, 120);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [current?.path, loading, settings.general.showHidden]);

  // ---- Folder sizes: measured in the background, shown as they arrive -----
  const wantSizes = adv<boolean>(settings, "files.folderSizes");
  const [folderSizes, setFolderSizes] = useState<Record<string, FolderSize>>({});
  const sizedPath = useRef("");
  const lastSizeReqRef = useRef<{ pathKey: string; namesSig: string; allowRemote: boolean; wantSizes: boolean } | null>(null);
  // Sizes seen this session, so a folder revisited shows them before anything is asked.
  const remember = adv<boolean>(settings, "files.sizeCache");
  // The sizes the app remembers are sent the instant they are asked for. The ear for them must be open first,
  // or a size sent in that gap is lost and the folder shows "…" until it is next measured.
  const listening = useRef<Promise<unknown>>(Promise.resolve());
  const pendingSizesRef = useRef<Record<string, FolderSize>>({});
  const sizeFlushRafRef = useRef(0);
  useEffect(() => {
    if (!wantSizes) return;
    const flushSizes = () => {
      sizeFlushRafRef.current = 0;
      const batch = pendingSizesRef.current;
      const keys = Object.keys(batch);
      if (keys.length === 0) return;
      pendingSizesRef.current = {};
      setFolderSizes((prev) => {
        let changed = false;
        const next = { ...prev };
        for (const name of keys) {
          const merged = mergeFolderSizeEvent(next[name], batch[name]);
          if (merged !== next[name]) {
            next[name] = merged;
            changed = true;
          }
        }
        return changed ? next : prev;
      });
    };
    const off = on("folder-size", (m) => {
      if (dirKey(m.dir) !== key) return;
      if (remember) rememberSessionFolderSize(m);
      pendingSizesRef.current[m.name] = mergeFolderSizeEvent(pendingSizesRef.current[m.name], m);
      if (!sizeFlushRafRef.current) {
        sizeFlushRafRef.current = requestAnimationFrame(flushSizes);
      }
    });
    listening.current = off;
    return () => {
      if (sizeFlushRafRef.current) {
        cancelAnimationFrame(sizeFlushRafRef.current);
        sizeFlushRafRef.current = 0;
      }
      pendingSizesRef.current = {};
      void off.then((f) => f());
    };
  }, [path, wantSizes, remember]);
  useEffect(() => {
    if (!current || !wantSizes || isArchiveLoc(current.path)) return;
    const onNetOrRemote = isServerNetworkOrMobilePath(current.path, drives);
    const same = sizedPath.current === current.path;
    sizedPath.current = current.path;
    if (!same) setFolderSizes(remember ? { ...(peekSessionFolderSizes(current.path) ?? {}) } : {});
    if (onNetOrRemote && !allowRemoteSizes && !remember) return;
    // Wait until streaming finishes only for very large directories; otherwise request visible folders immediately.
    if (loading && current.entries.length > 500) return;
    const rawNames = capFolderSizeRequestNames(current.entries);
    // Prioritize folders currently near the top of the viewport before off-screen folders.
    const visSlice = entriesRefForSizes.current;
    const visSet = new Set<string>();
    const prioritized: string[] = [];
    if (visSlice.length) {
      for (const n of visSlice) {
        if (!visSet.has(n)) {
          visSet.add(n);
          prioritized.push(n);
        }
      }
    }
    for (const n of rawNames) {
      if (!visSet.has(n)) prioritized.push(n);
    }
    const names = prioritized.slice(0, MAX_SIZE_IPC_NAMES);
    const reqSpec = {
      pathKey: dirKey(current.path),
      namesSig: names.join("\0"),
      allowRemote: allowRemoteSizes,
      wantSizes,
    };
    if (!shouldStartFolderSizes(lastSizeReqRef.current, reqSpec)) return;
    lastSizeReqRef.current = reqSpec;
    if (names.length) {
      const policy = {
        remember: adv<boolean>(settings, "files.sizeCache"),
        freshSecs: adv<number>(settings, "files.sizeCacheFreshMin") * 60,
        maxEntries: adv<number>(settings, "files.sizeCacheMax"),
      };
      // Never pass `refresh = true` merely because we stayed in the same directory; incremental cache
      // reuse preserves 100GB totals and updates only modified subfolders quietly.
      void listening.current.catch(() => {}).then(() => api.folderSizesStart(current.path, names, false, policy)).catch(() => {});
    }
  }, [current, wantSizes, loading, allowRemoteSizes, drives]);

  const sized = useMemo(
    () =>
      current && wantSizes
        ? current.entries.map((e) => (e.isDir && folderSizes[e.name] ? { ...e, size: folderSizes[e.name].bytes } : e))
        : (current?.entries ?? []),
    [current, folderSizes, wantSizes],
  );
  // Details read from the files themselves (date accessed, dimensions, artist…), for the columns shown.
  const noDiskDetails = isRemote(path) || isArchiveLoc(path);
  const shown = useMemo(() => columnSet.order.map((id) => columnDef(id)).filter((d): d is ColumnDef => !!d), [columnSet]);
  // A column can sort by another's values (Length sorts by length in seconds).
  const sortDef = columnDef(sort.key);
  const sortSrc = (sortDef?.sortBy ? columnDef(sortDef.sortBy) : undefined) ?? sortDef;
  const sortNeedsDisk = !noDiskDetails && sortSrc?.source === "disk";
  // Columns being filtered by their values, and which of them are read from the files.
  const colFilterIds = Object.entries(filter.cols ?? {}).filter(([, v]) => v.length > 0).map(([id]) => id);
  const filterNeedsDisk = !noDiskDetails && colFilterIds.some((id) => columnDef(id)?.source === "disk");
  const wanted = useMemo(() => {
    const ids = noDiskDetails || !details ? [] : shown.filter((d) => d.source === "disk").map((d) => d.id);
    if (sortNeedsDisk && sortSrc && !ids.includes(sortSrc.id)) ids.push(sortSrc.id);
    for (const id of colFilterIds) if (columnDef(id)?.source === "disk" && !noDiskDetails && !ids.includes(id)) ids.push(id);
    return ids;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shown, noDiskDetails, details, sortNeedsDisk, sort.key, colFilterIds.join()]);
  const pathRef = useRef(path);
  pathRef.current = path;
  useEffect(() => {
    setExtra({});
    asked.current = new Set();
  }, [path, forceVersion]);
  const fetchDetails = (names: string[]) => {
    if (!wanted.length) return;
    const reqPath = path;
    const missing = names.filter((n) => wanted.some((k) => !asked.current.has(`${n}\0${k}`)));
    for (let at = 0; at < missing.length; at += 200) {
      const chunk = missing.slice(at, at + 200);
      for (const n of chunk) for (const k of wanted) asked.current.add(`${n}\0${k}`);
      void api
        .columnValues(reqPath, chunk, wanted)
        .then((rows) => {
          if (pathRef.current !== reqPath) return;
          startTransition(() => {
            setExtra((prev) => {
              const next = { ...prev };
              for (const r of rows) next[r.name] = { ...next[r.name], ...r.values };
              return next;
            });
          });
        })
        .catch(() => {
          if (pathRef.current !== reqPath) return;
          for (const n of chunk) for (const k of wanted) asked.current.delete(`${n}\0${k}`);
        });
    }
  };
  const useListingWorker = !!current && sized.length >= LISTING_WORKER_THRESHOLD;
  const sortOpts = useMemo(
    () => ({ natural: adv<boolean>(settings, "files.naturalSort"), caseSensitive: adv<boolean>(settings, "files.caseSensitive") }),
    [settings],
  );
  const [workerPipe, setWorkerPipe] = useState<{ path: string; entries: FileEntry[] } | null>(null);
  const pipeSeqRef = useRef(0);
  const entriesRefForSizes = useRef<string[]>([]);
  const latestDragStateRef = useRef<{ selected: Set<string>; entries: FileEntry[] }>({ selected: EMPTY_SEL, entries: [] });
  const workerExtra = sortNeedsDisk || filterNeedsDisk ? extra : undefined;
  const syncListed = useMemo(
    () => {
      if (!current) return [];
      if (useListingWorker) return null;
      return runListingPipelineSync({
        seq: 0,
        entries: sized,
        sortKey: sort.key,
        sortAsc: sort.asc,
        foldersFirst: settings.general.foldersFirst,
        sortOpts,
        filter,
        extra: workerExtra,
      }).listed;
    },
    // The fetched values only matter when sorting or filtering by one of them.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [current, sized, useListingWorker, sort, settings.general.foldersFirst, sortOpts, filter, sortNeedsDisk || filterNeedsDisk ? extra : null],
  );
  useEffect(() => {
    if (!current || !useListingWorker) {
      pipeSeqRef.current = nextListingSeq();
      sharedListingWorker.cancelBelow(pipeSeqRef.current);
      return;
    }
    // Use a module-level monotonic sequence so remounting FileView never drops jobs below sharedListingWorker.latestSeq.
    const seq = nextListingSeq();
    pipeSeqRef.current = seq;
    const targetPath = path;
    const scheduled = sharedListingWorker.schedule(
      {
        seq,
        entries: sized,
        sortKey: sort.key,
        sortAsc: sort.asc,
        foldersFirst: settings.general.foldersFirst,
        sortOpts,
        filter,
        extra: workerExtra,
        computeFacets: false,
      },
      (out) => {
        if (pathRef.current !== targetPath || pipeSeqRef.current !== out.seq) return;
        startTransition(() => {
          setWorkerPipe({ path: targetPath, entries: out.listed });
          if (out.facets && paneFocused) useStore.setState({ facets: out.facets });
        });
      },
    );
    if (!scheduled) {
      const fallback = runListingPipelineSync({
        seq,
        entries: sized,
        sortKey: sort.key,
        sortAsc: sort.asc,
        foldersFirst: settings.general.foldersFirst,
        sortOpts,
        filter,
        extra: workerExtra,
        computeFacets: false,
      });
      if (pathRef.current === targetPath && pipeSeqRef.current === seq) {
        startTransition(() => {
          setWorkerPipe({ path: targetPath, entries: fallback.listed });
          if (fallback.facets && paneFocused) useStore.setState({ facets: fallback.facets });
        });
      }
    }
    return () => {
      pipeSeqRef.current = nextListingSeq();
      sharedListingWorker.cancelBelow(pipeSeqRef.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [current, sized, useListingWorker, path, sort, settings.general.foldersFirst, sortOpts, filter, sortNeedsDisk || filterNeedsDisk ? extra : null]);

  const listed = useMemo(() => {
    if (!current) return [];
    if (syncListed !== null) return syncListed;
    if (workerPipe && workerPipe.path === path) return workerPipe.entries;
    return sized;
  }, [current, syncListed, workerPipe, path, sized]);

  // Files of this folder that are being written: their size (and date) are kept up to date, nothing else is touched.
  // The selector gives text, so the list only redraws when one of those files actually changed.
  const liveEnabled = adv<boolean>(settings, "live.enabled");
  const liveSizes = liveEnabled && details && adv<boolean>(settings, "live.sizes");
  const growingHere = useLive((st) =>
    !liveSizes
      ? ""
      : Object.values(st.files)
          .filter((l) => l.growing && parentPath(l.path) === path)
          .map((l) => `${l.path}:${l.size}`)
          .join("|"),
  );
  const entries = useMemo(() => {
    if (!growingHere) return listed;
    const files = useLive.getState().files;
    return listed.map((e) => {
      const l = e.isDir ? undefined : files[joinPath(path, e.name)];
      return l?.growing ? { ...e, size: l.size, modified: l.modified ?? e.modified } : e;
    });
  }, [listed, growingHere, path]);

  // Follow the files that the listing shows changing (new, grown, touched a moment ago).
  const lastListing = useRef<{ path: string; seen: Map<string, { size: number; modified: number | null }> } | null>(null);
  useEffect(() => {
    if (!current || loading || !liveEnabled || isRemote(path) || isArchiveLoc(path)) return;
    if (current.entries.length > MAX_LIVE_DIFF_ENTRIES) {
      lastListing.current = null;
      return;
    }
    const before = lastListing.current?.path === path ? lastListing.current.seen : null;
    const recentMs = Math.max(1, adv<number>(settings, "live.recentSeconds")) * 1000;
    const follow = changedSince(path, current.entries, before, recentMs);
    if (follow.length) followFiles(follow.slice(0, 64));
    lastListing.current = { path, seen: new Map(current.entries.map((e) => [e.name, { size: e.size, modified: e.modified }])) };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [current, loading, liveEnabled, path]);

  // A refresh you asked for shows: a bar across the top of the list and the list dips for a moment.
  const refreshedAt = useStore((st) => st.refreshedAt);
  const refreshing = usePulse(refreshedAt, 900);

  // Prewarm thumbnails in the background ahead of scroll: slow videos/docs on medium+, images too on high tiers.
  const prewarmMode = adv<string>(settings, "thumbs.videoPrewarm");
  const prewarmImagesMode = adv<string>(settings, "thumbs.prewarmImages");
  const budget = useStore((st) => st.budget);
  const strongBudget = budget?.tier === "full" || budget?.tier === "manual";
  const prewarmOn = prewarmMode === "on" || (prewarmMode === "auto" && strongBudget);
  const prewarmImgsOn = prewarmImagesMode === "on" || (prewarmImagesMode === "auto" && !!budget?.prewarmImages);
  const prewarmedKeysRef = useRef<{ path: string; keys: Set<string> }>({ path: "", keys: new Set() });
  useEffect(() => {
    if (prewarmedKeysRef.current.path !== path) {
      prewarmedKeysRef.current = { path, keys: new Set() };
      if (!adv<boolean>(settings, "cache.everythingInMemory")) {
        pruneThumbsOutsideFrontier(path, adv<number>(settings, "thumbs.memoryDepth") ?? 1);
      }
    }
    if ((!prewarmOn && !prewarmImgsOn) || loading || isRemote(path) || isArchiveLoc(path) || !current?.entries.length) return;
    const delayMs = (budget?.intensity ?? 50) >= 90 ? 100 : 400;
    const timer = setTimeout(() => {
      const slow = prewarmOn
        ? current.entries.filter((e) => !e.isDir && /\.(mp4|m4v|mov|mkv|avi|webm|wmv|flv|mpg|mpeg|3gp|mts|m2ts|pdf|docx?|xlsx?|pptx?)$/i.test(e.name))
        : [];
      const imgs = prewarmImgsOn
        ? current.entries.filter((e) => !e.isDir && /\.(jpe?g|png|gif|webp|bmp)$/i.test(e.name))
        : [];
      const unseen = [...slow, ...imgs].filter((e) => {
        const k = `${e.name}\0${e.modified ?? ""}\0${e.size}`;
        if (prewarmedKeysRef.current.keys.has(k)) return false;
        prewarmedKeysRef.current.keys.add(k);
        return true;
      });
      const all = unseen.map((e) => fullPath(e.name));
      if (all.length) void api.thumbsPrewarm(all, settings.performance.thumbnailSize || 256).catch(() => {});
    }, delayMs);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [prewarmOn, prewarmImgsOn, path, current, budget?.intensity]);

  // Always compute facets directly from `current.entries` (decoupled from folderSizes streaming and worker sequence starvation).
  useEffect(() => {
    if (!paneFocused || !current) return;
    useStore.setState({ facets: facetsOf(current.entries) });
  }, [current, paneFocused]);

  const globalSelection = useStore((s) => s.selection);
  useEffect(() => {
    if (!paneFocused) return;
    const latest = getFolderSelection(path);
    setSelState((cur) => {
      if (cur.dir === path && cur.names.size === latest.size && [...latest].every((n) => cur.names.has(n))) {
        return cur;
      }
      return { dir: path, names: latest };
    });
  }, [globalSelection, path, paneFocused]);

  const bandActiveRef = useRef(false);
  useEffect(() => {
    if (!paneFocused) return;
    const sync = () =>
      setSelection(continuousSelect ? getAllSelectedPaths(joinPath) : [...selected].map((n) => joinPath(path, n)));
    if (!bandActiveRef.current && selected.size > 2_000) {
      startTransition(sync);
    } else {
      sync();
    }
  }, [selected, path, setSelection, continuousSelect, paneFocused]);

  // Items that were moved, deleted or renamed away are no longer selected (wait until complete listing finishes).
  useEffect(() => {
    if (!current || loading || partialStreamRef.current || selected.size === 0) return;
    const names = new Set(current.entries.map((e) => e.name));
    setSelected((prev) => {
      const next = new Set([...prev].filter((n) => names.has(n)));
      return next.size === prev.size ? prev : next;
    });
  }, [current, loading, setSelected]);

  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    let raf = 0;
    const ro = new ResizeObserver(() => {
      if (raf) return;
      raf = requestAnimationFrame(() => {
        raf = 0;
        const w = el.clientWidth;
        setWidth((prev) => (prev === w ? prev : w));
      });
    });
    ro.observe(el);
    setWidth(el.clientWidth);
    return () => {
      if (raf) cancelAnimationFrame(raf);
      ro.disconnect();
    };
  }, []);

  /** One item is renamed in place; several open the Rename dialog with a preview. */
  const startRename = () => {
    const chosen = entries.filter((e) => selected.has(e.name));
    if (chosen.length === 1) setRenaming(chosen[0].name);
    else if (chosen.length > 1)
      useStore.setState({
        batchRename: {
          dir: path,
          items: chosen.map((e) => ({ name: e.name, isDir: e.isDir, modified: e.modified ?? 0 })),
          siblings: (current?.entries ?? []).map((e) => e.name),
        },
      });
  };

  useEffect(() => {
    const keep = lastSelection.current;
    // One item ticked or unticked is an edit; anything bigger (cleared, all, a group, a new folder) replaces the selection.
    let changed = 0;
    selected.forEach((n) => keep.now.has(n) || changed++);
    keep.now.forEach((n) => selected.has(n) || changed++);
    if (keep.now.size > 0 && (changed > 1 || selected.size === 0)) keep.before = keep.now;
    keep.now = selected;
  }, [selected]);
  const restoreSelection = () => {
    const names = new Set(entries.map((e) => e.name));
    const before = [...lastSelection.current.before].filter((n) => names.has(n));
    if (before.length) setSelected(new Set(before));
  };

  // Commands from the command bar (Select all, Rename…) and a name to select
  // once it exists (after creating something).
  useEffect(() => {
    if (!command || !paneFocused) return;
    if (command.name === "selectAll") setSelected(new Set(entries.map((e) => e.name)));
    else if (command.name === "selectNone") {
      if (continuousSelect) clearAllSelections();
      else setSelected(new Set());
    }
    else if (command.name === "selectGroup") setGroup("select");
    else if (command.name === "deselectGroup") setGroup("deselect");
    else if (command.name === "restoreSelection") restoreSelection();
    else if (command.name === "invert") setSelected(new Set(entries.filter((e) => !selected.has(e.name)).map((e) => e.name)));
    else if (command.name === "rename") startRename();
    else if (command.name === "select") setSelecting(true);
    else if (command.name === "newFolder") void create(true);
    else if (command.name === "newFile") void create(false);
    else if (command.name === "paste") paste();
    else if (command.name === "refresh") refresh();
    else if (command.name === "menu") showMenu(window.innerWidth, 0, null);
    else if (command.name === "open") {
      const first = entries.find((e) => selected.has(e.name));
      if (first) open(first);
    } else if (command.name === "quickLook") {
      const first = entries.find((e) => selected.has(e.name));
      if (first && !first.isDir) viewFile(first, true);
    }
  }, [command?.tick]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!pendingSelect || !current) return;
    const targetDir = dirKey(parentPath(pendingSelect) ?? "");
    const hereKey = dirKey(path);
    if (targetDir !== hereKey) return;
    const ci = /^[a-zA-Z]:/.test(path) || path.startsWith("\\\\");
    const entryByKey = new Map<string, string>();
    for (const e of current.entries) entryByKey.set(ci ? e.name.toLowerCase() : e.name, e.name);
    const wanted = [
      pendingSelect,
      ...pendingSelectMore.filter((p) => dirKey(parentPath(p) ?? "") === hereKey),
    ]
      .map(baseName)
      .filter(Boolean);
    const matched = wanted
      .map((n) => entryByKey.get(ci ? n.toLowerCase() : n))
      .filter((n): n is string => !!n);
    if (!matched.length) return;
    const allArrived = matched.length >= wanted.length;
    if (allArrived || (!loading && !partialStreamRef.current)) {
      setSelected(new Set(matched));
      useStore.setState({ pendingSelect: null, pendingSelectMore: [] });
    }
  }, [pendingSelect, pendingSelectMore, current, loading, path, setSelected]);

  // ---- Ctrl + scroll changes the view, like Windows 11 -----------------------
  const wheelDelta = useRef(0);
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey || !adv<boolean>(useStore.getState().settings, "files.wheelZoom")) return;
      e.preventDefault();
      // One step per notch; trackpads send many small deltas, so accumulate.
      const r = wheelSteps(wheelDelta.current, e.deltaY);
      wheelDelta.current = r.carry;
      if (r.steps) {
        useStore.getState().zoomView(r.steps);
      }
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  // ---- Virtualization -----------------------------------------------------
  const ultraCompact = settings.appearance.density === "ultraCompact";
  const compact = ultraCompact || settings.appearance.density === "compact";
  const columnsPerRow = details ? 1 : Math.max(1, Math.floor((width - 16) / tileLayout.w));
  const rowCount = Math.ceil(entries.length / columnsPerRow);
  const customRow = adv<number>(settings, "ui.rowHeight");
  // A phone row is tall enough for a finger: an icon, the name, and a line of date and size.
  // A phone shows two lines of the name under an icon, so its tiles are a little taller.
  const tileH = tileLayout.h + (mobile ? 20 : 0);
  const detailsIcon = Math.round((ultraCompact ? Math.min(baseUiIcon, 14) : baseUiIcon) * zoom);
  const mobileRow = mobileRowMetrics(settings.appearance.density, customRow, zoom);
  const rowHeight = details ? (mobile ? mobileRow.rowHeight : Math.max(detailsIcon + (ultraCompact ? 4 : 6), Math.round((customRow > 0 ? customRow : ultraCompact ? 21 : compact ? 26 : 34) * zoom))) : tileH;
  const headerHeight = details && !mobile ? (ultraCompact ? 24 : 28) : 0;
  // On a phone the icons spread to fill the row instead of leaving a gap on the right.
  const tileW = mobile && !details ? Math.floor((width - 16) / columnsPerRow) : tileLayout.w;
  // Name keeps its own width and the list does not stretch to the pane's edge (the free
  // space on the right stays free). In a pane too narrow for that, Name gives way first,
  // so there is no sideways scrollbar unless the other columns alone are wider than the pane.
  const widthFor = (id: string) => liveWidths[id] ?? widthOf(columnSet, id);
  const othersWidth = shown.slice(1).reduce((sum, d) => sum + widthFor(d.id), 0);
  const nameWidth = Math.max(140, Math.min(widthFor("name"), width - 14 - othersWidth));
  const colWidth = (id: string) => (id === "name" ? nameWidth : widthFor(id));
  const rowsWidth = mobile ? width : nameWidth + othersWidth;
  const overscanRows = adv<number>(settings, "perf.overscanRows");
  const baseThumbDelayMs = adv<number>(settings, "perf.thumbDelayMs");
  const velocityTracker = useRef(new ScrollVelocityTracker());
  const scrollDecayTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [scrollVelocity, setScrollVelocity] = useState(0);
  const scrollPlan = useMemo(
    () => adaptiveScrollPlan(scrollVelocity, overscanRows, baseThumbDelayMs, settings.performance.lazyLoading),
    [scrollVelocity, overscanRows, baseThumbDelayMs, settings.performance.lazyLoading],
  );
  const scrollPlanRef = useRef(scrollPlan);
  scrollPlanRef.current = scrollPlan;
  useEffect(() => {
    setScrollingFast(scrollPlan.pauseThumbs);
  }, [scrollPlan.pauseThumbs]);
  useEffect(() => () => {
    clearTimeout(scrollDecayTimer.current);
    setScrollingFast(false);
  }, []);
  const onListScroll = useCallback(() => {
    const el = scroller.current;
    if (!el) return;
    if (!restoringScrollRef.current) {
      const target = pendingScrollRef.current;
      // Do not overwrite a pending restore offset with a clamped value while streaming/loading.
      if (!(target !== null && el.scrollTop < target && (partialStreamRef.current || loadingRef.current))) {
        const ctx = scrollCtxRef.current;
        if (ctx.isSplit) rememberSplitScroll(ctx.id, el.scrollTop);
        else rememberTabScroll(ctx.id, ctx.idx, el.scrollTop);
      }
    }
    const v = velocityTracker.current.push(el.scrollTop);
    const nextPlan = adaptiveScrollPlan(v, overscanRows, baseThumbDelayMs, settings.performance.lazyLoading);
    const curPlan = scrollPlanRef.current;
    if (
      nextPlan.overscan !== curPlan.overscan ||
      nextPlan.pauseThumbs !== curPlan.pauseThumbs ||
      nextPlan.thumbSettleMs !== curPlan.thumbSettleMs ||
      nextPlan.detailDelayMs !== curPlan.detailDelayMs
    ) {
      setScrollVelocity(v);
    }
    clearTimeout(scrollDecayTimer.current);
    scrollDecayTimer.current = setTimeout(() => {
      const settled = velocityTracker.current.velocity();
      const settledPlan = adaptiveScrollPlan(settled, overscanRows, baseThumbDelayMs, settings.performance.lazyLoading);
      const nowPlan = scrollPlanRef.current;
      if (
        settledPlan.overscan !== nowPlan.overscan ||
        settledPlan.pauseThumbs !== nowPlan.pauseThumbs ||
        settledPlan.thumbSettleMs !== nowPlan.thumbSettleMs ||
        settledPlan.detailDelayMs !== nowPlan.detailDelayMs
      ) {
        setScrollVelocity(settled);
      }
      setScrollingFast(false);
    }, 130);
  }, [overscanRows, baseThumbDelayMs, settings.performance.lazyLoading]);

  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scroller.current,
    estimateSize: () => rowHeight,
    // The sticky column header sits inside the scroller, above the rows.
    scrollMargin: headerHeight,
    paddingStart: details ? 0 : 8,
    // Scale overscan dynamically with scroll speed for both list and icon grid views.
    overscan:
      budgetIntensity <= 15
        ? Math.min(2, details ? scrollPlan.overscan : Math.max(1, Math.round(scrollPlan.overscan / 2)))
        : details
          ? scrollPlan.overscan
          : Math.max(2, Math.round(scrollPlan.overscan / 2)),
  });
  useEffect(() => virtualizer.measure(), [rowHeight, virtualizer]);
  // Apply pending scroll restore once virtualizer height can accommodate it (or once loading settles).
  useLayoutEffect(() => {
    const target = pendingScrollRef.current;
    if (target === null) return;
    const el = scroller.current;
    if (!el || !current) return;
    const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
    if (maxScroll >= target - 1 || (!loading && !partialStreamRef.current)) {
      restoringScrollRef.current = true;
      el.scrollTop = Math.min(target, maxScroll > 0 ? maxScroll : target);
      restoringScrollRef.current = false;
      pendingScrollRef.current = null;
      if (!loading && !partialStreamRef.current) {
        const ctx = scrollCtxRef.current;
        if (ctx.isSplit) rememberSplitScroll(ctx.id, el.scrollTop);
        else rememberTabScroll(ctx.id, ctx.idx, el.scrollTop);
      }
    }
  }, [scrollKey, current, loading, rowCount, rowHeight, virtualizer]);
  // Ask for the extra details of the rows on screen, a moment after scrolling settles.
  const visibleRows = virtualizer.getVirtualItems();
  const firstRow = visibleRows[0]?.index ?? 0;
  const lastRow = visibleRows.at(-1)?.index ?? 0;
  useEffect(() => {
    setViewportRange(firstRow, lastRow);
    entriesRefForSizes.current = entries
      .slice(firstRow * columnsPerRow, Math.min(entries.length, (lastRow + 1) * columnsPerRow))
      .filter((e) => e.isDir && !e.isSymlink)
      .map((e) => e.name);
  }, [firstRow, lastRow, entries, columnsPerRow]);
  const fullPath = useCallback((name: string) => joinPath(path, name), [path]);
  const tilePosStateRef = useRef<{ folder: string; map: Map<string, TilePos & { moveMs: number }> }>({
    folder: "",
    map: new Map(),
  });
  const tileLayoutItems = useMemo(() => {
    if (details) return null;
    const prevFolderSame = tilePosStateRef.current.folder === path;
    const prevMap = prevFolderSame ? tilePosStateRef.current.map : null;
    const list: {
      e: FileEntry;
      index: number;
      rowIndex: number;
      x: number;
      y: number;
      moveMs: number;
    }[] = [];
    for (const row of visibleRows) {
      const start = row.index * columnsPerRow;
      const slice = entries.slice(start, start + columnsPerRow);
      for (let k = 0; k < slice.length; k++) {
        const e = slice[k];
        const x = k * tileW + 8;
        const y = row.start;
        const prev = prevMap?.get(e.name);
        let moveMs = 0;
        if (prev) {
          if (prev.x === x && prev.y === y) {
            moveMs = prev.moveMs;
          } else {
            moveMs = computeTileMoveMs(prev, x, y, tileW);
          }
        }
        list.push({ e, index: start + k, rowIndex: row.index, x, y, moveMs });
      }
    }
    return list;
  }, [details, visibleRows, entries, columnsPerRow, tileW, path]);
  useLayoutEffect(() => {
    if (!tileLayoutItems) return;
    const nextMap = new Map<string, TilePos & { moveMs: number }>();
    for (const item of tileLayoutItems) {
      nextMap.set(item.e.name, { x: item.x, y: item.y, moveMs: item.moveMs });
    }
    tilePosStateRef.current = { folder: path, map: nextMap };
  }, [tileLayoutItems, path]);
  useEffect(() => {
    if (!wanted.length || !current || visibleRows.length === 0) return;
    const t = setTimeout(
      () => fetchDetails(entries.slice(firstRow * columnsPerRow, (lastRow + 1) * columnsPerRow).map((e) => e.name)),
      scrollPlan.detailDelayMs,
    );
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [firstRow, lastRow, visibleRows.length, wanted.join(), entries, path, scrollPlan.detailDelayMs]);
  // Ordering by one of them needs it for every item, not just those on screen.
  // Filtering by one needs it for every item too, and so does the list of values to choose from.
  const openFilterDisk = !!colFilterOpen && columnDef(colFilterOpen.id)?.source === "disk";
  useEffect(() => {
    if ((sortNeedsDisk || filterNeedsDisk || openFilterDisk) && current) {
      // Request visible rows first before off-screen rows.
      const vis = entries.slice(firstRow * columnsPerRow, Math.min(entries.length, (lastRow + 1) * columnsPerRow)).map((e) => e.name);
      const visSet = new Set(vis);
      const rest = current.entries.map((e) => e.name).filter((n) => !visSet.has(n));
      fetchDetails([...vis, ...rest]);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sortNeedsDisk, filterNeedsDisk, openFilterDisk, sort.key, colFilterIds.join(), colFilterOpen?.id, current]);

  // ---- Actions ------------------------------------------------------------
  const selectedPaths = () => {
    if (continuousSelect) {
      const all = getAllSelectedPaths(joinPath);
      if (all.length) return all;
    }
    return entries.filter((e) => selected.has(e.name)).map((e) => fullPath(e.name));
  };

  // With the setting on, the system's right-click entries for what is selected (or for the folder itself) are asked
  // for as soon as the selection settles, so the first right-click is as quick as the second.
  const prefetchOn = settings.general.shellExtras && !noDiskDetails && shellPrefetch(settings);
  useEffect(() => {
    if (!prefetchOn || loading) return;
    const timer = window.setTimeout(() => {
      const paths = selectedPaths();
      if (paths.length > 50) return;
      if (paths.length) prefetchShell(paths, false);
      else prefetchShell([path], true);
    }, 400);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [prefetchOn, loading, selected, path, current?.path]);

  const preClickSnapRef = useRef<{ dir: string; name: string; names: Set<string>; anchor: number; at: number } | null>(null);
  const open = (e: FileEntry, fromDoubleClick = false) => {
    if (fromDoubleClick && continuousSelect) {
      const snap = preClickSnapRef.current;
      if (snap && snap.dir === path && snap.name === e.name && Date.now() - snap.at < 700) {
        // Double-clicking a folder or file to open it never discards or pollutes the existing blue boxes.
        setSelected(snap.names);
        base.current = new Set(snap.names);
        anchor.current = snap.anchor;
        preClickSnapRef.current = null;
      }
    }
    if (e.isDir) {
      if (adv<boolean>(settings, "files.foldersInNewTab")) newTab(fullPath(e.name));
      else navigate(fullPath(e.name));
    } else {
      const target = fullPath(e.name);
      if (isArchiveLoc(target)) {
        // A file inside an archive is unpacked to a temporary place and opened from there.
        api.archiveCopyStart([target], "", true).catch((err) => showToast(String(err)));
        return;
      }
      if (isArchiveFile(e.name) && adv<boolean>(settings, "files.openArchives") && !isRemote(target)) {
        // Archives open like folders; "Open with…" still hands them to another program.
        if (adv<boolean>(settings, "files.foldersInNewTab")) newTab(archiveUrl(target));
        else navigate(archiveUrl(target));
        return;
      }
      if (isRemote(target)) {
        // SSH text files open via nano/VS Code; byte-based files download a full copy to open locally.
        void openFile(target);
        return;
      }
      addRecent(target, false);
      void openFile(target);
    }
  };

  const paste = () => void pasteInto(path);

  const create = async (folder: boolean) => {
    const name = await promptText(folder ? "New folder" : "New file", folder ? "New folder" : "New file.txt");
    if (!name) return;
    const made = await createPath(path, name, folder);
    if (made) useStore.setState({ pendingSelect: made });
  };

  // The rename box going away takes the keyboard focus with it; give it back so the arrow keys work straight away.
  const wasRenaming = useRef(false);
  const renameInitRef = useRef<string | null>(null);
  useEffect(() => {
    if (renaming === null) renameInitRef.current = null;
    if (renaming === null && wasRenaming.current && !mobile && paneFocused) scroller.current?.focus({ preventScroll: true });
    wasRenaming.current = renaming !== null;
  }, [renaming]); // eslint-disable-line react-hooks/exhaustive-deps
  // With one item selected the arrow keys start from it (a rename or a re-sort can move it to another row).
  useEffect(() => {
    if (selected.size !== 1) return;
    const i = entries.findIndex((x) => selected.has(x.name));
    if (i >= 0 && entries[cursor.current]?.name !== entries[i].name) cursor.current = i;
  }, [entries, selected]); // eslint-disable-line react-hooks/exhaustive-deps

  const commitRename = async (oldName: string, newName: string) => {
    setRenaming(null);
    if (!newName || newName === oldName) return;
    const made = await renamePath(fullPath(oldName), newName);
    if (made) {
      setSelected((prev) => {
        const next = new Set(prev);
        next.delete(oldName);
        next.add(newName);
        return next;
      });
    }
  };

  // Inside an archive the terminal needs the contents unpacked first.
  const terminal = (dir: string, mode: "here" | "admin") => (isArchiveLoc(dir) ? extractAndOpenTerminal(dir, mode) : api.openTerminal(dir, mode).catch((e) => showToast(String(e))));
  const inArchiveHere = isArchiveLoc(path);
  const terminalLabel = (admin: boolean) => (inArchiveHere ? (admin ? "Unpack, then open terminal as administrator" : "Unpack, then open terminal here") : admin ? "Open terminal as administrator" : "Open terminal here");

  const refresh = () => {
    const curTop = scroller.current?.scrollTop ?? (scrollCtx.isSplit ? getSplitScroll(scrollCtx.id) : getTabScroll(scrollCtx.id, scrollCtx.idx));
    if (curTop > 0) pendingScrollRef.current = curTop;
    if (paneSlot > 0) {
      useStore.getState().bumpDirs([path], { refresh: true });
      return;
    }
    useStore.getState().refreshTab();
  };

  /** Right-clicking an unselected item selects just that item (or adds in continuous mode). */
  const selectedPathsWith = (target: FileEntry): string[] => {
    if (selected.has(target.name)) return selectedPaths();
    if (continuousSelect) {
      const next = new Set(selected);
      next.add(target.name);
      setSelected(next);
      return getAllSelectedPaths(joinPath);
    }
    if (!checks) setSelected(new Set([target.name]));
    return [fullPath(target.name)];
  };

  const sendToItems = (paths: string[]): MenuItem[] => {
    const here = new Set(paths.map((p) => parentPath(p)));
    const destinations = [
      ...places.filter((p) => ["Desktop", "Documents", "Downloads"].includes(p.label)).map((p) => ({ label: p.label, path: p.path, icon: "folderOpen" })),
      ...drives
        .filter((d) => d.online && !d.readOnly && d.mount !== "/")
        .map((d) => ({ label: d.name, path: d.mount, icon: d.media === "network" ? "network" : "drive" })),
    ].filter((d) => !here.has(d.path));
    return destinations.map((d) => ({
      id: `sendto-${d.path}`,
      label: d.label,
      icon: d.icon,
      run: () => void startTransfer(paths, d.path, "copy"),
    }));
  };

  const buildMenu = (target: FileEntry | null, shell: MenuItem[] = []): MenuItem[] => {
    const paths = target ? selectedPathsWith(target) : [];
    const single = target && paths.length === 1 ? target : null;
    const dirForTerminal = single?.isDir ? fullPath(single.name) : path;
    const pinned = single ? pins.some((p) => p.path === fullPath(single.name)) : pins.some((p) => p.path === path);
    const sendTo = sendToItems(paths);
    // The program Open will use, when it is known (it is asked for as the menu opens and drawn in when it arrives).
    const openHint = single && !single.isDir && showOpener(settings) && openerApplies(fullPath(single.name)) ? openerHint(peekOpener(fullPath(single.name))) : undefined;
    const pathSet = target && paths.length > 1 ? new Set(paths) : null;
    const picked = pathSet ? entries.filter((e) => pathSet.has(fullPath(e.name))) : target ? [target] : [];
    const pickedArchives = picked.filter((e) => !e.isDir && isArchiveName(e.name));
    const custom: MenuItem[] = settings.customActions
      .filter((a) => {
        if (!picked.length) return false;
        if (a.appliesTo === "file" && picked.some((e) => e.isDir)) return false;
        if (a.appliesTo === "folder" && picked.some((e) => !e.isDir)) return false;
        const exts = a.extensions.split(",").map((x) => x.trim().toLowerCase().replace(/^\./, "")).filter(Boolean);
        return !exts.length || picked.every((e) => !e.isDir && exts.includes(e.name.split(".").pop()?.toLowerCase() ?? ""));
      })
      .map((a) => ({ id: `custom-${a.id}`, label: a.label, icon: "newItem", run: () => void api.runCustomAction(a.id, paths).catch((err) => showToast(String(err))) }));
    const items: (MenuItem | false | null | undefined)[] = target
      ? [
          single && { id: "open", label: "Open", hint: openHint, shortcut: sk("open"), run: () => open(single) },
          ...(single && !single.isDir && isSshLoc(fullPath(single.name))
            ? ([
                classifyRemoteFile(single.name) !== "binary" && {
                  id: "openSshNano",
                  label: "Edit with nano in terminal",
                  icon: "terminal",
                  run: () => void openSshFile(fullPath(single.name), "terminal"),
                },
                classifyRemoteFile(single.name) !== "binary" && {
                  id: "openSshVscode",
                  label: "Open in VS Code",
                  icon: "popout",
                  run: () => void openSshFile(fullPath(single.name), "vscode"),
                },
                {
                  id: "openSshCopy",
                  label: "Copy full file & open locally",
                  icon: "copy",
                  run: () => void openSshFile(fullPath(single.name), "copy"),
                },
              ] as (MenuItem | false)[])
            : []),
          picked.length > 0 && { id: "fileTools", label: "File tools", children: fileToolsItems(picked.map((x) => fullPath(x.name))) },
          single && !single.isDir && { id: "view", label: "View", shortcut: sk("view"), run: () => viewFile(single, false) },
          single && !single.isDir && { id: "quickLook", label: "Quick look", shortcut: sk("quickLook"), run: () => viewFile(single, true) },
          single?.isDir && { id: "openNewTab", label: "Open in new tab", run: () => newTab(fullPath(single.name), { background: true }) },
          single && !single.isDir && !isRemote(fullPath(single.name)) && !isArchiveLoc(fullPath(single.name)) && { id: "openWith", label: "Open with…", run: () => useStore.getState().chooseApp(fullPath(single.name)) },
          ...shell.map((m, i) => (i === 0 ? { ...m, separatorBefore: true } : m)),
          ...custom.map((m, i) => (i === 0 ? { ...m, separatorBefore: true } : m)),
          single && {
            id: "pin",
            label: pinned ? "Unpin from sidebar" : "Pin to sidebar",
            icon: "pin",
            separatorBefore: shell.length === 0 && custom.length === 0,
            run: () => togglePin(fullPath(single.name), !single.isDir),
          },
          { id: "copyPath", label: "Copy as path", icon: "copy", run: () => void navigator.clipboard.writeText(paths.join("\n")).catch((e) => showToast(String(e))) },
          {
            id: "share",
            label: "Share",
            icon: "share",
            children: [
              { id: "share-link", label: "Temporary download link…", icon: "share", run: () => useStore.setState({ shareFor: paths }) },
              { id: "share-path", separatorBefore: true, label: "Copy as path", run: () => void navigator.clipboard.writeText(paths.join("\n")).catch((e) => showToast(String(e))) },
              { id: "share-name", label: "Copy name", run: () => void navigator.clipboard.writeText(paths.map((p) => p.split(/[\\/]/).pop()).join("\n")).catch((e) => showToast(String(e))) },
            ],
          },
          sendTo.length > 0 && { id: "sendTo", label: "Send to", icon: "forward", children: sendTo },
          { id: "archive-zip", label: "Compress to ZIP", icon: "archive", run: () => void compressPaths(paths) },
          ...(splitArchive(path)
            ? [
                { id: "archive-extractAll", label: "Extract all", icon: "archive", run: () => void extractArchive(splitArchive(path)!.archive, false) } as MenuItem,
                { id: "archive-extractAllHere", label: "Extract all here", icon: "archive", run: () => void extractArchive(splitArchive(path)!.archive, true) } as MenuItem,
              ]
            : []),
          single && !single.isDir && !isArchiveLoc(path) && isArchiveName(single.name) && {
            id: "archive-to",
            label: `Extract all to "${single.name.replace(/(\.tar)?\.[^.]+$/i, "")}"`,
            icon: "archive",
            run: () => void extractArchive(fullPath(single.name), false),
          },
          single && !single.isDir && !isArchiveLoc(path) && isArchiveName(single.name) && { id: "archive-here", label: "Extract here", icon: "archive", run: () => void extractArchive(fullPath(single.name), true) },
          !single &&
            !isArchiveLoc(path) &&
            pickedArchives.length > 0 && {
              id: "archive-extractMany",
              label: `Extract all (${pickedArchives.length})`,
              icon: "archive",
              run: () => {
                for (const e of pickedArchives) {
                  void extractArchive(fullPath(e.name), false);
                }
              },
            },
          single &&
            !single.isDir &&
            !isRemote(path) &&
            !isArchiveLoc(path) &&
            VIDEO_EXTS.includes(single.name.split(".").pop()?.toLowerCase() ?? "") &&
            info?.mediaTools?.ffmpeg && {
              id: "video-extract-frame",
              label: "Save frame as PNG",
              icon: "image",
              run: () => {
                const target = fullPath(single.name);
                const pct = adv<number>(settings, "thumbs.videoPercent");
                void api
                  .extractVideoFrame(target, pct)
                  .then((made) => {
                    useStore.setState({ pendingSelect: made, pendingSelectMore: [] });
                    showToast(`Saved frame as ${baseName(made)}`);
                  })
                  .catch((e) => showToast(String(e)));
              },
            },
          single &&
            !single.isDir &&
            !isRemote(path) &&
            !isArchiveLoc(path) &&
            VIDEO_EXTS.includes(single.name.split(".").pop()?.toLowerCase() ?? "") && {
              id: "video-copy-info",
              label: "Copy media info",
              icon: "info",
              run: () => {
                void api
                  .getDetails(fullPath(single.name))
                  .then((det) => {
                    const text = det.media.map((f) => `${f.label}: ${f.value}`).join("\n");
                    if (!text) return showToast("No media metadata found.");
                    return navigator.clipboard.writeText(text).then(() => showToast("Copied media info."));
                  })
                  .catch((e) => showToast(String(e)));
              },
            },
          { id: "cut", label: "Cut", shortcut: sk("cut"), icon: "cut", separatorBefore: true, run: () => setClipboard({ paths, op: "move" }) },
          { id: "copy", label: "Copy", shortcut: sk("copy"), icon: "copy", run: () => setClipboard({ paths, op: "copy" }) },
          single?.isDir && {
            id: "paste",
            label: "Paste into folder",
            icon: "paste",
            run: () => void pasteInto(fullPath(single.name)),
          },
          single && {
            id: "createShortcut",
            label: "Create shortcut",
            separatorBefore: true,
            run: () => void api.createShortcut(fullPath(single.name)).then(() => showToast("Shortcut created.")).catch((e) => showToast(String(e))),
          },
          { id: "delete", label: "Delete", shortcut: sk("delete"), icon: "trash", run: () => void deletePaths(paths) },
          { id: "deletePermanent", label: "Delete permanently", shortcut: skShift("delete"), danger: true, run: () => void deletePaths(paths, true) },
          paths.length > 0 && { id: "rename", label: paths.length > 1 ? `Rename ${paths.length} items…` : "Rename", shortcut: sk("rename"), icon: "rename", run: startRename },
          single?.isDir && !isRemote(dirForTerminal) && { id: "terminal", label: terminalLabel(false), icon: "terminal", separatorBefore: true, run: () => void terminal(dirForTerminal, "here") },
          single?.isDir && !isRemote(dirForTerminal) && { id: "terminalAdmin", label: terminalLabel(true), run: () => void terminal(dirForTerminal, "admin") },
          single && !single.isDir && !isArchiveLoc(path) && isArchiveName(single.name) && { id: "archive-terminal", label: "Unpack, then open terminal in it", icon: "terminal", run: () => void extractAndOpenTerminal(archiveUrl(fullPath(single.name)), "here") },
          single?.isDir && { id: "analyze", label: "Analyze disk usage", icon: "chart", run: () => navigate(analyzeLocation(fullPath(single.name))) },
          paths.length > 0 && { id: "automate", label: "Automate with a task…", icon: "clock", separatorBefore: true, run: () => useStore.getState().openTasks(taskFromSelection(paths, path)) },
          single && { id: "permissions", label: "Permissions", icon: "shield", run: () => showPermissions(fullPath(single.name)) },
          { id: "properties", label: "Properties", icon: "info", separatorBefore: !(paths.length > 0), run: () => void showProperties(paths) },
          { id: "settings", label: "Settings", icon: "settings", separatorBefore: true, run: () => useStore.getState().openSettings() },
          // Last, and apart from everything people use all the time.
          single?.isDir && !isRemote(fullPath(single.name)) && { id: "lock", label: "Lock with passcode…", icon: "lock", separatorBefore: true, run: () => useStore.getState().openLockDialog(fullPath(single.name)) },
        ]
      : [
          ...(splitArchive(path)
            ? [
                { id: "extractAll-to", label: "Extract all to a folder next to the archive", icon: "archive", run: () => void extractArchive(splitArchive(path)!.archive, false) } as MenuItem,
                { id: "extractAll-here", label: "Extract all here", icon: "archive", run: () => void extractArchive(splitArchive(path)!.archive, true) } as MenuItem,
              ]
            : []),
          { id: "paste", label: "Paste", shortcut: sk("paste"), icon: "paste", separatorBefore: !!splitArchive(path), run: paste },
          { id: "newFolder", label: "New folder", shortcut: sk("newFolder"), icon: "folderOpen", separatorBefore: true, run: () => void create(true) },
          { id: "newFile", label: "New file", icon: "newItem", run: () => void create(false) },
          {
            id: "view",
            label: "View",
            separatorBefore: true,
            children: [...VIEW_LEVELS].reverse().map((v) => ({
              id: `view-${v}`,
              label: { xl: "Extra large icons", large: "Large icons", medium: "Medium icons", small: "Small icons", list: "List", details: "Details" }[v],
              checked: v === level,
              run: () => setViewLevel(VIEW_LEVELS.indexOf(v)),
            })),
          },
          {
            id: "sort",
            label: "Sort by",
            children: [...new Set(["name", "modified", "created", "type", "extension", "size", ...shown.map((d) => d.id)])].map((k) => ({
              id: `sort-${k}`,
              label: columnDef(k)?.label ?? k,
              checked: sort.key === k,
              run: () => setSort({ key: k, asc: sort.key === k ? !sort.asc : true }),
            })),
          },
          { id: "chooseDetails", label: "Choose details…", run: () => useStore.setState({ chooseDetailsOpen: true }) },
          { id: "refresh", label: "Refresh", shortcut: keyFor(settings, "refresh"), icon: "refresh", separatorBefore: true, run: refresh },
          { id: "copyPath", label: "Copy folder path", icon: "copy", run: () => void navigator.clipboard.writeText(path).catch((e) => showToast(String(e))) },
          { id: "pin", label: pinned ? "Unpin this folder" : "Pin this folder", icon: "pin", run: () => togglePin(path) },
          !isRemote(path) && { id: "terminal", label: terminalLabel(false), icon: "terminal", separatorBefore: true, run: () => void terminal(path, "here") },
          !isRemote(path) && { id: "terminalAdmin", label: terminalLabel(true), run: () => void terminal(path, "admin") },
          { id: "analyze", label: "Analyze disk usage", icon: "chart", run: () => navigate(analyzeLocation(path)) },
          ...shell.map((m, i) => (i === 0 ? { ...m, separatorBefore: true } : m)),
          !isRemote(path) && { id: "automate", label: "Automate this folder with a task…", icon: "clock", separatorBefore: true, run: () => useStore.getState().openTasks(taskFromSelection([path], path)) },
          { id: "permissions", label: "Permissions", icon: "shield", separatorBefore: isRemote(path), run: () => showPermissions(path) },
          { id: "properties", label: "Properties", icon: "info", run: () => void showProperties([path]) },
          { id: "settings", label: "Settings", icon: "settings", separatorBefore: true, run: () => useStore.getState().openSettings() },
          { id: "lock", label: "Lock this folder with passcode…", icon: "lock", separatorBefore: true, run: () => useStore.getState().openLockDialog(path) },
        ];
    const hidden = new Set(settings.contextMenu.hidden);
    // Things that only make sense for files on this computer.
    const localOnly = new Set(["share", "sendTo", "archive", "createShortcut", "deletePermanent", "terminal", "terminalAdmin", "analyze", "permissions", "newFile", "custom", "lock"]);
    const inArchive = !!insideArchive(path);
    const remote = isRemote(path) || inArchive;
    const isArchiveExtractAction = (id: string) => id === "archive-extractAll" || id === "archive-extractAllHere";
    return items.filter(
      (i): i is MenuItem =>
        !!i &&
        !hidden.has(i.id) &&
        !hidden.has(i.id.replace(/-.*/, "")) &&
        !(remote && localOnly.has(i.id.replace(/-.*/, "")) && !(inArchive && (i.id === "newFile" || isArchiveExtractAction(i.id)))),
    );
  };

  /**
   * Show the menu at once with the built-in entries, then add the ones from
   * the operating system (Edit with…, Open with, archivers…) when they arrive.
   * The menu never waits for them.
   */
  const showMenu = (x: number, y: number, target: FileEntry | null) => {
    const ticket = ++menuTicket.current;
    const wantsShell = settings.general.shellExtras && !isRemote(path) && !isArchiveLoc(path);
    const paths = target ? selectedPathsWith(target) : [path];
    // What the system added last time for this selection is in the very first paint; the answer below refreshes it.
    const remembered = wantsShell ? peek(paths, !target) : null;
    let latest: MenuItem[] | undefined = remembered ?? undefined;
    openGlobalContextMenu(x, y, buildMenu(target, latest));
    // Which program Open uses: from memory it is already in the menu above, otherwise it is drawn in a moment later.
    if (target && !target.isDir && paths.length === 1 && showOpener(settings) && openerApplies(paths[0]) && !peekOpener(paths[0])) {
      void loadOpener(paths[0]).then(() => {
        if (ticket === menuTicket.current) updateGlobalContextMenu(buildMenu(target, latest));
      }).catch(() => {});
    }
    if (!wantsShell) return;
    void fetchFor(paths, !target).then((shell) => {
      if (ticket !== menuTicket.current || shell.length === 0 || sameShell(remembered, shell)) return;
      latest = shell;
      updateGlobalContextMenu(buildMenu(target, shell));
    });
  };

  // ---- Selection ----------------------------------------------------------
  // Selection works like a spreadsheet: Ctrl+click starts a new range at that
  // item and keeps everything chosen before, and Shift+click reshapes only the
  // range that began at the last click, so several runs can be built up.
  const base = useRef<Set<string>>(new Set()); // chosen before the current range began
  const lastSet = useRef<Set<string> | null>(null); // the selection this logic last produced
  const commit = (next: Set<string>) => {
    lastSet.current = next;
    if (next.size === 0) setFocusName(null);
    setSelected(next);
  };

  // ---- Selection box (see useSelectionBand) ---------------------------------------
  const { bandVisible, bandClosing, bandRef, startBand } = useSelectionBand({
    scroller,
    geometry: { count: entries.length, details, rowHeight, headerHeight, rowsWidth, columnsPerRow, tileW, tileH },
    keys: useMemo(() => entries.map((e) => e.name), [entries]),
    selected,
    sticky: checks,
    commit: (next) => commit(next),
    onClearAll: continuousSelect ? clearAllSelections : undefined,
    onLast: (i) => {
      cursor.current = i;
      anchor.current = i;
    },
  });
  bandActiveRef.current = bandVisible;

  /** Set when a plain press landed on an already-selected item (narrows in standard mode, untoggles in continuous mode on release). */
  const collapseOnClick = useRef<number | null>(null);
  const toggleOffOnClick = useRef<number | null>(null);
  const doublePress = useMemo(() => createDoublePressTracker(), []);
  const selectIndex = (i: number, e: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }, fromKeyboard = false) => {
    const entry = entries[i];
    if (!entry) return;
    cursor.current = i;
    setFocusName(fromKeyboard ? entry.name : null);
    const ctrl = e.ctrlKey || e.metaKey;
    // If the selection was changed some other way (select all, a rubber band), what is selected now is the base.
    if (selected !== lastSet.current) base.current = new Set(selected);
    const clampedAnchor = entries.length ? Math.max(0, Math.min(entries.length - 1, anchor.current)) : 0;
    if (checks) {
      // Checkbox mode: what is ticked stays ticked. A click ticks or unticks that one item, and
      // Shift+click turns over every item between the last click and this one (ticked ones become
      // unticked, the others ticked). The item clicked first keeps the state its click gave it.
      if (e.shiftKey) {
        const next = flipRange(entries.map((x) => x.name), base.current, clampedAnchor, i);
        commit(next);
      } else if (fromKeyboard) {
        anchor.current = i;
      } else {
        const next = toggled(selected, entry.name);
        base.current = new Set(next);
        anchor.current = i;
        commit(next);
      }
      return;
    }
    if (e.shiftKey) {
      const [lo, hi] = [Math.min(clampedAnchor, i), Math.max(clampedAnchor, i)];
      const next = new Set(base.current);
      for (const x of entries.slice(lo, hi + 1)) next.add(x.name);
      if (ctrl) base.current = new Set(next);
      commit(next);
    } else if (ctrl) {
      const next = new Set(selected);
      next.has(entry.name) ? next.delete(entry.name) : next.add(entry.name);
      base.current = new Set(next);
      anchor.current = i;
      commit(next);
    } else if (!continuousSelect || fromKeyboard) {
      // Standard mode (and plain keyboard stepping): selects only this item cleanly.
      base.current = new Set();
      anchor.current = i;
      commit(new Set([entry.name]));
    } else {
      // Continuous mode: adds unselected items without clearing other blue boxes; clicking an already-selected item toggles it off cleanly.
      const next = new Set(selected);
      next.has(entry.name) ? next.delete(entry.name) : next.add(entry.name);
      base.current = new Set(next);
      anchor.current = i;
      commit(next);
    }
  };

  const moveCursor = (delta: number, shift: boolean, focusOnly = false) => {
    if (!entries.length) return;
    const i = Math.max(0, Math.min(entries.length - 1, cursor.current + delta));
    if (focusOnly) {
      cursor.current = i;
      anchor.current = i;
      setFocusName(entries[i]?.name ?? null);
    } else {
      selectIndex(i, { ctrlKey: false, metaKey: false, shiftKey: shift }, true);
    }
    virtualizer.scrollToIndex(Math.floor(i / columnsPerRow));
  };

  /** Open the viewer on a file, with the other files of the folder a key press away. */
  const viewFile = (e: FileEntry, quick: boolean) => {
    const siblings = entries.filter((x) => !x.isDir).map((x) => fullPath(x.name));
    const path = fullPath(e.name);
    const engine = String(settings.advanced["files.previewEngine"] ?? "builtin");
    const builtIn = () => useStore.getState().openViewer(path, { quick, siblings });
    if (quick && engine !== "builtin" && !isRemote(path) && !isArchiveLoc(path)) void api.previewExternal(path, engine).then((ok) => ok || builtIn()).catch(builtIn);
    else builtIn();
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (renaming || (e.target as HTMLElement).tagName === "INPUT") return;
    const mod = e.ctrlKey || e.metaKey;
    const paths = selectedPaths();
    const first = entries.find((x) => selected.has(x.name));
    const extend = e.shiftKey;
    let handled = true;
    // Every key here is a shortcut from Settings → Keyboard and mouse (the defaults are the usual keys).
    const cmds = commandsFor(settings, e.nativeEvent);
    const is = (id: string) => cmds.includes(id);
    if (e.key === "Backspace" && typeFind && findText) typeInto(e.key);
    else if (mod && !e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp" || e.key === "ArrowRight" || e.key === "ArrowLeft" || e.key === "Home" || e.key === "End" || e.key === "PageDown" || e.key === "PageUp")) {
      const d =
        e.key === "ArrowDown"
          ? columnsPerRow
          : e.key === "ArrowUp"
            ? -columnsPerRow
            : e.key === "ArrowRight" && !details
              ? 1
              : e.key === "ArrowLeft" && !details
                ? -1
                : e.key === "Home"
                  ? -entries.length
                  : e.key === "End"
                    ? entries.length
                    : e.key === "PageDown"
                      ? columnsPerRow * 15
                      : e.key === "PageUp"
                        ? -columnsPerRow * 15
                        : 0;
      if (d !== 0) moveCursor(d, e.shiftKey, !e.shiftKey);
      else handled = false;
    } else if (mod && !e.altKey && e.key === " " && entries[cursor.current]) {
      selectIndex(cursor.current, { ctrlKey: true, metaKey: false, shiftKey: false });
    } else if (is("open") && first) open(first);
    else if (is("openNewTab") && first?.isDir) newTab(fullPath(first.name), { background: true });
    else if (is("selectGroup")) setGroup("select");
    else if (is("deselectGroup")) setGroup("deselect");
    else if (is("invertSelection") || is("invertSelectionAlt")) setSelected(new Set(entries.filter((x) => !selected.has(x.name)).map((x) => x.name)));
    else if (is("restoreSelection")) restoreSelection();
    else if (is("view") && first && !first.isDir) viewFile(first, false);
    else if (is("rename") && first) startRename();
    else if (is("delete") && paths.length) void deletePaths(paths, e.shiftKey);
    else if (is("newFolder")) void create(true);
    else if (is("newFile")) void create(false);
    else if (is("properties") && paths.length) void showProperties(paths);
    else if (is("cursorDown")) moveCursor(columnsPerRow, extend);
    else if (is("cursorUp")) moveCursor(-columnsPerRow, extend);
    else if (is("cursorRight") && !details) moveCursor(1, extend);
    else if (is("cursorLeft") && !details) moveCursor(-1, extend);
    else if (is("cursorFirst")) moveCursor(-entries.length, extend);
    else if (is("cursorLast")) moveCursor(entries.length, extend);
    else if (is("pageDown")) moveCursor(columnsPerRow * 15, extend);
    else if (is("pageUp")) moveCursor(-columnsPerRow * 15, extend);
    else if (is("toggleCheck") && checks && entries[cursor.current]) selectIndex(cursor.current, { ctrlKey: false, metaKey: false, shiftKey: false });
    else if (is("quickLook") && first && !first.isDir) viewFile(first, true);
    else if (is("goUpList")) {
      const up = parentPath(path);
      if (up) navigate(up);
    } else if (is("selectAll")) setSelected(new Set(entries.map((x) => x.name)));
    else if (is("copy") && paths.length) setClipboard({ paths, op: "copy" });
    else if (is("cut") && paths.length) setClipboard({ paths, op: "move" });
    else if (is("paste")) paste();
    else if (is("copyPath") && paths.length) void navigator.clipboard.writeText(paths.join("\n"));
    else if (is("clearSelection")) {
      if (continuousSelect) clearAllSelections();
      else setSelected(new Set());
      setFocusName(null);
      setFindText("");
    } else if (typeFind && e.key.length === 1 && !mod && !e.altKey) typeInto(e.key);
    else if (e.key.length === 1 && !mod && !e.altKey) {
      // Type-ahead: jump to the first name starting with what was typed.
      const now = Date.now();
      const t = typeahead.current;
      t.text = now - t.at < adv<number>(settings, "files.typeAheadMs") ? t.text + e.key.toLowerCase() : e.key.toLowerCase();
      t.at = now;
      const i = entries.findIndex((x) => x.name.toLowerCase().startsWith(t.text));
      if (i >= 0) {
        selectIndex(i, { ctrlKey: false, metaKey: false, shiftKey: false }, true);
        virtualizer.scrollToIndex(Math.floor(i / columnsPerRow));
      }
    } else handled = false;
    if (handled) {
      e.preventDefault();
      e.stopPropagation();
    }
  };

  const typeInto = (key: string) => {
    const text = nextText(findText, key);
    if (text === null) return;
    setFindText(text);
    clearTimeout(findTimer.current);
    findTimer.current = setTimeout(() => setFindText(""), adv<number>(settings, "files.typeFindResetSec") * 1000);
    const i = closestIndex(entries.map((x) => x.name), text);
    if (i >= 0) {
      selectIndex(i, { ctrlKey: false, metaKey: false, shiftKey: false }, true);
      virtualizer.scrollToIndex(Math.floor(i / columnsPerRow));
    }
  };
  useEffect(() => () => clearTimeout(findTimer.current), []);
  useEffect(() => setFindText(""), [path]);

  // ---- Hover prefetch: load a folder's listing before it is clicked ---------
  const hoverTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const onHover = (e: FileEntry) => {
    clearTimeout(hoverTimer.current);
    if (!e.isDir || !settings.performance.predictivePrefetch) return;
    if (!isRemote(path) && !isArchiveLoc(path)) hoverTimer.current = setTimeout(() => void api.prefetch([fullPath(e.name)]).catch(() => {}), Math.max(120, adv<number>(settings, "perf.prefetchDelayMs")));
  };

  const cut = clipboard?.op === "move" ? new Set(clipboard.paths) : null;
  const showExt = settings.general.showExtensions;
  const display = (e: FileEntry) => {
    if (showExt || e.isDir) return e.name;
    const i = e.name.lastIndexOf(".");
    return i > 0 ? e.name.slice(0, i) : e.name;
  };

  latestDragStateRef.current = { selected, entries };

  /** What a drag that starts on `e` carries: the whole selection if `e` is in it (across directories too), else just `e`. */
  const dragPayload = (e: FileEntry): DragPayload => {
    const { selected: curSel, entries: curEntries } = latestDragStateRef.current;
    const names = curSel.has(e.name) ? curEntries.filter((x) => curSel.has(x.name)) : [e];
    const localPaths = names.map((x) => fullPath(x.name));
    if (continuousSelect && curSel.has(e.name)) {
      const allPaths = getAllSelectedPaths(joinPath);
      if (allPaths.length > localPaths.length) {
        return {
          paths: allPaths,
          dirs: allPaths.map(() => false),
          label: `${allPaths.length} items`,
        };
      }
    }
    return {
      paths: localPaths,
      dirs: names.map((x) => x.isDir),
      label: names.length === 1 ? names[0].name : `${names.length} items`,
    };
  };

  const isArchiveDrop = (e: FileEntry) => !e.isDir && isArchiveFile(e.name) && !isRemote(path) && !isArchiveLoc(path);

  // ---- Touch (the phone layout) ---------------------------------------------
  // A tap opens. Pressing and holding starts select mode with that item ticked; from then
  // on a tap ticks or unticks. Android reports a long press as a "context menu" request;
  // iOS reports nothing, so a timer does the same job on both.
  const press = useRef<{ timer?: ReturnType<typeof setTimeout>; x: number; y: number; held: boolean }>({ x: 0, y: 0, held: false });
  const tick = (name: string, on?: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (on ?? !next.has(name)) next.add(name);
      else next.delete(name);
      return next;
    });
  const hold = (e: FileEntry) => {
    if (!press.current.held) {
      try {
        navigator.vibrate?.(12);
      } catch {
        /* no vibration motor, or not allowed */
      }
    }
    press.current.held = true;
    setSelecting(true);
    tick(e.name, true);
  };
  const touchProps = (e: FileEntry, i: number) => ({
    "data-selected": selected.has(e.name) || undefined,
    "data-cut": cut?.has(fullPath(e.name)) || undefined,
    "data-hidden": e.isHidden || undefined,
    "data-kind": kindOf(fullPath(e.name), e.isDir),
    onPointerDown: (ev: React.PointerEvent) => {
      clearTimeout(press.current.timer);
      press.current = { x: ev.clientX, y: ev.clientY, held: false };
      if (renaming || ev.button !== 0) return;
      press.current.timer = setTimeout(() => hold(e), 480);
    },
    onPointerMove: (ev: React.PointerEvent) => {
      // A finger that travels is scrolling, not holding.
      if (Math.abs(ev.clientX - press.current.x) > 10 || Math.abs(ev.clientY - press.current.y) > 10) clearTimeout(press.current.timer);
    },
    onPointerUp: () => clearTimeout(press.current.timer),
    onPointerCancel: () => clearTimeout(press.current.timer),
    onPointerLeave: () => clearTimeout(press.current.timer),
    onClick: (ev: React.MouseEvent) => {
      ev.stopPropagation();
      if (renaming) return;
      // The tap that ends a long press is not also a tap on the item.
      if (press.current.held) {
        press.current.held = false;
        return;
      }
      cursor.current = i;
      if (useStore.getState().selecting) tick(e.name);
      else open(e);
    },
    onContextMenu: (ev: React.MouseEvent) => {
      ev.preventDefault();
      ev.stopPropagation();
      clearTimeout(press.current.timer);
      hold(e);
    },
  });
  /** Phone layout: the items the bar along the bottom acts on. */
  const act = (what: "move" | "copy" | "share" | "delete" | "more", ev?: React.MouseEvent) => {
    const chosen = entries.filter((x) => selected.has(x.name));
    const paths = chosen.map((x) => fullPath(x.name));
    if (!paths.length) return;
    if (what === "move" || what === "copy") {
      setClipboard({ paths, op: what });
      setSelecting(false);
      setSelected(new Set());
      showToast(`Open the folder to ${what} ${paths.length === 1 ? "it" : "them"} to, then tap ${what === "move" ? "Move here" : "Copy here"}.`);
    } else if (what === "delete") {
      void deletePaths(paths).then((gone) => gone && setSelecting(false));
    } else if (what === "share") {
      if (chosen.some((x) => x.isDir) || isRemote(path) || isArchiveLoc(path)) return void useStore.setState({ shareFor: paths });
      const said = shareOutside(paths);
      if (said === null) useStore.setState({ shareFor: paths });
      else if (said) showToast(said);
    } else {
      const r = (ev?.currentTarget as HTMLElement | undefined)?.getBoundingClientRect();
      showMenu(r?.left ?? 0, r?.top ?? 0, chosen[0]);
    }
  };

  const itemProps = (e: FileEntry, i: number) => (mobile ? touchProps(e, i) : desktopProps(e, i));
  const desktopProps = (e: FileEntry, i: number) => ({
    // A folder takes what is dropped on it; so does an archive file, which adds to it.
    "data-drop": e.isDir || isArchiveDrop(e) ? "folder" : undefined,
    "data-drop-path": e.isDir ? fullPath(e.name) : isArchiveDrop(e) ? archiveUrl(fullPath(e.name)) : undefined,
    onPointerDown: (ev: React.PointerEvent) => {
      // Ctrl and Shift are for choosing several items, not for dragging.
      if (renaming || ev.ctrlKey || ev.shiftKey || ev.metaKey) return;
      beginDrag(ev, () => {
        // Drag actually started: never collapse multi-selection on any delayed mouse/click event after OS drag.
        collapseOnClick.current = null;
        toggleOffOnClick.current = null;
        const { selected: curSel } = latestDragStateRef.current;
        if (!curSel.has(e.name) && !checks) {
          if (continuousSelect) {
            const next = new Set(curSel);
            next.add(e.name);
            setSelected(next);
          } else {
            setSelected(new Set([e.name]));
          }
        }
        return dragPayload(e);
      });
    },
    "data-selected": selected.has(e.name) || undefined,
    "data-focused": focusName === e.name || undefined,
    "data-cut": cut?.has(fullPath(e.name)) || undefined,
    "data-hidden": e.isHidden || undefined,
    "data-kind": kindOf(fullPath(e.name), e.isDir),
    onMouseDown: (ev: React.MouseEvent) => {
      if ((ev.target as HTMLElement)?.closest?.(".rename-input") || renaming === e.name) {
        ev.stopPropagation();
        return;
      }
      collapseOnClick.current = null;
      toggleOffOnClick.current = null;
      const plain = ev.button === 0 && !ev.ctrlKey && !ev.shiftKey && !ev.metaKey;
      const itemKey = `${key}\0${e.name}`;
      const needClicks = clicksToOpen(e);
      if (!renaming && needClicks > 1 && doublePress.onMouseDown(ev, itemKey, needClicks)) {
        cancelPendingDrag();
        ev.preventDefault();
        ev.stopPropagation();
        open(e, true);
        return;
      }
      if (plain && singleOpen(e)) {
        // A click that opens the item does not also alter the selection.
        cursor.current = i;
        setFocusName(null);
      } else if (plain && !checks && selected.has(e.name) && (continuousSelect || (selected.size > 1 && adv<boolean>(settings, "files.keepSelectionOnDrag")))) {
        if (continuousSelect) {
          preClickSnapRef.current = { dir: path, name: e.name, names: new Set(selected), anchor: anchor.current, at: Date.now() };
          toggleOffOnClick.current = i;
        } else {
          collapseOnClick.current = i;
        }
        cursor.current = i;
        setFocusName(null);
      } else if (ev.button === 0) {
        if (plain && !checks && continuousSelect) {
          preClickSnapRef.current = { dir: path, name: e.name, names: new Set(selected), anchor: anchor.current, at: Date.now() };
        }
        selectIndex(i, ev);
      }
      ev.stopPropagation();
    },
    onClick: (ev: React.MouseEvent) => {
      if (collapseOnClick.current === i) {
        collapseOnClick.current = null;
        selectIndex(i, { ctrlKey: false, metaKey: false, shiftKey: false });
      }
      if (toggleOffOnClick.current === i && ev.detail < 2) {
        toggleOffOnClick.current = null;
        selectIndex(i, { ctrlKey: true, metaKey: false, shiftKey: false });
      }
      if (singleOpen(e) && ev.button === 0 && !ev.ctrlKey && !ev.shiftKey && !ev.metaKey) open(e);
    },
    onDoubleClick: () => {
      const itemKey = `${key}\0${e.name}`;
      if (clicksToOpen(e) === 2 && doublePress.shouldRunDoubleClick(itemKey)) open(e, true);
    },
    onMouseEnter: () => onHover(e),
    onAuxClick: (ev: React.MouseEvent) => {
      if (ev.button === 1 && e.isDir && adv<string>(settings, "files.middleClick") === "newTab") newTab(fullPath(e.name), { background: true });
    },
    onContextMenu: (ev: React.MouseEvent) => {
      ev.preventDefault();
      ev.stopPropagation();
      cursor.current = i;
      showMenu(ev.clientX, ev.clientY, e);
    },
  });

  const nameCell = (e: FileEntry) =>
    renaming === e.name ? (
      <input
        className="rename-input"
        defaultValue={e.name}
        autoFocus
        onFocus={(ev) => {
          if (renameInitRef.current !== e.name) {
            renameInitRef.current = e.name;
            const dot = e.isDir ? -1 : e.name.lastIndexOf(".");
            ev.target.setSelectionRange(0, dot > 0 ? dot : e.name.length);
          }
        }}
        onBlur={(ev) => void commitRename(e.name, ev.target.value.trim())}
        onKeyDown={(ev) => {
          if (ev.key === "Enter") ev.currentTarget.blur();
          if (ev.key === "Escape") setRenaming(null);
          ev.stopPropagation();
        }}
        onMouseDown={(ev) => ev.stopPropagation()}
        onClick={(ev) => ev.stopPropagation()}
        onDoubleClick={(ev) => ev.stopPropagation()}
      />
    ) : (
      <span className="file-name">{display(e)}</span>
    );

  /** The size shown for a folder: its total when folder sizes are on and it has been worked out. */
  const sizeText = (e: FileEntry) =>
    !wantSizes || e.isSymlink || isRemote(path) || isArchiveLoc(path) ? "" : folderSizes[e.name] ? `${folderSizes[e.name].complete ? "" : "≥ "}${formatSize(folderSizes[e.name].bytes)}` : "…";

  /** The selection checkbox beside an item (Settings > Files and lists > Show selection checkboxes). */
  const rowCheck = (e: FileEntry, index: number, tile = false) => (
    <input
      type="checkbox"
      className="row-check"
      data-tile={tile || undefined}
      aria-label={`Select ${e.name}`}
      checked={selected.has(e.name)}
      tabIndex={-1}
      // The click is handled on the row (it also takes Shift); this only shows the state.
      onChange={() => {}}
      onMouseDown={(ev) => {
        ev.stopPropagation();
        selectIndex(index, ev);
      }}
      onClick={(ev) => ev.stopPropagation()}
      onDoubleClick={(ev) => ev.stopPropagation()}
    />
  );

  // ---- Column header with drag-to-resize -------------------------------------
  const setWidths = (widths: Record<string, number>) => useStore.getState().setColumns({ ...columnSet, widths: { ...columnSet.widths, ...widths } }, "here");
  const resize = (def: ColumnDef, ev: React.PointerEvent) => {
    ev.preventDefault();
    ev.stopPropagation();
    const target = ev.currentTarget;
    try {
      target.setPointerCapture(ev.pointerId);
    } catch {
      /* ignore synthetic targets */
    }
    document.documentElement.setAttribute("data-resizing", "");
    const startX = ev.clientX;
    // Start from the width the column has now (Name may be narrower than it is set to).
    const start = colWidth(def.id);
    let latest = start;
    let raf = 0;
    let done = false;
    const move = (m: PointerEvent) => {
      latest = Math.max(def.min, Math.min(COLUMN_MAX_WIDTH, Math.round(start + (m.clientX - startX))));
      if (!raf) {
        raf = requestAnimationFrame(() => {
          raf = 0;
          setLiveWidths({ [def.id]: latest });
        });
      }
    };
    const up = () => {
      if (done) return;
      done = true;
      if (raf) {
        cancelAnimationFrame(raf);
        raf = 0;
      }
      target.removeEventListener("pointermove", move as EventListener);
      target.removeEventListener("pointerup", up);
      target.removeEventListener("pointercancel", up);
      target.removeEventListener("lostpointercapture", up);
      window.removeEventListener("blur", up);
      try {
        if (target.hasPointerCapture?.(ev.pointerId)) target.releasePointerCapture(ev.pointerId);
      } catch {
        /* ignore */
      }
      document.documentElement.removeAttribute("data-resizing");
      setLiveWidths({});
      setWidths({ [def.id]: latest });
    };
    target.addEventListener("pointermove", move as EventListener);
    target.addEventListener("pointerup", up);
    target.addEventListener("pointercancel", up);
    target.addEventListener("lostpointercapture", up);
    window.addEventListener("blur", up);
  };

  /** The width a column needs to show everything in it (the longest value or the heading). */
  const fitWidth = (def: ColumnDef): number => {
    const ctx = document.createElement("canvas").getContext("2d");
    const sample = scroller.current?.querySelector(".cell") ?? scroller.current?.querySelector(".column-header");
    if (!ctx || !sample) return def.width;
    ctx.font = getComputedStyle(sample).font || "13px sans-serif";
    let widest = ctx.measureText(def.label).width + 30;
    const list = sized.length > 3000 ? sized.slice(0, 3000) : sized;
    for (const e of list) {
      const text = def.id === "name" ? e.name : cellValue(def, e, extra[e.name]);
      widest = Math.max(widest, ctx.measureText(text).width + (def.id === "name" ? 64 : 24));
    }
    return Math.max(def.min, Math.min(700, Math.ceil(widest)));
  };
  const sizeToFit = (def: ColumnDef) => setWidths({ [def.id]: fitWidth(def) });

  const sortWords = (d: ColumnDef): [string, string] =>
    d.kind === "date" ? ["Oldest first", "Newest first"] : d.kind === "size" || d.kind === "number" ? ["Smallest first", "Largest first"] : ["A to Z", "Z to A"];

  const setColFilter = (id: string, values: string[]) => {
    const cols = { ...(filter.cols ?? {}) };
    if (values.length) cols[id] = values;
    else delete cols[id];
    useStore.getState().setFilter({ cols });
  };

  // Drag a heading to another place in the row; Name stays first.
  const stopHeaderDragRef = useRef<(() => void) | null>(null);
  useEffect(
    () => () => {
      clearTimeout(hoverTimer.current);
      clearTimeout(press.current.timer);
      stopHeaderDragRef.current?.();
    },
    [],
  );
  const dragHeader = (def: ColumnDef, ev: React.PointerEvent) => {
    if (def.id === "name" || ev.button !== 0) return;
    const startX = ev.clientX;
    let moving = false;
    const dropIndex = (x: number) => {
      const cells = [...(headerRef.current?.querySelectorAll<HTMLElement>(".column-cell") ?? [])];
      let to = cells.length;
      for (let i = 1; i < cells.length; i++) {
        const r = cells[i].getBoundingClientRect();
        if (x < r.left + r.width / 2) {
          to = i;
          break;
        }
      }
      return to;
    };
    const move = (m: PointerEvent) => {
      if (!moving && Math.abs(m.clientX - startX) < 6) return;
      moving = true;
      setDragCol({ id: def.id, to: dropIndex(m.clientX) });
    };
    const cleanup = () => {
      if (stopHeaderDragRef.current === cancel) stopHeaderDragRef.current = null;
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("blur", cancel);
      setDragCol(null);
    };
    const cancel = () => cleanup();
    const up = (m: PointerEvent) => {
      cleanup();
      if (!moving) return;
      // The click that follows a drag is not a request to sort.
      justDragged.current = true;
      setTimeout(() => (justDragged.current = false), 0);
      const from = columnSet.order.indexOf(def.id);
      let to = dropIndex(m.clientX);
      if (to > from) to -= 1;
      useStore.getState().setColumns(moveColumnTo(columnSet, def.id, to), "here");
    };
    stopHeaderDragRef.current?.();
    stopHeaderDragRef.current = cancel;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("blur", cancel);
  };

  const openColFilter = (def: ColumnDef, x: number, y: number) => setColFilterOpen({ id: def.id, x, y });

  // The menu of one column: what to do with it, then the choice of columns.
  const columnMenu = (def: ColumnDef | null, x: number, y: number, anchorEl?: HTMLElement) => {
    const common = ["modified", "type", "size", "created", "extension", "accessed", "dimensions", "length", "artist"];
    const here = (set: typeof columnSet) => useStore.getState().setColumns(set, "here");
    const pos = def ? columnSet.order.indexOf(def.id) : -1;
    const [asc, desc] = def ? sortWords(def) : ["", ""];
    const active = def ? (filter.cols?.[def.id]?.length ?? 0) > 0 : false;
    const own: MenuItem[] = def
      ? [
          { id: "col-sort-asc", label: `Sort: ${asc}`, checked: sort.key === def.id && sort.asc, run: () => setSort({ key: def.id, asc: true }) },
          { id: "col-sort-desc", label: `Sort: ${desc}`, checked: sort.key === def.id && !sort.asc, run: () => setSort({ key: def.id, asc: false }) },
          ...(def.id !== "name"
            ? [
                {
                  id: "col-filter",
                  label: active ? `Filter by ${def.label} (on)…` : `Filter by ${def.label}…`,
                  separatorBefore: true,
                  disabled: def.source === "disk" && noDiskDetails,
                  run: () => {
                    const r = anchorEl?.getBoundingClientRect();
                    openColFilter(def, r ? r.left : x, r ? r.bottom : y);
                  },
                },
              ]
            : []),
          ...(active ? [{ id: "col-filter-clear", label: `Clear ${def.label} filter`, run: () => setColFilter(def.id, []) }] : []),
          { id: "col-fit", label: "Size to fit", separatorBefore: true, run: () => sizeToFit(def) },
          { id: "col-reset", label: "Reset width", run: () => setWidths({ [def.id]: def.width }) },
          ...(pos > 1 ? [{ id: "col-left", label: "Move left", run: () => here(moveColumn(columnSet, def.id, -1)) }] : []),
          ...(pos >= 1 && pos < columnSet.order.length - 1 ? [{ id: "col-right", label: "Move right", run: () => here(moveColumn(columnSet, def.id, 1)) }] : []),
          ...(def.id !== "name"
            ? [
                {
                  id: "col-hide",
                  label: `Hide ${def.label}`,
                  run: () => {
                    if (active) setColFilter(def.id, []);
                    here(hideColumn(columnSet, def.id));
                  },
                },
              ]
            : []),
        ]
      : [];
    openGlobalContextMenu(x, y, [
        ...own,
        ...common.map((id, i) => {
          const d = columnDef(id)!;
          const on = columnSet.order.includes(id);
          return {
            id: `col-${id}`,
            label: d.label,
            checked: on,
            separatorBefore: i === 0 && own.length > 0,
            disabled: d.source === "disk" && noDiskDetails,
            run: () => {
              if (on && (filter.cols?.[id]?.length ?? 0) > 0) setColFilter(id, []);
              here(on ? hideColumn(columnSet, id) : showColumn(columnSet, id));
            },
          };
        }),
        { id: "col-more", label: "More…", separatorBefore: true, run: () => useStore.setState({ chooseDetailsOpen: true }) },
      ]);
  };
  const headerMenu = (x: number, y: number) => columnMenu(null, x, y);

  const header = (def: ColumnDef) => {
    const filtered = (filter.cols?.[def.id]?.length ?? 0) > 0;
    const index = columnSet.order.indexOf(def.id);
    return (
      <div
        className="column-cell"
        key={def.id}
        style={{ width: colWidth(def.id) }}
        data-dragging={dragCol?.id === def.id || undefined}
        data-drop-before={(dragCol && dragCol.to === index && dragCol.id !== def.id && dragCol.to !== columnSet.order.indexOf(dragCol.id) + 1) || undefined}
        data-drop-after={(dragCol && dragCol.to === columnSet.order.length && index === columnSet.order.length - 1 && dragCol.id !== def.id) || undefined}
        onContextMenu={(ev) => {
          ev.preventDefault();
          ev.stopPropagation();
          columnMenu(def, ev.clientX, ev.clientY, ev.currentTarget);
        }}
      >
        <button
          className="column-header"
          data-column={def.id}
          data-sorted={sort.key === def.id ? (sort.asc ? "asc" : "desc") : undefined}
          data-align={def.kind === "size" ? "end" : undefined}
          data-filtered={filtered || undefined}
          title={def.description}
          onPointerDown={(e) => dragHeader(def, e)}
          onClick={() => !justDragged.current && setSort({ key: def.id, asc: sort.key === def.id ? !sort.asc : true })}
        >
          {def.label}
        </button>
        {(def.id !== "name" || filtered) && !(def.source === "disk" && noDiskDetails) && (
          <button
            className="column-funnel"
            data-on={filtered || undefined}
            aria-label={`Filter by ${def.label}`}
            title={filtered ? `Filtered by ${def.label}` : `Filter by ${def.label}`}
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              const r = e.currentTarget.parentElement!.getBoundingClientRect();
              openColFilter(def, r.left, r.bottom);
            }}
          >
            <Icon name="filter" size={11} />
          </button>
        )}
        <div className="column-grip" role="separator" aria-label={`Resize ${def.label}`} onPointerDown={(e) => resize(def, e)} onDoubleClick={() => sizeToFit(def)} title="Drag to resize; double-click to fit" />
      </div>
    );
  };

  const totalSize = useMemo(() => entries.reduce((s, e) => s + e.size, 0), [entries]);
  const selectedSize = useMemo(() => {
    if (selected.size === 0) return 0;
    let sum = 0;
    for (const e of entries) {
      if (selected.has(e.name)) sum += e.size;
    }
    return sum;
  }, [entries, selected]);
  const otherSel = continuousSelect ? getOtherSelectionSummary(path) : { otherCount: 0, otherDirs: 0 };
  const filtered = isFiltering(filter);
  const needsMobileConsent = isMobilePath(path) && !isMobileConsented(settings, path);
  const mobileRoot = mobileDeviceRoot(path);

  const loadingDir = useStore((s) => (s.loadingDir?.path === path ? s.loadingDir : null));
  const loadingBanner = loadingDir ? loadingNotice(loadingDir, Date.now(), formatDuration) : null;
  const deviceSnap = { devices, drives, os: info?.os, devicesLoaded, drivesLoaded };
  useEffect(() => {
    if (!error && current && !loading && !partialStreamRef.current) {
      markPathLive(path, drives, info?.os);
    } else if (error && looksLikeDisconnectErrorText(error)) {
      unmarkPathLive(path, drives, info?.os);
    }
  }, [error, current, loading, path, drives, info?.os]);
  const disconnectedDev = disconnectedDeviceForPath(path, deviceSnap);
  const disconnectedBanner =
    disconnectedDev && (!current || !!error || disconnectedDev.kind === "mobile")
      ? disconnectedBannerCopy(disconnectedDev)
      : null;
  const attributedError = error ? attributeDeviceError(error, [path], deviceSnap, "open this folder") : null;
  const isDisconnectErr = !!error && (!!disconnectedDev || looksLikeDisconnectErrorText(error));

  return (
    <div className="file-view" data-view={details ? "details" : "grid"} data-level={level} data-selecting={(mobile && selecting) || undefined}>
      {disconnectedBanner && (
        <div className="analysis-banner device-disconnected-banner" role="alert">
          <Icon name="warning" size={16} />
          <div className="dir-loading-copy">
            <strong>{disconnectedBanner.title}</strong>
            <span>{disconnectedBanner.detail}</span>
          </div>
        </div>
      )}
      {loadingBanner && (
        <div className="analysis-banner dir-loading-banner" role="status">
          <div className="dir-loading-copy">
            <strong>{loadingBanner.title}</strong>
            <span>{loadingBanner.detail}</span>
          </div>
          <button className="secondary" type="button" onClick={refresh}>
            Retry
          </button>
          <div className="loading-bar" data-indeterminate={loadingBanner.fraction == null ? "" : undefined} aria-hidden="true">
            <i style={loadingBanner.fraction == null ? undefined : { width: `${Math.round(loadingBanner.fraction * 100)}%` }} />
          </div>
        </div>
      )}
      {needsMobileConsent && mobileRoot && (
        <div className="analysis-banner" role="region" aria-label="Mobile device read and cache permission">
          <span>
            Allow caching &amp; disk usage analysis for <strong>{mobileRoot.replace(/^mtp:\/\//, "")}</strong>?
          </span>
          <button
            className="primary"
            onClick={() => {
              useStore.getState().updateSettings((s) => grantMobileConsent(s, path, true));
              refresh();
            }}
          >
            Allow reading &amp; caching
          </button>
        </div>
      )}
      {group && (
        <SelectGroup
          mode={group}
          entries={entries}
          folder={path}
          onClose={() => setGroup(null)}
          onApply={(names) => setSelected(group === "select" ? new Set([...selected, ...names]) : new Set([...selected].filter((n) => !names.includes(n))))}
        />
      )}
      <div
        ref={scroller}
        className="file-scroller"
        data-scroll-keep="files"
        data-zoomed={zoom !== 1 || undefined}
        style={zoom !== 1 ? ({ fontSize: `calc(var(--font-size) * ${zoom})`, "--view-zoom": zoom } as React.CSSProperties) : undefined}
        data-refreshing={refreshing}
        data-drop="folder"
        data-drop-path={path}
        tabIndex={0}
        onScroll={onListScroll}
        onKeyDown={onKeyDown}
        onBlur={() => setFocusName(null)}
        // Typing goes to the folder only while it has the focus, so a click on it must give it —
        // but clicking inside an active inline rename or form input must keep focus on that input so the cursor can be placed.
        onMouseDownCapture={(ev) => {
          if ((ev.target as HTMLElement)?.closest?.(".rename-input, input, textarea, select, [contenteditable]")) return;
          if (!mobile) scroller.current?.focus({ preventScroll: true });
        }}
        onMouseDown={mobile ? undefined : startBand}
        onContextMenu={(ev) => {
          ev.preventDefault();
          // On a phone a long press on empty space does nothing; the menu is in the bar on top.
          if (mobile) return;
          if (!checks && !continuousSelect) setSelected(new Set());
          showMenu(ev.clientX, ev.clientY, null);
        }}
      >
        <div className="refresh-sweep" data-pulse={refreshing} aria-hidden="true"><i /></div>
        {details && !mobile && (
          <div
            ref={headerRef}
            className="file-header"
            style={{ width: rowsWidth + 14, minWidth: "100%" }}
            onMouseDown={(e) => e.stopPropagation()}
            onContextMenu={(ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              headerMenu(ev.clientX, ev.clientY);
            }}
          >
            {checks && (
              <span className="row-check-head">
                <input
                  type="checkbox"
                  aria-label="Select all items"
                  checked={entries.length > 0 && selected.size === entries.length}
                  ref={(el) => {
                    if (el) el.indeterminate = selected.size > 0 && selected.size < entries.length;
                  }}
                  onChange={() => setSelected(selected.size === entries.length ? new Set() : new Set(entries.map((x) => x.name)))}
                />
              </span>
            )}
            {shown.map(header)}
          </div>
        )}
        {error && isRemote(path) && /^(needs-login|untrusted-host|changed-host):/.test(error) ? (
          <div className="empty-state">
            <strong>Log in to {remoteLabel(path)}</strong>
            <span>The password is not kept between sessions.</span>
            <button className="primary" onClick={() => useStore.getState().openConnect({ url: path })}>Log in…</button>
          </div>
        ) : error && error.startsWith("locked:") ? (
          <LockedCard path={path} onOpened={refresh} />
        ) : error ? (
          <div className="empty-state" data-error>
            <strong>{isDisconnectErr ? `${disconnectedDev?.name ?? "Device"} is disconnected` : "This folder can't be opened"}</strong>
            <span>{attributedError}</span>
            {isDisconnectErr && (
              <button className="secondary" onClick={refresh}>Retry</button>
            )}
            <MacAccessHelp error={error} />
          </div>
        ) : !current ? (
          <div className="loading-bar" />
        ) : entries.length === 0 ? (
          <div className="empty-state"><strong>{filtered ? "Nothing matches the filter." : "This folder is empty."}</strong>{!filtered && <span>Drop files here, or use New to make something.</span>}</div>
        ) : (
          <div className="file-rows" style={{ height: virtualizer.getTotalSize() }}>
            {details
              ? visibleRows.map((row) =>
                (() => {
                  const e = entries[row.index];
                  if (!e) return null;
                  if (mobile)
                    return (
                      <div key={e.name} className="file-row m-row" data-alt={(row.index & 1) === 1 || undefined} data-dir={e.isDir || undefined} style={{ transform: `translateY(${row.start}px)`, height: rowHeight }} {...itemProps(e, row.index)}>
                        <span className="m-check" aria-hidden="true"><Icon name="check" size={14} /></span>
                        <span className="m-thumb"><Thumb path={fullPath(e.name)} name={e.name} isDir={e.isDir} modified={e.modified} size={mobileRow.thumbPx} iconSize={mobileRow.iconPx} view="small" rowIndex={row.index} thumbDelayMs={scrollPlan.thumbSettleMs} /></span>
                        <span className="m-text">
                          {nameCell(e)}
                          <span className="m-meta">
                            {shown
                              .filter((d) => d.id !== "name" && d.id !== "type")
                              .slice(0, 3)
                              .map((d) => (d.id === "size" && e.isDir ? sizeText(e) : cellValue(d, e, extra[e.name])))
                              .filter(Boolean)
                              .join("  ·  ")}
                          </span>
                        </span>
                        {e.isDir && <span className="m-chevron" aria-hidden="true"><Icon name="chevron" size={14} /></span>}
                        <button
                          className="m-more"
                          aria-label={`More actions for ${e.name}`}
                          onPointerDown={(ev) => ev.stopPropagation()}
                          onClick={(ev) => {
                            ev.stopPropagation();
                            const r = ev.currentTarget.getBoundingClientRect();
                            cursor.current = row.index;
                            showMenu(r.left, r.bottom, e);
                          }}
                        >
                          <Icon name="more" size={18} />
                        </button>
                      </div>
                    );
                  return (
                    <div
                      key={e.name}
                      className="file-row"
                      data-alt={(row.index & 1) === 1 || undefined}
                      data-dir={e.isDir || undefined}
                      style={{ transform: `translateY(${row.start - headerHeight}px)`, height: rowHeight, width: rowsWidth }}
                      {...itemProps(e, row.index)}
                    >
                      {shown.map((d) =>
                        d.id === "name" ? (
                          <div className="cell cell-name" key="name" style={{ width: nameWidth }}>
                            {checks && rowCheck(e, row.index)}
                            <Thumb path={fullPath(e.name)} name={e.name} isDir={e.isDir} modified={e.modified} size={Math.round((baseUiIcon + 2) * zoom)} iconSize={detailsIcon} view="details" rowIndex={row.index} thumbDelayMs={scrollPlan.thumbSettleMs} />
                            {nameCell(e)}
                          </div>
                        ) : (
                          <div className="cell" key={d.id} data-kind={d.kind} data-column={d.id} style={{ width: colWidth(d.id) }}>
                            {d.id === "size" && e.isDir ? sizeText(e) : cellValue(d, e, extra[e.name])}
                          </div>
                        ),
                      )}
                    </div>
                  );
                })()
              )
              : (tileLayoutItems ?? []).map(({ e, index, rowIndex, x, y, moveMs }) => (
                  <div
                    key={e.name}
                    className="file-tile tile-positioned"
                    data-layout={tileLayout.mode}
                    style={{
                      translate: `${x}px ${y}px`,
                      width: tileW,
                      height: tileH - 4,
                      ["--tile-move-ms" as string]: `${moveMs}ms`,
                    }}
                    title={mobile ? undefined : e.name}
                    {...itemProps(e, index)}
                  >
                    {mobile && <span className="m-check" aria-hidden="true"><Icon name="check" size={14} /></span>}
                    {checks && rowCheck(e, index, true)}
                    <Thumb path={fullPath(e.name)} name={e.name} isDir={e.isDir} modified={e.modified} size={tileLayout.icon} view={level} rowIndex={rowIndex} thumbDelayMs={scrollPlan.thumbSettleMs} />
                    {nameCell(e)}
                  </div>
                ))}
          </div>
        )}
        {bandVisible && <div ref={bandRef} className="select-band" data-closing={bandClosing || undefined} />}
      </div>
      {mobile && selecting && (
        <>
          <div className="m-select-top" role="toolbar" aria-label="Selection">
            <button className="m-icon-button" aria-label="Stop selecting" onClick={() => { setSelecting(false); setSelected(new Set()); }}>
              <Icon name="close" size={20} />
            </button>
            <strong>{selected.size === 0 ? "Select items" : `${selected.size.toLocaleString()} selected`}</strong>
            {selectedSize > 0 && <span className="muted">{formatSize(selectedSize)}</span>}
            <span className="grow" />
            <button className="m-text-button" onClick={() => setSelected(selected.size === entries.length ? new Set() : new Set(entries.map((x) => x.name)))}>
              {selected.size === entries.length && entries.length > 0 ? "None" : "All"}
            </button>
          </div>
          <div className="m-actions" role="toolbar" aria-label="Actions for the selected items" data-empty={selected.size === 0 || undefined}>
            {(
              [
                ["move", "Move", "cut"],
                ["copy", "Copy", "copy"],
                ["share", "Share", "share"],
                ["delete", "Delete", "trash"],
                ["more", "More", "more"],
              ] as const
            ).map(([id, label, icon]) => (
              <button key={id} disabled={selected.size === 0} data-danger={id === "delete" || undefined} onClick={(ev) => act(id, ev)}>
                <Icon name={icon} size={22} />
                <span>{label}</span>
              </button>
            ))}
          </div>
        </>
      )}
      {typeFind && findText && (
        <div className="type-find" role="status">
          Find: <strong>{findText}</strong>
        </div>
      )}
      <div className="status-bar">
        <span>
          {entries.length.toLocaleString()} item{entries.length === 1 ? "" : "s"}
          {loading ? " so far, still loading…" : ""}
          {filtered && current ? ` (filtered from ${current.entries.length.toLocaleString()})` : ""}
        </span>
        {(selected.size > 0 || otherSel.otherCount > 0) && (
          <span>
            {(selected.size + otherSel.otherCount).toLocaleString()} selected
            {otherSel.otherCount > 0 && selected.size > 0
              ? ` (${selected.size.toLocaleString()} here · ${otherSel.otherCount.toLocaleString()} elsewhere)`
              : otherSel.otherCount > 0
                ? ` in ${otherSel.otherDirs} other folder${otherSel.otherDirs === 1 ? "" : "s"}`
                : ""}
            {selectedSize > 0 ? ` · ${formatSize(selectedSize)}` : ""}
          </span>
        )}
        {selected.size === 0 && otherSel.otherCount === 0 && totalSize > 0 && <span>{formatSize(totalSize)} in total</span>}
        {clipboard && (
          <span className="status-clipboard">
            {clipboard.paths.length} item{clipboard.paths.length === 1 ? "" : "s"} ready to {clipboard.op === "move" ? "move" : "copy"} · Ctrl+V to paste
          </span>
        )}
      </div>
      {colFilterOpen && columnDef(colFilterOpen.id) && (
        <ColumnFilter
          label={columnDef(colFilterOpen.id)!.label}
          x={colFilterOpen.x}
          y={colFilterOpen.y}
          facets={columnFacets(columnDef(colFilterOpen.id)!, current?.entries ?? [], extra)}
          selected={filter.cols?.[colFilterOpen.id] ?? []}
          loading={openFilterDisk && (current?.entries ?? []).some((e) => extra[e.name] === undefined)}
          onChange={(v) => setColFilter(colFilterOpen.id, v)}
          onClose={() => setColFilterOpen(null)}
        />
      )}
    </div>
  );
}
