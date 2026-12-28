// Details pane: everything the OS knows about the selection, plus folder
// statistics and checksums computed on demand in the background.

import { useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  on,
  type CategoryUsage,
  type Details,
  type Drive,
  type FileEntry,
  type FolderStats,
  type MultiStats,
  type PathStat,
} from "../api";
import { useStore } from "../store";
import { adv } from "../settings/advanced";
import { peekInstantEntryMap, peekInstantListing } from "../util/instantListingCache";
import {
  folderLiveKey,
  folderLiveSummary,
  isLiveAt,
  liveKey,
  liveSummary,
  setInspectedFolder,
  useLive,
  type LiveFile,
} from "../util/liveFiles";
import { formatCount, formatDate, formatDuration, formatSize, kindOf, typeLabel } from "../util/format";
import { VIDEO_EXTS } from "../util/thumbKinds";
import { baseName, dirKey, isArchiveLoc, isRemote, joinPath, maskAddresses, parentPath, parseLocation } from "../util/path";
import {
  canAutoCalculateRemoteFolderSizes,
  isServerNetworkOrMobilePath,
  matchDriveVolume,
  shouldAutoMeasurePath,
} from "../util/remoteSizingPolicy";
import { peekSessionFolderSizeByPath } from "../util/sessionFolderSizes";
import { FileIcon, Icon } from "./Icons";
import { InspectorPeek } from "./InspectorPeek";
import { Thumb } from "./Thumb";
import { loadOpener, onOpenersForgotten, openerApplies, peekOpener, showOpener } from "../util/opener";
import {
  attributeDeviceError,
  disconnectedBannerCopy,
  disconnectedDeviceForPath,
  looksLikeDisconnectErrorText,
} from "../util/deviceConnection";

function Row({ label, value, mono }: { label: string; value: React.ReactNode; mono?: boolean }) {
  if (value == null || value === "") return null;
  return (
    <div className="details-row">
      <dt>{label}</dt>
      <dd className={mono ? "mono" : undefined}>{value}</dd>
    </div>
  );
}

/** "Opens with": the program a double-click starts, with its picture, and a way to change it. */
function OpensWith({ path, isDir }: { path: string; isDir: boolean }) {
  const [opener, setOpener] = useState(() => peekOpener(path, true));
  // Asked again when the program for some kind of file was just changed.
  const [asked, setAsked] = useState(0);
  useEffect(() => onOpenersForgotten(() => setAsked((n) => n + 1)), []);
  useEffect(() => {
    let alive = true;
    setOpener(peekOpener(path, true));
    if (!isDir) void loadOpener(path, true).then((o) => alive && setOpener(o)).catch(() => {});
    return () => {
      alive = false;
    };
  }, [path, isDir, asked]);
  const change = () => useStore.getState().chooseApp(path);
  if (isDir) return <Row label="Opens in" value="This window" />;
  if (!opener) return null;
  const words = opener.kind === "app" ? opener.name : opener.kind === "runs" ? "Runs itself" : opener.kind === "missing" ? `${opener.name || "The program"} is missing` : "No program set";
  const icon = opener.iconUrl ? <img src={opener.iconUrl} width={16} height={16} alt="" draggable={false} /> : null;
  return (
    <Row
      label="Opens with"
      value={
        <span className="opens-with" data-kind={opener.kind} title={opener.id || undefined}>
          {icon}
          <span className="opens-with-name">{words}</span>
          {opener.kind !== "runs" && (
            <button className="link-btn" onClick={change}>
              {opener.kind === "app" ? "Change…" : "Choose…"}
            </button>
          )}
        </span>
      }
    />
  );
}

/** The files among these paths that are being written right now (empty when following is off). */
function useGrowing(paths: string[], on: boolean): LiveFile[] {
  const key = useLive((st) => (on ? liveKey(st.files, paths) : ""));
  return useMemo(() => {
    if (!key) return [];
    const files = useLive.getState().files;
    return paths.map((p) => files[p]).filter((l): l is LiveFile => !!l && l.growing);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
}

/** A transfer of this app that is writing into the folder of this file, if any. */
function transferFor(path: string) {
  const dir = parentPath(path);
  return Object.values(useStore.getState().transfers).find((t) => t.phase === "running" && dir != null && t.destDir === dir);
}

/** How a growing file is doing: how much, how fast, for how long. */
function LiveRows({ file, name }: { file: LiveFile; name?: string }) {
  const sum = liveSummary(file, Date.now());
  const t = transferFor(file.path);
  const paceMs = useLive((st) => st.meta.paceMs);
  const budgetLabel = useLive((st) => st.meta.budgetLabel);
  return (
    <dl className="details-list live-rows" data-live>
      {name && <div className="details-row"><dt>File</dt><dd>{name}</dd></div>}
      <Row label="Status" value={t ? "Being copied by this app" : "Being written"} />
      <Row label="Written so far" value={`${formatSize(file.size)}${sum.added > 0 ? ` (+${formatSize(sum.added)} since it was seen)` : ""}`} />
      <Row label="Speed now" value={file.rate > 0 ? `${formatSize(file.rate)}/s` : "paused"} />
      <Row label="Average speed" value={sum.average > 0 ? `${formatSize(sum.average)}/s` : null} />
      <Row label="Fastest" value={file.peak > 0 ? `${formatSize(file.peak)}/s` : null} />
      <Row label="Followed for" value={formatDuration(sum.seconds)} />
      <Row label="Last change" value={sum.sinceChange < 1.5 ? "just now" : `${Math.round(sum.sinceChange)} s ago`} />
      <Row label="Update pace" value={`${paceMs} ms · ${budgetLabel}`} />
      {t && t.bytesTotal > 0 && <Row label="This copy" value={`${Math.min(100, Math.round((t.bytesDone / t.bytesTotal) * 100))}% of ${formatSize(t.bytesTotal)}${t.etaSecs ? `, about ${formatDuration(t.etaSecs)} left` : ""}`} />}
    </dl>
  );
}

export function seedMultiSummary(paths: string[], showHidden: boolean): MultiStats | null {
  if (paths.length === 0) return null;
  const dirCache = new Map<string, Map<string, FileEntry> | null>();
  let lastRawParent: string | null = null;
  let lastPrefix = "";
  let lastParentKey = "";
  let lastDirMap: Map<string, FileEntry> | null = null;
  const splitParentAndName = (p: string): [string | null, string] => {
    if (lastPrefix && p.startsWith(lastPrefix)) {
      const tail = p.slice(lastPrefix.length);
      if (!tail.includes("/") && !tail.includes("\\")) {
        return [lastRawParent, tail];
      }
    }
    const parent = parentPath(p);
    if (parent) {
      lastRawParent = parent;
      lastPrefix = parent.endsWith("/") || parent.endsWith("\\") ? parent : `${parent}${p.includes("\\") ? "\\" : "/"}`;
      lastParentKey = dirKey(parent);
    } else {
      lastRawParent = null;
      lastPrefix = "";
      lastParentKey = "";
    }
    return [parent, baseName(p)];
  };

  let matched = 0;
  let fileCount = 0;
  let folderCount = 0;
  let symlinkCount = 0;
  let hiddenCount = 0;
  let zeroByteCount = 0;
  let nestedFiles = 0;
  let nestedFolders = 0;
  let emptyFolders = 0;
  let maxDepth = 0;
  let foldersMeasured = 0;
  let foldersFromCache = 0;
  let directFileBytes = 0;
  let folderBytes = 0;
  let minSize: number | null = null;
  let maxSize: number | null = null;
  const sizes: number[] = [];
  const extMap = new Map<string, { count: number; bytes: number }>();
  const catMap = new Map<string, { count: number; bytes: number }>();
  const topLargest: { path: string; value: number }[] = [];
  let minTopLargest = -1;
  const pushTopLargest = (path: string, value: number) => {
    if (topLargest.length < 8) {
      topLargest.push({ path, value });
      if (topLargest.length === 8) minTopLargest = Math.min(...topLargest.map((x) => x.value));
    } else if (value > minTopLargest) {
      let minIdx = 0;
      for (let i = 1; i < topLargest.length; i++) if (topLargest[i].value < topLargest[minIdx].value) minIdx = i;
      topLargest[minIdx] = { path, value };
      minTopLargest = Math.min(...topLargest.map((x) => x.value));
    }
  };
  let newestModified: PathStat | null = null;
  let oldestModified: PathStat | null = null;
  let newestCreated: PathStat | null = null;
  let oldestCreated: PathStat | null = null;
  let commonParent: string | null = null;
  const parentSet = new Set<string>();

  const limit = Math.min(paths.length, 2000);
  for (let i = 0; i < limit; i++) {
    const p = paths[i];
    const [parent, name] = splitParentAndName(p);
    if (!parent) continue;
    if (parent !== lastRawParent || lastDirMap === undefined) {
      lastParentKey = dirKey(parent);
    }
    let map = dirCache.get(lastParentKey);
    if (map === undefined) {
      map = peekInstantEntryMap(parent, showHidden);
      dirCache.set(lastParentKey, map);
    }
    lastDirMap = map;
    const e = map?.get(name) ?? null;
    if (!e) continue;
    matched++;
    parentSet.add(lastParentKey);
    if (matched === 1) commonParent = parent;
    else if (commonParent !== parent) commonParent = null;
    if (e.isSymlink) symlinkCount++;
    if (e.isHidden) hiddenCount++;

    if (e.isDir) {
      folderCount++;
      const cached = statsMemo.get(dirKey(p))?.data;
      if (cached) {
        foldersMeasured++;
        foldersFromCache++;
        folderBytes += cached.totalBytes;
        nestedFiles += cached.files;
        nestedFolders += cached.folders;
        emptyFolders += cached.emptyFolders;
        maxDepth = Math.max(maxDepth, cached.maxDepth);
        for (const t of cached.byType) {
          const cur = extMap.get(t.extension) ?? { count: 0, bytes: 0 };
          cur.count += t.count;
          cur.bytes += t.bytes;
          extMap.set(t.extension, cur);
          const cat = kindOf(t.extension === "(none)" ? "file" : `file.${t.extension}`, false);
          const curCat = catMap.get(cat) ?? { count: 0, bytes: 0 };
          curCat.count += t.count;
          curCat.bytes += t.bytes;
          catMap.set(cat, curCat);
        }
        for (const l of cached.largest) pushTopLargest(l.path, l.value);
        if (cached.newest && (!newestModified || cached.newest.value > newestModified.value)) newestModified = cached.newest;
        if (cached.oldest && (!oldestModified || cached.oldest.value < oldestModified.value)) oldestModified = cached.oldest;
      } else {
        const sess = peekSessionFolderSizeByPath(p, parent, name);
        if (sess) {
          foldersMeasured++;
          foldersFromCache++;
          folderBytes += sess.bytes;
          nestedFiles += sess.files;
        }
      }
    } else {
      fileCount++;
      const sz = Math.max(0, e.size);
      directFileBytes += sz;
      if (sz === 0) zeroByteCount++;
      sizes.push(sz);
      if (minSize === null || sz < minSize) minSize = sz;
      if (maxSize === null || sz > maxSize) maxSize = sz;
      const dot = e.name.lastIndexOf(".");
      const ext = dot > 0 && dot + 1 < e.name.length ? e.name.slice(dot + 1).toLowerCase() : "(none)";
      const curExt = extMap.get(ext) ?? { count: 0, bytes: 0 };
      curExt.count++;
      curExt.bytes += sz;
      extMap.set(ext, curExt);
      const cat = kindOf(e.name, false);
      const curCat = catMap.get(cat) ?? { count: 0, bytes: 0 };
      curCat.count++;
      curCat.bytes += sz;
      catMap.set(cat, curCat);
      pushTopLargest(p, sz);
      if (e.modified) {
        if (!newestModified || e.modified > newestModified.value) newestModified = { path: p, value: e.modified };
        if (!oldestModified || e.modified < oldestModified.value) oldestModified = { path: p, value: e.modified };
      }
      if (e.created) {
        if (!newestCreated || e.created > newestCreated.value) newestCreated = { path: p, value: e.created };
        if (!oldestCreated || e.created < oldestCreated.value) oldestCreated = { path: p, value: e.created };
      }
    }
  }

  if (matched === 0) return null;
  let medianSize: number | null = null;
  if (sizes.length > 0) {
    const sortedSizes = new Float64Array(sizes);
    sortedSizes.sort();
    const mid = sortedSizes.length >> 1;
    medianSize =
      sortedSizes.length % 2 === 1
        ? sortedSizes[mid]
        : Math.round((sortedSizes[mid - 1] + sortedSizes[mid]) / 2);
  }
  const averageSize: number | null = fileCount > 0 ? Math.round(directFileBytes / fileCount) : null;
  const totalBytes = directFileBytes + folderBytes;
  const byType: { extension: string; count: number; bytes: number }[] = [...extMap.entries()]
    .map(([extension, v]) => ({ extension, count: v.count, bytes: v.bytes }))
    .sort((a, b) => b.bytes - a.bytes || b.count - a.count)
    .slice(0, 12);
  const categories: CategoryUsage[] = [...catMap.entries()]
    .map(([category, v]) => ({ category, count: v.count, bytes: v.bytes }))
    .sort((a, b) => b.bytes - a.bytes || b.count - a.count);
  topLargest.sort((a, b) => b.value - a.value);

  return {
    totalItems: paths.length > limit ? paths.length : matched,
    fileCount,
    folderCount,
    symlinkCount,
    hiddenCount,
    readonlyCount: 0,
    zeroByteCount,
    nestedFiles,
    nestedFolders,
    emptyFolders,
    maxDepth,
    foldersMeasured,
    foldersFromCache,
    totalBytes,
    directFileBytes,
    folderBytes,
    totalSizeOnDisk: totalBytes,
    minSize,
    maxSize,
    averageSize,
    medianSize,
    newestModified,
    oldestModified,
    newestCreated,
    oldestCreated,
    commonParent,
    uniqueParents: parentSet.size,
    uniqueExtensions: extMap.size,
    categories,
    byType,
    largest: topLargest,
    attributes: [],
    complete: folderCount === foldersMeasured,
  };
}

/** Synthesize immediate partial FolderStats from cached listing entries while recursive walk starts. */
export function seedFolderStatsFromListing(target: string, showHidden: boolean): FolderStats | null {
  const hit = peekInstantListing(target, showHidden);
  if (!hit) return null;
  let files = 0;
  let folders = 0;
  let totalBytes = 0;
  let newest: PathStat | null = null;
  let oldest: PathStat | null = null;
  const extMap = new Map<string, { count: number; bytes: number }>();
  const topLargest: PathStat[] = [];
  let minTop = -1;
  for (const e of hit.entries) {
    if (e.isDir) {
      folders++;
      const childPath = joinPath(target, e.name);
      const cached = statsMemo.get(dirKey(childPath))?.data;
      if (cached) {
        totalBytes += cached.totalBytes;
        files += cached.files;
        folders += cached.folders;
      } else {
        const sess = peekSessionFolderSizeByPath(childPath, target, e.name);
        if (sess) {
          totalBytes += sess.bytes;
          files += sess.files;
        }
      }
      continue;
    }
    files++;
    const sz = Math.max(0, e.size);
    totalBytes += sz;
    const dot = e.name.lastIndexOf(".");
    const ext = dot > 0 && dot + 1 < e.name.length ? e.name.slice(dot + 1).toLowerCase() : "(none)";
    const cur = extMap.get(ext) ?? { count: 0, bytes: 0 };
    cur.count++;
    cur.bytes += sz;
    extMap.set(ext, cur);
    const full = joinPath(target, e.name);
    if (topLargest.length < 5) {
      topLargest.push({ path: full, value: sz });
      if (topLargest.length === 5) minTop = Math.min(...topLargest.map((x) => x.value));
    } else if (sz > minTop) {
      let idx = 0;
      for (let i = 1; i < topLargest.length; i++) if (topLargest[i].value < topLargest[idx].value) idx = i;
      topLargest[idx] = { path: full, value: sz };
      minTop = Math.min(...topLargest.map((x) => x.value));
    }
    if (e.modified) {
      if (!newest || e.modified > newest.value) newest = { path: full, value: e.modified };
      if (!oldest || e.modified < oldest.value) oldest = { path: full, value: e.modified };
    }
  }
  const byType = [...extMap.entries()]
    .map(([extension, v]) => ({ extension, count: v.count, bytes: v.bytes }))
    .sort((a, b) => b.bytes - a.bytes || b.count - a.count)
    .slice(0, 12);
  topLargest.sort((a, b) => b.value - a.value);
  return {
    files,
    folders,
    totalBytes,
    maxDepth: files > 0 || folders > 0 ? 1 : 0,
    largest: topLargest,
    byType,
    newest,
    oldest,
    emptyFolders: 0,
    complete: false,
  };
}

/** What a group of selected items adds up to: rich collective stats powered by index/cache + parallel stat. */
function MultiSummary({ paths }: { paths: string[] }) {
  const settings = useStore((st) => st.settings);
  const drives = useStore((st) => st.drives);
  const connectionState = useStore((st) => st.connectionState);
  const showHidden = settings?.general.showHidden ?? false;
  const key = paths.join("\n");
  const [multiState, setMultiState] = useState<{ key: string; data: MultiStats | null }>(() => ({
    key,
    data: seedMultiSummary(paths, showHidden),
  }));
  const [archiveItems, setArchiveItems] = useState<Details[] | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [nonce, setNonce] = useState(0);
  const [forceLive, setForceLive] = useState(false);
  const parentKeysKey = useMemo(() => {
    const keys = new Set<string>();
    let prevPrefix = "";
    for (let i = 0; i < paths.length; i++) {
      const p = paths[i];
      if (prevPrefix && p.startsWith(prevPrefix)) {
        const tail = p.slice(prevPrefix.length);
        if (!tail.includes("/") && !tail.includes("\\")) continue;
      }
      const par = parentPath(p);
      if (par) {
        prevPrefix = par.endsWith("/") || par.endsWith("\\") ? par : `${par}${p.includes("\\") ? "\\" : "/"}`;
        keys.add(dirKey(par));
      }
    }
    return [...keys].sort().join("\n");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  const version = useStore((st) => {
    if (!parentKeysKey) return 0;
    let sum = 0;
    for (const k of parentKeysKey.split("\n")) sum += st.dirVersion[k] ?? 0;
    return sum;
  });
  const seenManualNonce = useRef(0);
  const inFlightRef = useRef(false);
  const pendingRef = useRef<{ paths: string[]; key: string; autoMeasure: boolean; manualForce: boolean } | null>(null);
  const liveOn = !!settings && adv<boolean>(settings, "live.enabled") && adv<boolean>(settings, "live.details");
  const hasArchive = paths.some((p) => isArchiveLoc(p));
  const hasNetOrRemote = paths.some((p) => isServerNetworkOrMobilePath(p, drives));
  const autoMeasure =
    !!settings &&
    adv<boolean>(settings, "files.folderSizes") &&
    adv<boolean>(settings, "cache.autoMeasureSelection") &&
    (!hasNetOrRemote || canAutoCalculateRemoteFolderSizes(settings, connectionState));
  const growing = useGrowing(paths, liveOn);
  const seeded = useMemo(() => (hasArchive ? null : seedMultiSummary(paths, showHidden)), [hasArchive, paths, showHidden]);
  const multi = useMemo(() => {
    if (multiState.key === key && multiState.data) return multiState.data;
    return seeded;
  }, [multiState, key, seeded]);

  useEffect(() => {
    setForceLive(false);
    setNonce(0);
    seenManualNonce.current = 0;
    setRefreshing(false);
  }, [key]);

  useEffect(() => {
    if (hasArchive) {
      setMultiState({ key, data: null });
      setArchiveItems(null);
      let alive = true;
      const t = setTimeout(async () => {
        const got: Details[] = [];
        const queue = paths.slice(0, 500);
        await Promise.all(
          Array.from({ length: 6 }, async () => {
            for (let p = queue.shift(); p !== undefined && alive; p = queue.shift()) {
              const d = await api.getDetails(p).catch(() => null);
              if (d) got.push(d);
            }
          }),
        );
        if (alive) setArchiveItems(got);
      }, 20);
      return () => {
        alive = false;
        clearTimeout(t);
      };
    }

    let alive = true;
    const isManual = nonce > seenManualNonce.current;
    seenManualNonce.current = nonce;
    if (isManual) setRefreshing(true);

    const runFetch = (req: { paths: string[]; key: string; autoMeasure: boolean; manualForce: boolean }) => {
      inFlightRef.current = true;
      void api
        .multiSelectionStats(req.paths, req.autoMeasure, req.manualForce)
        .then((res) => {
          if (alive) {
            setMultiState({ key: req.key, data: res });
            setRefreshing(false);
          }
        })
        .catch(() => alive && setRefreshing(false))
        .finally(() => {
          inFlightRef.current = false;
          const queued = pendingRef.current;
          if (alive && queued) {
            pendingRef.current = null;
            runFetch(queued);
          }
        });
    };

    const unlisten = on("multi-stats-updated", (ev) => {
      if (alive && ev.key === key) {
        setMultiState({ key: ev.key, data: ev.stats });
        setRefreshing(false);
      }
    });

    const req = {
      paths,
      key,
      autoMeasure: autoMeasure || forceLive,
      manualForce: isManual && forceLive,
    };
    if (inFlightRef.current) {
      pendingRef.current = req;
    } else {
      pendingRef.current = null;
      runFetch(req);
    }
    return () => {
      alive = false;
      pendingRef.current = null;
      void unlisten.then((off) => off());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, autoMeasure, hasArchive, nonce, forceLive, version]);

  const title = (
    <div className="details-title">
      <div className="multi-head-row">
        <strong>{paths.length.toLocaleString()} items selected</strong>
        {multi && multi.foldersFromCache > 0 && (
          <span className="pill multi-cache-pill" title="Folder totals loaded instantaneously from cache and drive index">
            Cached
          </span>
        )}
        {!hasArchive && multi && (
          <button
            className="link-button"
            disabled={refreshing}
            onClick={() => {
              setForceLive(true);
              setNonce((n) => n + 1);
            }}
          >
            {refreshing ? "Refreshing…" : "Refresh"}
          </button>
        )}
      </div>
    </div>
  );

  if (!hasArchive) {
    if (!multi) {
      return (
        <div className="multi-summary">
          {title}
          <div className="loading-bar" />
          <p className="muted">Analyzing selection…</p>
        </div>
      );
    }
    const maxCat = Math.max(1, ...multi.categories.map((c) => c.bytes));
    const maxExt = Math.max(1, ...multi.byType.map((t) => t.bytes));
    const unmeasuredFolders = multi.folderCount - multi.foldersMeasured;
    const directLabel = [
      multi.fileCount ? `${formatCount(multi.fileCount)} file${multi.fileCount === 1 ? "" : "s"}` : "",
      multi.folderCount ? `${formatCount(multi.folderCount)} folder${multi.folderCount === 1 ? "" : "s"}` : "",
      multi.symlinkCount ? `${formatCount(multi.symlinkCount)} link${multi.symlinkCount === 1 ? "" : "s"}` : "",
    ]
      .filter(Boolean)
      .join(", ");
    const slackBytes = multi.totalSizeOnDisk > multi.totalBytes ? multi.totalSizeOnDisk - multi.totalBytes : 0;

    return (
      <div className="multi-summary">
        {title}
        <dl className="details-list">
          <Row label="Selected items" value={directLabel || formatCount(multi.totalItems)} />
          <Row
            label="Total size"
            value={`${formatSize(multi.totalBytes)} (${formatCount(multi.totalBytes)} bytes)${multi.complete ? "" : " · partial"}`}
          />
          {multi.totalSizeOnDisk !== multi.totalBytes && (
            <Row
              label="Size on disk"
              value={`${formatSize(multi.totalSizeOnDisk)}${slackBytes > 0 ? ` (+${formatSize(slackBytes)} slack)` : ""}`}
            />
          )}
          {multi.folderCount > 0 && multi.foldersMeasured > 0 && (
            <Row
              label="Nested contents"
              value={`${formatCount(multi.nestedFiles)} files, ${formatCount(multi.nestedFolders)} folders${multi.emptyFolders ? `, ${formatCount(multi.emptyFolders)} empty` : ""}`}
            />
          )}
          {multi.maxDepth > 0 && <Row label="Max depth" value={`${multi.maxDepth} level${multi.maxDepth === 1 ? "" : "s"}`} />}
          <Row
            label="Location"
            value={multi.commonParent ? maskAddresses(multi.commonParent) : `${formatCount(multi.uniqueParents)} folders`}
            mono
          />
          <Row label="Distinct types" value={multi.uniqueExtensions ? `${formatCount(multi.uniqueExtensions)} extensions` : undefined} />
          {paths.length > multi.totalItems && (
            <Row label="Coverage" value={`Includes the first ${formatCount(multi.totalItems)} selected items.`} />
          )}
        </dl>

        {unmeasuredFolders > 0 && (
          <div className="details-section">
            <button
              className="secondary"
              disabled={refreshing}
              onClick={() => {
                setForceLive(true);
                setNonce((n) => n + 1);
              }}
            >
              {refreshing ? "Measuring folders…" : `Measure ${unmeasuredFolders === 1 ? "1 uncached folder" : `${unmeasuredFolders} uncached folders`}`}
            </button>
          </div>
        )}

        {multi.fileCount > 0 && multi.minSize != null && multi.maxSize != null && (
          <div className="details-section">
            <strong>Size distribution</strong>
            <dl className="details-list">
              <Row label="Average file" value={multi.averageSize != null ? formatSize(multi.averageSize) : undefined} />
              <Row label="Median file" value={multi.medianSize != null ? formatSize(multi.medianSize) : undefined} />
              <Row label="Smallest file" value={formatSize(multi.minSize)} />
              <Row label="Largest file" value={formatSize(multi.maxSize)} />
              <Row label="Empty files" value={multi.zeroByteCount ? `${formatCount(multi.zeroByteCount)} (0 B)` : undefined} />
            </dl>
          </div>
        )}

        {(multi.newestModified || multi.oldestModified || multi.newestCreated || multi.oldestCreated) && (
          <div className="details-section">
            <strong>Timeline</strong>
            <dl className="details-list">
              <Row label="Newest change" value={multi.newestModified ? `${baseName(multi.newestModified.path)} · ${formatDate(multi.newestModified.value)}` : undefined} />
              <Row label="Oldest change" value={multi.oldestModified ? `${baseName(multi.oldestModified.path)} · ${formatDate(multi.oldestModified.value)}` : undefined} />
              <Row
                label="Created span"
                value={
                  multi.oldestCreated && multi.newestCreated
                    ? `${formatDate(multi.oldestCreated.value)} — ${formatDate(multi.newestCreated.value)}`
                    : undefined
                }
              />
            </dl>
          </div>
        )}

        {growing.length > 0 && (
          <div className="details-section" data-live>
            <strong>Being written now ({growing.length})</strong>
            <dl className="details-list live-rows">
              <Row label="Total speed" value={`${formatSize(growing.reduce((n, l) => n + l.rate, 0))}/s`} />
            </dl>
            {growing.map((l) => (
              <LiveRows key={l.path} file={l} name={baseName(l.path)} />
            ))}
          </div>
        )}

        {multi.categories.length > 0 && (
          <div className="details-section">
            <strong>Space by category</strong>
            {multi.categories.map((c) => (
              <div key={c.category} className="type-row" title={`${formatCount(c.count)} items · ${formatSize(c.bytes)}`}>
                <span className="type-name">{c.category}</span>
                <div className="meter">
                  <div className="meter-fill" style={{ width: `${(c.bytes / maxCat) * 100}%` }} />
                </div>
                <span className="type-size">{formatSize(c.bytes)}</span>
              </div>
            ))}
          </div>
        )}

        {multi.byType.length > 0 && (
          <div className="details-section">
            <strong>Space by type</strong>
            {multi.byType.map((t) => (
              <div key={t.extension} className="type-row" title={`${formatCount(t.count)} files`}>
                <span className="type-name">{t.extension === "(none)" ? t.extension : `.${t.extension}`}</span>
                <div className="meter">
                  <div className="meter-fill" style={{ width: `${(t.bytes / maxExt) * 100}%` }} />
                </div>
                <span className="type-size">{formatSize(t.bytes)}</span>
              </div>
            ))}
          </div>
        )}

        {(multi.hiddenCount > 0 || multi.readonlyCount > 0 || multi.attributes.length > 0) && (
          <div className="details-section">
            <strong>Attributes</strong>
            <dl className="details-list">
              <Row label="Hidden" value={multi.hiddenCount ? `${formatCount(multi.hiddenCount)} of ${formatCount(multi.totalItems)}` : undefined} />
              <Row label="Read-only" value={multi.readonlyCount ? `${formatCount(multi.readonlyCount)} of ${formatCount(multi.totalItems)}` : undefined} />
              {multi.attributes.slice(0, 6).map((a) => (
                <Row key={a.name} label={a.name} value={`${formatCount(a.count)} item${a.count === 1 ? "" : "s"}`} />
              ))}
            </dl>
          </div>
        )}

        {multi.largest.length > 0 && (
          <div className="details-section">
            <strong>Largest in selection</strong>
            {multi.largest.slice(0, 6).map((f) => (
              <div key={f.path} className="type-row" title={f.path}>
                <FileIcon kind={kindOf(f.path, false)} size={14} />
                <span className="grow file-name">{baseName(f.path)}</span>
                <span className="type-size">{formatSize(f.value)}</span>
              </div>
            ))}
          </div>
        )}
      </div>
    );
  }

  // Fallback for selections inside archives.
  if (!archiveItems) return <>{title}<p className="muted">Adding up…</p></>;
  const dirs = archiveItems.filter((d) => d.kind === "folder");
  const files = archiveItems.filter((d) => d.kind !== "folder");
  const liveSize = (d: Details) => growing.find((l) => l.path === d.path)?.size ?? d.size;
  const fileBytes = files.reduce((n, d) => n + liveSize(d), 0);
  const parents = new Set(archiveItems.map((d) => d.parent));

  return (
    <div className="multi-summary">
      {title}
      <dl className="details-list">
        <Row label="Contains" value={[files.length && `${formatCount(files.length)} files`, dirs.length && `${formatCount(dirs.length)} folders`].filter(Boolean).join(" and ")} />
        <Row label="Size" value={files.length ? `${formatSize(fileBytes)}${dirs.length ? " in the files" : ""}` : undefined} />
        <Row label="Location" value={parents.size === 1 ? maskAddresses([...parents][0] ?? "") : `${parents.size} folders`} mono />
      </dl>
    </div>
  );
}

/** True when an error means the inspected item no longer exists on disk or inside the archive/remote store. */
function looksLikeRemovedError(msg: string): boolean {
  return /\b(not found|no such file|cannot find|does not exist|enoent|os error 2\b|os error 3\b|path does not exist)\b/i.test(msg);
}

const MAX_DETAILS_CACHE = 96;
const FRESH_STATS_MS = 30_000;
const detailsMemo = new Map<string, { version: number; data: Details }>();
const statsMemo = new Map<string, { version: number; at: number; data: FolderStats }>();
const progressMemo = new Map<string, { version: number; at: number; data: FolderStats }>();

export function clearDetailsStatsMemos(): void {
  detailsMemo.clear();
  statsMemo.clear();
  progressMemo.clear();
}

export function seedCachedFolderStats(path: string, stats: FolderStats, version = 0): void {
  const k = dirKey(path);
  if (!k) return;
  if (stats.complete) {
    memoPut(statsMemo, k, { version, at: Date.now(), data: stats });
    progressMemo.delete(k);
  } else if (stats.totalBytes > 0 || stats.files > 0) {
    const prev = progressMemo.get(k)?.data;
    memoPut(progressMemo, k, { version, at: Date.now(), data: mergeFolderProgressStats(prev, stats) });
  }
}

export function seedCachedFolderStatsBatch(items: readonly { path: string; stats: FolderStats }[]): void {
  for (const item of items) {
    seedCachedFolderStats(item.path, item.stats);
  }
}

export function peekFolderStatsSnapshot(path: string): FolderStats | null {
  const k = dirKey(path);
  if (!k) return null;
  return statsMemo.get(k)?.data ?? progressMemo.get(k)?.data ?? null;
}

/** Never let an incomplete/cancelled folder read overwrite a cached 100GB result or higher progress back down to 0. */
export function reconcileFolderStatsResult(prev: FolderStats | null | undefined, incoming: FolderStats): FolderStats {
  if (incoming.complete) return incoming;
  if (prev && (prev.complete || prev.totalBytes >= incoming.totalBytes)) return prev;
  return incoming;
}

function memoPut<V>(map: Map<string, V>, key: string, val: V): void {
  map.delete(key);
  map.set(key, val);
  if (map.size > MAX_DETAILS_CACHE) {
    const oldest = map.keys().next().value;
    if (oldest !== undefined) map.delete(oldest);
  }
}

/** Synthesize instant frame-0 Details from the in-memory JS listing cache before IPC completes. */
function seedDetailsFromListing(
  target: string,
  locKind: string,
  locPath: string,
  showHidden: boolean,
  drives: Drive[],
): Details | null {
  if (isArchiveLoc(target)) return null;
  const targetKey = dirKey(target);
  const volume = matchDriveVolume(target, drives);
  if (locKind === "folder" && dirKey(locPath) === targetKey) {
    const currentListing = peekInstantListing(target, showHidden);
    const parent = parentPath(target);
    return {
      name: baseName(target) || target,
      path: target,
      parent,
      kind: "folder",
      size: 0,
      sizeOnDisk: null,
      created: null,
      modified: null,
      accessed: null,
      readonly: false,
      hidden: false,
      extension: null,
      mime: null,
      symlinkTarget: null,
      unix: null,
      attributes: [],
      image: null,
      itemCount: currentListing ? currentListing.entries.length : null,
      volume,
      media: [],
    };
  }
  const parent = parentPath(target);
  if (!parent) return null;
  const listing = peekInstantListing(parent, showHidden);
  if (!listing) return null;
  const want = baseName(target);
  const entry = listing.entries.find((e) => e.name === want);
  if (!entry) return null;
  const dot = entry.isDir ? -1 : entry.name.lastIndexOf(".");
  const ext = dot > 0 && dot + 1 < entry.name.length ? entry.name.slice(dot + 1).toLowerCase() : null;
  return {
    name: entry.name,
    path: target,
    parent,
    kind: entry.isSymlink ? "symlink" : entry.isDir ? "folder" : "file",
    size: entry.size,
    sizeOnDisk: null,
    created: entry.created ?? null,
    modified: entry.modified ?? null,
    accessed: null,
    readonly: false,
    hidden: entry.isHidden,
    extension: ext,
    mime: null,
    symlinkTarget: null,
    unix: null,
    attributes: [],
    image: null,
    itemCount: entry.isDir ? peekInstantListing(target, showHidden)?.entries.length ?? null : null,
    volume,
    media: [],
  };
}

export function mergeFolderProgressStats(prev: FolderStats | null | undefined, next: FolderStats): FolderStats {
  if (!prev) return next;
  return {
    ...next,
    totalBytes: next.complete ? next.totalBytes : Math.max(prev.totalBytes, next.totalBytes),
    files: next.complete ? next.files : Math.max(prev.files, next.files),
    folders: next.complete ? next.folders : Math.max(prev.folders, next.folders),
    byType: next.byType.length > 0 ? next.byType : prev.byType,
    largest: next.largest.length > 0 ? next.largest : prev.largest,
    newest: next.newest ?? prev.newest,
    oldest: next.oldest ?? prev.oldest,
  };
}

export function formatReadingFolderPill(s: FolderStats | null | undefined): string {
  if (!s) return "Still reading folder…";
  const hasProgress = s.files > 0 || s.folders > 0 || s.totalBytes > 0;
  if (!hasProgress) return "Still reading folder…";
  const parts: string[] = [];
  if (s.totalBytes > 0) parts.push(formatSize(s.totalBytes));
  if (s.files > 0) parts.push(`${formatCount(s.files)} ${s.files === 1 ? "file" : "files"}`);
  if (s.folders > 0) parts.push(`${formatCount(s.folders)} ${s.folders === 1 ? "folder" : "folders"}`);
  return `Still reading folder… ${parts.join(", ")}`;
}

export function DetailsPane({ paths, embedded }: { paths?: string[]; embedded?: boolean } = {}) {
  const liveSelection = useStore((s) => s.selection);
  const selection = paths ?? liveSelection;
  const location = useStore((s) => (paths ? "" : (s.tabs.find((t) => t.id === s.activeTab)?.location ?? "")));
  const loc = parseLocation(location);
  // One selected item, or the folder being viewed when nothing is selected.
  const target = selection.length === 1 ? selection[0] : selection.length === 0 && loc.kind === "folder" ? loc.path : null;
  const targetKey = target ? dirKey(target) : "";
  const parentKey = target ? dirKey(parentPath(target) ?? "") : "";

  // Refetch silently when the item's folder (or the folder itself) changes on disk.
  const selfVersion = useStore((s) => (targetKey ? s.dirVersion[targetKey] ?? 0 : 0));
  const parentVersion = useStore((s) => (parentKey ? s.dirVersion[parentKey] ?? 0 : 0));
  const version = selfVersion + parentVersion;
  const settings = useStore((st) => st.settings);
  const showHidden = settings?.general.showHidden ?? false;
  const devices = useStore((s) => s.devices);
  const drives = useStore((s) => s.drives);
  const connectionState = useStore((s) => s.connectionState);
  const os = useStore((s) => s.info?.os);
  const mediaTools = useStore((s) => s.info?.mediaTools);
  const devicesLoaded = useStore((s) => s.devicesLoaded);
  const drivesLoaded = useStore((s) => s.drivesLoaded);

  const initialCachedDetails = targetKey ? detailsMemo.get(targetKey) : undefined;
  const initialCachedStats = targetKey ? statsMemo.get(targetKey) : undefined;
  const initialSeed =
    target && !initialCachedDetails
      ? seedDetailsFromListing(target, loc.kind, loc.kind === "folder" ? loc.path : "", showHidden, drives)
      : null;

  const [detailsState, setDetailsState] = useState<{ key: string; data: Details | null }>(() => ({
    key: targetKey,
    data: initialCachedDetails?.data ?? initialSeed,
  }));
  const [detailsError, setDetailsError] = useState<string | null>(null);
  const [missingTarget, setMissingTarget] = useState<string | null>(null);
  const [retryTick, setRetryTick] = useState(0);
  const [manualNonce, setManualNonce] = useState(0);
  const [manualRefreshing, setManualRefreshing] = useState(false);
  const seenManualNonce = useRef(0);
  const prevTargetAt = useRef(0);
  const lastTargetKey = useRef(targetKey);
  const statsInFlightFor = useRef("");
  const [statsState, setStatsState] = useState<{ key: string; data: FolderStats | "loading" | null }>(() => ({
    key: targetKey,
    data: initialCachedStats?.data ?? null,
  }));
  const stats =
    statsState.key === targetKey
      ? statsState.data
      : targetKey
        ? (statsMemo.get(targetKey)?.data ?? null)
        : null;
  const statsRef = useRef<FolderStats | "loading" | null>(stats);
  statsRef.current = stats;
  const [liveProgress, setLiveProgress] = useState<{ path: string; stats: FolderStats } | null>(null);
  const details =
    detailsState.key === targetKey && detailsState.data
      ? detailsState.data
      : targetKey
        ? (detailsMemo.get(targetKey)?.data ??
          (target ? seedDetailsFromListing(target, loc.kind, loc.kind === "folder" ? loc.path : "", showHidden, drives) : null))
        : null;
  const [hash, setHash] = useState<string | "loading" | null>(null);
  const [peekMode, setPeekMode] = useState<"peek" | "thumb">(() => {
    try {
      return localStorage.getItem("fast.inspectorMode") === "thumb" ? "thumb" : "peek";
    } catch {
      return "peek";
    }
  });
  const togglePeekMode = (next: "peek" | "thumb") => {
    setPeekMode(next);
    try {
      localStorage.setItem("fast.inspectorMode", next);
    } catch {
      /* ignore */
    }
  };
  const deviceSnap = { devices, drives, os, devicesLoaded, drivesLoaded };
  const targetDisconnected = disconnectedDeviceForPath(target, deviceSnap);
  const multiSummaryBanner = useMemo(() => {
    if (selection.length <= 1) return null;
    const seenParents = new Set<string>();
    let prevPrefix = "";
    for (let i = 0; i < selection.length; i++) {
      const p = selection[i];
      if (prevPrefix && p.startsWith(prevPrefix)) {
        const tail = p.slice(prevPrefix.length);
        if (!tail.includes("/") && !tail.includes("\\")) continue;
      }
      const par = parentPath(p) ?? p;
      prevPrefix = par.endsWith("/") || par.endsWith("\\") ? par : `${par}${p.includes("\\") ? "\\" : "/"}`;
      if (seenParents.has(par)) continue;
      seenParents.add(par);
      const d = disconnectedDeviceForPath(p, deviceSnap);
      if (d) return disconnectedBannerCopy(d);
    }
    return null;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selection, devices, drives, os, devicesLoaded, drivesLoaded]);

  // A different item: seed synchronously from memory cache/listing/progress without flashing empty or restarting from 0.
  useEffect(() => {
    statsInFlightFor.current = "";
    const memoD = targetKey ? detailsMemo.get(targetKey) : undefined;
    const memoS = targetKey ? statsMemo.get(targetKey) : undefined;
    const progS = targetKey ? progressMemo.get(targetKey) : undefined;
    const seed =
      target && !memoD
        ? seedDetailsFromListing(target, loc.kind, loc.kind === "folder" ? loc.path : "", showHidden, drives)
        : null;
    setDetailsState({ key: targetKey, data: memoD?.data ?? seed });
    setDetailsError(null);
    setMissingTarget(null);
    setStatsState({ key: targetKey, data: memoS?.data ?? null });
    setLiveProgress(memoS ? null : progS && target ? { path: target, stats: progS.data } : null);
    setHash(null);
    setManualNonce(0);
    seenManualNonce.current = 0;
    setManualRefreshing(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target]);

  // With folder sizes switched on (the performance presets do that), a folder's size and contents are measured in
  // parallel right away; with it off, the button below still measures on request.
  const autoSizes = !!settings && adv<boolean>(settings, "files.folderSizes");
  const autoKind = details?.kind;
  const autoPath = details?.path;
  const statsLoading = stats === "loading" || manualRefreshing;
  useEffect(() => {
    let alive = true;
    const unlistenProg = statsLoading && target && targetKey
      ? on("folder-stats-progress", (p) => {
          if (!alive) return;
          const k = dirKey(p.path);
          const merged = mergeFolderProgressStats(progressMemo.get(k)?.data, p.stats);
          if (merged.totalBytes > 0 || merged.files > 0) {
            memoPut(progressMemo, k, { version: selfVersion, at: Date.now(), data: merged });
          }
          if (k === targetKey) {
            setLiveProgress((prev) => ({
              path: p.path,
              stats: prev && dirKey(prev.path) === targetKey ? mergeFolderProgressStats(prev.stats, p.stats) : merged,
            }));
          }
        })
      : null;
    const unlistenUpd = on("folder-stats-updated", (p) => {
      if (!alive || !p.stats.complete) return;
      const k = dirKey(p.path);
      memoPut(statsMemo, k, { version: k === targetKey ? selfVersion : (statsMemo.get(k)?.version ?? 0), at: Date.now(), data: p.stats });
      progressMemo.delete(k);
      if (k === targetKey) {
        setStatsState({ key: targetKey, data: p.stats });
        setLiveProgress(null);
      }
    });
    if (!statsLoading || !target || !targetKey) {
      setLiveProgress(null);
    }
    return () => {
      alive = false;
      void unlistenProg?.then((off) => off());
      void unlistenUpd.then((off) => off());
    };
  }, [statsLoading, target, targetKey]); // eslint-disable-line react-hooks/exhaustive-deps

  // Handle enabling "Show folder sizes" or network/remote policy changes while viewing an unmeasured folder.
  // NOTE: Do NOT include `stats` in deps (setting `statsState` to `"loading"` would immediately abort our own listener!).
  useEffect(() => {
    if (!target || autoPath !== target || autoKind !== "folder") return;
    if (!shouldAutoMeasurePath(target, drives, settings, connectionState, details?.volume?.media)) return;
    if (statsRef.current !== null || statsMemo.has(targetKey) || statsInFlightFor.current === targetKey) return;
    let alive = true;
    statsInFlightFor.current = targetKey;
    const seedProg = progressMemo.get(targetKey)?.data;
    if (seedProg) setLiveProgress({ path: target, stats: seedProg });
    setStatsState({ key: targetKey, data: "loading" });
    let offEarly: (() => void) | undefined;
    void on("folder-stats-progress", (p) => {
      if (!alive || dirKey(p.path) !== targetKey) return;
      const merged = mergeFolderProgressStats(progressMemo.get(targetKey)?.data, p.stats);
      if (merged.totalBytes > 0 || merged.files > 0) {
        memoPut(progressMemo, targetKey, { version: selfVersion, at: Date.now(), data: merged });
      }
      setLiveProgress({ path: p.path, stats: merged });
    })
      .then((off) => {
        if (!alive) {
          off();
          return Promise.reject(new Error("unmounted"));
        }
        offEarly = off;
        return api.folderStats(target, true);
      })
      .then((r) => {
        if (!alive) return;
        const prevSnap = statsMemo.get(targetKey)?.data ?? progressMemo.get(targetKey)?.data ?? null;
        const nextStats = reconcileFolderStatsResult(prevSnap, r);
        if (nextStats.complete) {
          memoPut(statsMemo, targetKey, { version: selfVersion, at: Date.now(), data: nextStats });
          progressMemo.delete(targetKey);
        } else if (nextStats.totalBytes > 0) {
          memoPut(progressMemo, targetKey, { version: selfVersion, at: Date.now(), data: nextStats });
        }
        setStatsState({ key: targetKey, data: nextStats.complete ? nextStats : (prevSnap ? nextStats : null) });
      })
      .catch(() => {
        if (!alive) return;
        const keep = statsMemo.get(targetKey)?.data ?? null;
        setStatsState({ key: targetKey, data: keep });
      })
      .finally(() => {
        offEarly?.();
        if (statsInFlightFor.current === targetKey) statsInFlightFor.current = "";
      });
    return () => {
      alive = false;
      offEarly?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoSizes, target, targetKey, autoPath, autoKind, selfVersion, drives, settings, connectionState, details?.volume?.media]);
  const liveOn = !!settings && adv<boolean>(settings, "live.enabled") && adv<boolean>(settings, "live.details");
  const growing = useGrowing(target ? [target] : [], liveOn);
  const live = growing[0];
  const blockHash = !!settings && adv<boolean>(settings, "live.blockHash") && !!target && (!!live || isLiveAt(target));
  const isFolderTarget = liveOn && autoKind === "folder" && !!target && autoPath === target && !isRemote(target) && !isArchiveLoc(target);
  useEffect(() => {
    setInspectedFolder(isFolderTarget ? target : null);
    return () => setInspectedFolder(null);
  }, [isFolderTarget, target]);
  const folderKey = useLive((st) => (isFolderTarget && target ? folderLiveKey(st.files, target) : ""));
  const folderActivity = useMemo(
    () => (folderKey && target ? folderLiveSummary(useLive.getState().files, target, Date.now()) : null),
    [folderKey, target],
  );
  const paceMs = useLive((st) => st.meta.paceMs);
  const budgetLabel = useLive((st) => st.meta.budgetLabel);

  useEffect(() => {
    if (!target) return;
    const now = Date.now();
    const switchedTarget = lastTargetKey.current !== targetKey;
    const sincePrevSwitch = now - prevTargetAt.current;
    if (switchedTarget) {
      lastTargetKey.current = targetKey;
      prevTargetAt.current = now;
    }

    if (targetDisconnected) {
      setDetailsError(attributeDeviceError("The device is disconnected.", [target], deviceSnap, "read details"));
      setManualRefreshing(false);
      return;
    }
    let alive = true;
    const isManual = manualNonce > seenManualNonce.current;
    seenManualNonce.current = manualNonce;
    setDetailsError(null);
    if (isManual) setManualRefreshing(true);

    const memoD = detailsMemo.get(targetKey);
    const memoS = statsMemo.get(targetKey);
    const progS = progressMemo.get(targetKey);
    const seed = !memoD
      ? seedDetailsFromListing(target, loc.kind, loc.kind === "folder" ? loc.path : "", showHidden, drives)
      : null;
    const knownKind = memoD?.data.kind ?? seed?.kind ?? null;
    const statsFreshEnough =
      !isManual &&
      !!memoS &&
      ((memoS.version === selfVersion && now - memoS.at < FRESH_STATS_MS) || now - memoS.at < 5_000);

    // Zero wait on folder switches, manual refresh, or single clicks; only micro-debounce rapid keyboard bursts.
    const isBurst = !isManual && switchedTarget && selection.length > 0 && sincePrevSwitch < 90;
    const delay = isBurst ? 20 : 0;

    const launchStats = (folderPath: string) => {
      if (!isManual && (statsFreshEnough || statsInFlightFor.current === targetKey)) return;
      statsInFlightFor.current = targetKey;
      if (!memoS) {
        if (progS) setLiveProgress({ path: folderPath, stats: progS.data });
        setStatsState({ key: targetKey, data: "loading" });
      }
      let offEarly: (() => void) | undefined;
      void on("folder-stats-progress", (p) => {
        if (!alive || dirKey(p.path) !== targetKey) return;
        const merged = mergeFolderProgressStats(progressMemo.get(targetKey)?.data, p.stats);
        if (merged.totalBytes > 0 || merged.files > 0) {
          memoPut(progressMemo, targetKey, { version: selfVersion, at: Date.now(), data: merged });
        }
        setLiveProgress({ path: p.path, stats: merged });
      })
        .then((off) => {
          if (!alive) {
            off();
            return Promise.reject(new Error("unmounted"));
          }
          offEarly = off;
          return api.folderStats(folderPath, !isManual && autoSizes, isManual);
        })
        .then((r) => {
          if (!alive) return;
          const prevSnap = statsMemo.get(targetKey)?.data ?? progressMemo.get(targetKey)?.data ?? null;
          const nextStats = reconcileFolderStatsResult(prevSnap, r);
          if (nextStats.complete) {
            memoPut(statsMemo, targetKey, { version: selfVersion, at: Date.now(), data: nextStats });
            progressMemo.delete(targetKey);
          } else if (nextStats.totalBytes > 0) {
            memoPut(progressMemo, targetKey, { version: selfVersion, at: Date.now(), data: nextStats });
          }
          if (nextStats.complete || !memoS) {
            setStatsState({ key: targetKey, data: nextStats.complete || prevSnap ? nextStats : null });
          }
          if (isManual) setManualRefreshing(false);
        })
        .catch(() => {
          if (!alive) return;
          if (!memoS && !progS) setStatsState({ key: targetKey, data: null });
          if (isManual) setManualRefreshing(false);
        })
        .finally(() => {
          offEarly?.();
          if (statsInFlightFor.current === targetKey) statsInFlightFor.current = "";
        });
    };

    const canAutoKnown = shouldAutoMeasurePath(target, drives, settings, connectionState, (memoD?.data ?? seed)?.volume?.media);

    const t = setTimeout(() => {
      let statsStartedInParallel = false;
      if (
        knownKind === "folder" &&
        !isArchiveLoc(target) &&
        (isManual || canAutoKnown || !!memoS)
      ) {
        statsStartedInParallel = true;
        launchStats(target);
      }

      api
        .getDetails(target)
        .then((d) => {
          if (!alive) return;
          memoPut(detailsMemo, targetKey, { version, data: d });
          setDetailsState({ key: targetKey, data: d });
          setDetailsError(null);
          setMissingTarget(null);
          const canAutoResolved = shouldAutoMeasurePath(d.path, drives, settings, connectionState, d.volume?.media);
          if (
            !statsStartedInParallel &&
            d.kind === "folder" &&
            !isArchiveLoc(d.path) &&
            (isManual || canAutoResolved || !!memoS)
          ) {
            launchStats(d.path);
          } else if (!statsStartedInParallel && isManual) {
            setManualRefreshing(false);
          }
        })
        .catch((e) => {
          if (!alive) return;
          const msg = String(e);
          if (looksLikeRemovedError(msg)) {
            detailsMemo.delete(targetKey);
            statsMemo.delete(targetKey);
            setDetailsState({ key: targetKey, data: null });
            setStatsState({ key: targetKey, data: null });
            setHash(null);
            setDetailsError(null);
            setMissingTarget(target);
            setManualRefreshing(false);
            if (selection.length === 1 && dirKey(selection[0]) === dirKey(target)) {
              useStore.getState().pruneSelection([target]);
            }
            return;
          }
          if (looksLikeDisconnectErrorText(msg)) useStore.getState().refreshDrives();
          setDetailsError(attributeDeviceError(msg, [target], deviceSnap, "read details"));
          setManualRefreshing(false);
        });
    }, delay);
    return () => {
      alive = false;
      clearTimeout(t);
      if (statsInFlightFor.current === targetKey) statsInFlightFor.current = "";
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target, version, manualNonce, retryTick, targetDisconnected?.root]);

  const liveMatches = !!(liveProgress && targetKey && dirKey(liveProgress.path) === targetKey);
  const lastKnownStats = targetKey ? statsMemo.get(targetKey)?.data ?? null : null;
  const seededPartial = useMemo(
    () => (stats === "loading" && target && !liveMatches && !lastKnownStats ? seedFolderStatsFromListing(target, showHidden) : null),
    [stats, target, liveMatches, lastKnownStats, showHidden],
  );
  // Never replace populated stats with empty/partial data during a background refresh, preventing scroll resets and flashes.
  const displayStats = liveMatches
    ? liveProgress!.stats
    : stats && stats !== "loading"
      ? stats
      : lastKnownStats ?? seededPartial;
  const stillReading = statsLoading;

  if (selection.length > 1) {
    return (
      <aside className="details-pane" data-embedded={embedded || undefined}>
        {multiSummaryBanner && (
          <div className="analysis-banner device-disconnected-banner" role="alert">
            <Icon name="warning" size={14} />
            <div className="dir-loading-copy">
              <strong>{multiSummaryBanner.title}</strong>
              <span>{multiSummaryBanner.detail}</span>
            </div>
          </div>
        )}
        <MultiSummary paths={selection} />
      </aside>
    );
  }
  if (!target || missingTarget === target || !details || dirKey(details.path) !== targetKey) {
    const disBanner = targetDisconnected ? disconnectedBannerCopy(targetDisconnected) : null;
    return (
      <aside className="details-pane" data-embedded={embedded || undefined}>
        {disBanner && (
          <div className="analysis-banner device-disconnected-banner" role="alert">
            <Icon name="warning" size={14} />
            <div className="dir-loading-copy">
              <strong>{disBanner.title}</strong>
              <span>{disBanner.detail}</span>
            </div>
          </div>
        )}
        {!target || missingTarget === target ? (
          <p className="muted">Select a file or folder to see its details.</p>
        ) : detailsError ? (
          <div className="details-title">
            <strong>{baseName(target) || target}</strong>
            <span className="muted">{detailsError}</span>
            <button className="secondary" onClick={() => setRetryTick((n) => n + 1)}>Retry</button>
          </div>
        ) : (
          <div className="details-title">
            <strong>{baseName(target) || target}</strong>
            <span className="muted">Loading details…</span>
          </div>
        )}
      </aside>
    );
  }

  const d = details;
  const isDir = d.kind === "folder";
  const calcStats = () => {
    const prevSnap = statsMemo.get(targetKey)?.data ?? progressMemo.get(targetKey)?.data ?? null;
    if (!prevSnap) setStatsState({ key: targetKey, data: "loading" });
    api
      .folderStats(d.path)
      .then((r) => {
        const nextStats = reconcileFolderStatsResult(prevSnap, r);
        if (nextStats.complete) {
          memoPut(statsMemo, targetKey, { version: selfVersion, at: Date.now(), data: nextStats });
          progressMemo.delete(targetKey);
        } else if (nextStats.totalBytes > 0) {
          memoPut(progressMemo, targetKey, { version: selfVersion, at: Date.now(), data: nextStats });
        }
        setStatsState({ key: targetKey, data: nextStats });
      })
      .catch(() => {
        if (!prevSnap) setStatsState({ key: targetKey, data: null });
      });
  };
  const calcHash = () => {
    setHash("loading");
    api.hashFile(d.path).then(setHash).catch(() => setHash(null));
  };
  const max = displayStats ? Math.max(1, ...displayStats.byType.map((t) => t.bytes)) : 1;

  return (
    <aside className="details-pane" data-embedded={embedded || undefined}>
      {targetDisconnected && (
        <div className="analysis-banner device-disconnected-banner" role="alert">
          <Icon name="warning" size={14} />
          <div className="dir-loading-copy">
            <strong>{disconnectedBannerCopy(targetDisconnected).title}</strong>
            <span>{disconnectedBannerCopy(targetDisconnected).detail}</span>
          </div>
        </div>
      )}
      <div className="inspector-head">
        <span className="inspector-title muted">Inspector</span>
        <div className="inspector-tabs" role="tablist" aria-label="Inspector view">
          <button type="button" role="tab" aria-selected={peekMode === "peek"} data-on={peekMode === "peek" || undefined} onClick={() => togglePeekMode("peek")}>Peek</button>
          <button type="button" role="tab" aria-selected={peekMode === "thumb"} data-on={peekMode === "thumb" || undefined} onClick={() => togglePeekMode("thumb")}>Icon</button>
        </div>
      </div>
      {peekMode === "peek" ? (
        <InspectorPeek path={d.path} name={d.name} isDir={isDir} size={d.size} modified={d.modified} />
      ) : (
        <div className="details-preview">
          <Thumb path={d.path} name={d.name} isDir={isDir} modified={d.modified} size={160} iconSize={72} view="pane" />
        </div>
      )}
      <div className="details-title">
        <div className="multi-head-row">
          <strong>{d.name}</strong>
          <button
            className="link-button"
            disabled={manualRefreshing}
            onClick={() => setManualNonce((n) => n + 1)}
          >
            {manualRefreshing ? "Refreshing…" : "Refresh"}
          </button>
        </div>
        <span className="muted">{isDir ? "File folder" : typeLabel(d.name, false)}</span>
      </div>

      <dl className="details-list">
        <Row label="Location" value={d.parent ? maskAddresses(d.parent) : d.parent} mono />
        {!isDir && <Row label="Size" value={`${formatSize(live?.size ?? d.size)} (${formatCount(live?.size ?? d.size)} bytes)`} />}
        {!isDir && d.sizeOnDisk != null && <Row label="Size on disk" value={formatSize(d.sizeOnDisk)} />}
        {isDir && <Row label="Contains" value={d.itemCount != null ? `${formatCount(d.itemCount)} ${d.itemCount === 1 ? "item" : "items"}` : null} />}
        <Row label="Modified" value={formatDate(live?.modified ?? d.modified)} />
        <Row label="Created" value={formatDate(d.created)} />
        <Row label="Accessed" value={formatDate(d.accessed)} />
        <Row label="Content type" value={d.mime} />
        {showOpener(settings) && openerApplies(d.path) && <OpensWith path={d.path} isDir={isDir} />}
        <Row label="Dimensions" value={d.image ? `${d.image[0]} × ${d.image[1]} px` : null} />
        {d.media.map((f) => (
          <Row key={f.label} label={f.label} value={f.value} />
        ))}
        {!isDir &&
          !isRemote(d.path) &&
          !isArchiveLoc(d.path) &&
          VIDEO_EXTS.includes(d.extension?.toLowerCase() ?? "") && (
            <div className="details-row">
              <dt>Video tools</dt>
              <dd className="details-actions">
                {d.media.length > 0 && (
                  <button
                    className="secondary"
                    onClick={() => {
                      const text = d.media.map((f) => `${f.label}: ${f.value}`).join("\n");
                      void navigator.clipboard
                        .writeText(text)
                        .then(() => useStore.getState().showToast("Copied media info."))
                        .catch((e) => useStore.getState().showToast(String(e)));
                    }}
                  >
                    Copy media info
                  </button>
                )}
                {mediaTools?.ffmpeg && (
                  <button
                    className="secondary"
                    onClick={() => {
                      const pct = adv<number>(settings, "thumbs.videoPercent");
                      void api
                        .extractVideoFrame(d.path, pct)
                        .then((made) => {
                          useStore.setState({ pendingSelect: made, pendingSelectMore: [] });
                          useStore.getState().showToast(`Saved frame as ${baseName(made)}`);
                        })
                        .catch((e) => useStore.getState().showToast(String(e)));
                    }}
                  >
                    Save frame as PNG
                  </button>
                )}
                {!mediaTools?.preferred && os !== "android" && os !== "ios" && (
                  <button
                    className="secondary"
                    onClick={() => {
                      useStore.setState({ settingsSection: "Thumbnails", settingsQuery: "ffmpeg" });
                      useStore.getState().openSettings();
                    }}
                  >
                    Install metadata tools…
                  </button>
                )}
              </dd>
            </div>
          )}
        <Row label="Link target" value={d.symlinkTarget} mono />
        <Row label="Read-only" value={d.readonly ? "Yes" : null} />
        <Row label="Hidden" value={d.hidden ? "Yes" : null} />
        <Row label="Attributes" value={d.attributes.join(", ")} />
        {d.unix && (
          <>
            <Row label="Permissions" value={`${d.unix.mode} (${d.unix.octal})`} mono />
            <Row label="Owner / group" value={`${d.unix.uid} / ${d.unix.gid}`} />
            <Row label="Hard links" value={!isDir && d.unix.hardLinks > 1 ? d.unix.hardLinks : null} />
            <Row label="Inode" value={d.unix.inode} />
          </>
        )}
        {d.volume && (
          <>
            <Row label="Drive" value={`${d.volume.name} (${d.volume.fs.toUpperCase() || "unknown"})`} />
            <Row label="Free on drive" value={`${formatSize(d.volume.available)} of ${formatSize(d.volume.total)}`} />
          </>
        )}
      </dl>

      {live && (
        <div className="details-section" data-live>
          <strong>Being written now</strong>
          <LiveRows file={live} />
        </div>
      )}

      {isDir && liveOn && folderActivity && folderActivity.activeCount > 0 && (
        <div className="details-section" data-live>
          <strong>Folder activity now</strong>
          <dl className="details-list live-rows">
            <Row label="Files modifying" value={`${formatCount(folderActivity.activeCount)} (${paceMs} ms · ${budgetLabel})`} />
            <Row label="Write speed now" value={folderActivity.totalRate > 0 ? `${formatSize(folderActivity.totalRate)}/s` : "paused"} />
            <Row label="Peak write speed" value={folderActivity.totalPeak > 0 ? `${formatSize(folderActivity.totalPeak)}/s` : null} />
            <Row label="Written in burst" value={folderActivity.totalWritten > 0 ? `+${formatSize(folderActivity.totalWritten)}` : null} />
          </dl>
          <ul className="live-folder-files">
            {folderActivity.activeFiles.slice(0, 6).map((f) => {
              const written = Math.max(0, f.size - f.startSize);
              return (
                <li key={f.path} className="live-file-row" title={f.path}>
                  <span className="live-file-name">{baseName(f.path)}</span>
                  <span className="live-file-stat">
                    {f.rate > 0 ? `${formatSize(f.rate)}/s` : "paused"}
                    {written > 0 ? ` (+${formatSize(written)})` : ""}
                  </span>
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {!isDir && !isRemote(d.path) && !isArchiveLoc(d.path) && (
        <div className="details-section">
          {hash === null ? (
            <button className="secondary" disabled={blockHash} title={blockHash ? "The file is still being written. This works once it stops growing." : undefined} onClick={calcHash}>
              {blockHash ? "Compute SHA-256 (file still being written)" : "Compute SHA-256"}
            </button>
          ) : hash === "loading" ? (
            <span className="muted">Hashing…</span>
          ) : (
            <dl className="details-list">
              <Row label="SHA-256" value={hash} mono />
            </dl>
          )}
        </div>
      )}

      {isDir && !isArchiveLoc(d.path) && (
        <div className="details-section">
          {stats === null ? (
            <button className="secondary" onClick={calcStats}>
              Calculate folder size and contents
            </button>
          ) : (
            <>
              {stillReading && (
                <div className="measuring-status">
                  <div className="loading-bar" />
                  <div className="measuring-live-pill" role="status" aria-live="polite">
                    <span className="measuring-dot" aria-hidden />
                    <span>{formatReadingFolderPill(displayStats)}</span>
                  </div>
                </div>
              )}
              {displayStats && (
                <div className="details-stats-body">
                  <dl className="details-list">
                    <Row
                      label="Total size"
                      value={`${formatSize(displayStats.totalBytes)}${displayStats.complete ? "" : " (reading…)"}`}
                    />
                    <Row label="Files" value={formatCount(displayStats.files)} />
                    <Row label="Folders" value={formatCount(displayStats.folders)} />
                    <Row label="Empty folders" value={displayStats.emptyFolders ? formatCount(displayStats.emptyFolders) : null} />
                    <Row label="Deepest level" value={displayStats.maxDepth > 0 ? displayStats.maxDepth : null} />
                    <Row label="Newest file" value={displayStats.newest ? `${baseName(displayStats.newest.path)} · ${formatDate(displayStats.newest.value)}` : null} />
                    <Row label="Oldest file" value={displayStats.oldest ? `${baseName(displayStats.oldest.path)} · ${formatDate(displayStats.oldest.value)}` : null} />
                  </dl>
                  {displayStats.byType.length > 0 && <h4>Space by type</h4>}
                  {displayStats.byType.map((t) => (
                    <div key={t.extension} className="type-row" title={`${formatCount(t.count)} files`}>
                      <span className="type-name">.{t.extension}</span>
                      <div className="meter">
                        <div className="meter-fill" style={{ width: `${(t.bytes / max) * 100}%` }} />
                      </div>
                      <span className="type-size">{formatSize(t.bytes)}</span>
                    </div>
                  ))}
                  {displayStats.largest.length > 0 && <h4>Largest files</h4>}
                  {displayStats.largest.slice(0, 5).map((f) => (
                    <div key={f.path} className="type-row" title={f.path}>
                      <FileIcon kind={kindOf(f.path, false)} size={14} />
                      <span className="grow file-name">{baseName(f.path)}</span>
                      <span className="type-size">{formatSize(f.value)}</span>
                    </div>
                  ))}
                </div>
              )}
            </>
          )}
        </div>
      )}
    </aside>
  );
}
