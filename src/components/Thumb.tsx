// Thumbnail with viewport-center-first parallel loading and cross-navigation LRU caching.

import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { useStore } from "../store";
import { adv } from "../settings/advanced";
import { QUALITY, VIEW_SETTING, thumbKind, type ThumbView } from "../util/thumbKinds";
import { extensionOf, kindOf } from "../util/format";
import { SNIFFED_LOOKS } from "../util/fileTypes";
import { isAmbiguousName, useSniffedLook } from "../util/sniff";
import { isArchiveLoc, isRemote } from "../util/path";
import { isDevicePath, useThriftyBattery } from "../util/battery";
import { networkThumbs } from "../util/network";
import { FileIcon } from "./Icons";
import { askFill, cachedFill, looksFull, type Fill } from "../util/folderFill";
import {
  bumpThumbGeneration,
  currentThumbGeneration,
  dropThumbCache,
  enqueueThumbJob,
  getCachedThumbWithKey,
  hasThumbFailed,
  markThumbShowing,
  noteThumbFailure,
  priorityParallelism,
  rememberThumb,
  setThumbCacheSize,
  setThumbParallelism,
  setThumbPriority,
  thumbCacheKey,
  thumbDirDepth,
  thumbSettleScale,
  trimThumbCache,
} from "../util/thumbQueue";
import { setInstantListingCap } from "../util/instantListingCache";

export { dropThumbCache, priorityParallelism, setThumbCacheSize, setThumbParallelism, setThumbPriority, bumpThumbGeneration, trimThumbCache };

/** Errors that say "not now" rather than "never". */
const TRANSIENT = /disabled|not permitted|permission denied|timed out|temporar|busy|locked|os error (1|5|11|13|35)\b/i;
const RETRY_MS = 20_000;
const SETTLE_MS = 90;

/** Is this file on a network drive or share? */
function onNetwork(path: string, drives: { mount: string; media: string }[]): boolean {
  if (path.startsWith("\\\\")) return true;
  const p = path.toLowerCase();
  return drives.some((d) => d.media === "network" && p.startsWith(d.mount.toLowerCase().replace(/[\\/]+$/, "")));
}

let thumbTuningWired = false;
let prevTuningSettings: unknown;
let prevTuningBudget: unknown;

function applyThumbQueueTuning() {
  const s = useStore.getState();
  if (s.settings === prevTuningSettings && s.budget === prevTuningBudget) return;
  prevTuningSettings = s.settings;
  prevTuningBudget = s.budget;
  const settings = s.settings;
  const budget = s.budget;
  const enabled = budget?.thumbnails ?? false;
  const threads = budget?.thumbThreads ?? 1;
  const cacheMb = budget?.cacheMb ?? 256;
  const intensity = budget?.intensity ?? 50;
  const tier = budget?.tier ?? "balanced";
  const strong = tier === "full" || tier === "manual";
  const priority = Number(adv<string>(settings, "thumbs.priority")) || 3;
  const parallelOverride = adv<number>(settings, "thumbs.parallel");
  const thumbDepth = Math.max(0, Math.min(16, Math.round(adv<number>(settings, "thumbs.memoryDepth") ?? 1)));
  const fullRam = adv<boolean>(settings, "cache.everythingInMemory");
  const depthFactor = fullRam ? 8 : Math.max(1, Math.min(6, thumbDepth === 0 ? 1 : thumbDepth));
  const constrained = tier === "saver" || intensity <= 35;
  const tempMaxFolders = adv<number>(settings, "cache.tempMaxFolders");
  const listingCap = budget?.listingCacheDirs ?? 32;
  setInstantListingCap(
    listingCap === 0
      ? 0
      : fullRam
        ? Math.min(256, Math.max(listingCap, tempMaxFolders || listingCap))
        : Math.min(listingCap, tempMaxFolders || listingCap, 64),
  );
  setThumbPriority(priority);
  setThumbParallelism(parallelOverride || priorityParallelism(priority, threads, constrained));
  setThumbCacheSize(
    !enabled
      ? 0
      : intensity <= 15
        ? 64
        : intensity <= 35
          ? Math.min(250, 120 * depthFactor)
          : fullRam && cacheMb >= 2048
            ? Math.min(4_000, 1_000 * depthFactor)
            : Math.min(strong ? 1_600 : 600, 250 * depthFactor),
  );
}

function ensureThumbQueueTuning() {
  applyThumbQueueTuning();
  if (thumbTuningWired) return;
  thumbTuningWired = true;
  useStore.subscribe(applyThumbQueueTuning);
}

export function Thumb({
  path,
  name,
  isDir,
  modified,
  size,
  iconSize,
  view,
  rowIndex = 0,
  thumbDelayMs,
}: {
  path: string;
  name: string;
  isDir: boolean;
  modified: number | null;
  size: number;
  /** Size of the fallback type icon when there is no thumbnail. */
  iconSize?: number;
  /** Which view this is shown in; each view can be switched on or off in Settings > Thumbnails. */
  view: ThumbView;
  /** Virtualizer row index so tiles nearest the center of the viewport decode first. */
  rowIndex?: number;
  /** Scroll-velocity adaptive settle delay override. */
  thumbDelayMs?: number;
}) {
  const enabled = useStore((s) => s.budget?.thumbnails ?? false);
  const settings = useStore((s) => s.settings);
  const drives = useStore((s) => s.drives);
  const baseSettle = thumbDelayMs ?? adv<number>(settings, "perf.thumbDelayMs");
  const types = useStore((s) => s.info?.thumbnailTypes);
  const link = useStore((s) => s.link);
  const strong = useStore((s) => s.budget?.tier === "full" || s.budget?.tier === "manual");

  // Sync queue tuning & blob cache budget once at store level instead of inside every row.
  useEffect(() => {
    ensureThumbQueueTuning();
  }, []);

  const ext = extensionOf(name);
  const device = isDevicePath(path);
  const ambiguous = !isDir && isAmbiguousName(name);
  const look = useSniffedLook(path, modified, size, ambiguous && !isRemote(path) && !device && !isArchiveLoc(path));
  const kind = ambiguous ? (look?.endsWith(":video") ? "videos" : null) : thumbKind(ext);
  const always = strong && adv<boolean>(settings, "thumbs.highPerfAlways") && (view === "medium" || view === "large" || view === "xl");
  const wanted =
    !!kind && adv<boolean>(settings, `thumbs.${kind}`) && (always || adv<boolean>(settings, VIEW_SETTING[view])) && (device || networkThumbs(settings, link) || !onNetwork(path, drives));
  const thrifty = useThriftyBattery(device && adv<boolean>(settings, "thumbs.deviceSaveBattery"));
  const deviceOk = !device || (adv<boolean>(settings, "thumbs.onDevices") && !thrifty);
  const serverOk = !isRemote(path) || device || networkThumbs(settings, link);
  const supported = enabled && wanted && deviceOk && serverOk && !isDir && !isArchiveLoc(path) && !!types?.includes(ext);

  const px = Math.max(16, Math.min(512, Math.round(size * (QUALITY[adv<string>(settings, "thumbs.quality")] ?? 1))));
  const videoPercent = adv<number>(settings, "thumbs.videoPercent");
  const key = thumbCacheKey(path, modified, px, videoPercent);
  const [hit, setHit] = useState<{ key: string; url: string } | undefined>(() => getCachedThumbWithKey(path, modified, px, videoPercent));
  const url = hit?.url;
  const shownKey = hit?.key ?? key;
  const [again, setAgain] = useState(0);
  const prevPathRef = useRef(path);

  // While this tile shows a picture it cannot be evicted from cache (lock the actual matched bucket key).
  useEffect(() => {
    return markThumbShowing(shownKey, !!url);
  }, [shownKey, url]);

  useEffect(() => {
    const sameFile = prevPathRef.current === path;
    prevPathRef.current = path;
    if (!supported || hasThumbFailed(key)) {
      if (!sameFile || !supported) setHit(undefined);
      return;
    }
    const cached = getCachedThumbWithKey(path, modified, px, videoPercent);
    if (cached) {
      setHit((prev) => (prev && prev.key === cached.key && prev.url === cached.url ? prev : cached));
      return;
    }
    // Keep displaying the previous thumbnail while the updated file decodes a fresh frame, preventing blank flashes.
    if (!sameFile) setHit(undefined);
    let alive = true;
    let dequeue: (() => void) | undefined;
    let retry: ReturnType<typeof setTimeout> | undefined;
    let transientUrl: string | undefined;
    const gen = currentThumbGeneration();
    // Load visible thumbnails immediately when scroll is idle (thumbDelayMs === 0); apply settle delay while scrolling.
    const settleMs =
      thumbDelayMs !== undefined
        ? Math.round(thumbDelayMs * thumbSettleScale())
        : Math.round((baseSettle ?? SETTLE_MS) * thumbSettleScale());
    const timer = setTimeout(() => {
      dequeue = enqueueThumbJob({
        key,
        rowIndex,
        gen,
        run: async (jobGen) => {
          const cachedAgain = getCachedThumbWithKey(path, modified, px, videoPercent);
          if (cachedAgain) {
            if (alive) setHit(cachedAgain);
            return;
          }
          try {
            const bytes = await api.thumbnail(path, px, jobGen);
            const head = new Uint8Array(bytes, 0, Math.min(2, bytes.byteLength));
            const mime = head.length >= 2 && head[0] === 0xff && head[1] === 0xd8 ? "image/jpeg" : "image/png";
            const made = URL.createObjectURL(new Blob([bytes], { type: mime }));
            if (!alive) {
              URL.revokeObjectURL(made);
              return;
            }
            const st = useStore.getState();
            const activeFolder = st.tabs.find((t) => t.id === st.activeTab)?.location;
            const fullRamNow = adv<boolean>(st.settings, "cache.everythingInMemory");
            const depthNow = Math.max(0, Math.min(16, Math.round(adv<number>(st.settings, "thumbs.memoryDepth") ?? 1)));
            const depth = activeFolder ? thumbDirDepth(path, activeFolder) : 0;
            const shouldCache = fullRamNow || (depth !== null && depth <= depthNow);
            if (shouldCache) {
              rememberThumb(path, modified, px, videoPercent, made);
            } else {
              transientUrl = made;
            }
            setHit({ key, url: made });
          } catch (e) {
            const why = String(e);
            if (why.includes("stale-generation")) return;
            if (why.includes("drive-busy")) {
              if (alive) retry = setTimeout(() => setAgain((n) => n + 1), 5000);
            } else {
              noteThumbFailure(key);
              if (alive && TRANSIENT.test(why)) retry = setTimeout(() => setAgain((n) => n + 1), RETRY_MS + 500);
            }
          }
        },
      });
      },
      settleMs,
    );
    return () => {
      alive = false;
      clearTimeout(timer);
      clearTimeout(retry);
      dequeue?.();
      if (transientUrl) URL.revokeObjectURL(transientUrl);
    };
  }, [key, path, modified, px, videoPercent, supported, baseSettle, rowIndex, again]);

  if (supported && url) {
    return <img className="thumb" src={url} width={size} height={size} alt="" draggable={false} decoding="async" loading="lazy" />;
  }
  return <FolderOrFile path={path} name={name} isDir={isDir} size={iconSize ?? size} look={look} />;
}

/** The type icon; a folder shows papers when it has files in it (Settings > Advanced > Files and lists). */
function FolderOrFile({ path, name, isDir, size, look }: { path: string; name: string; isDir: boolean; size: number; look?: string }) {
  const mode = useStore((s) => adv<string>(s.settings, "files.folderFill"));
  const watch = isDir && mode !== "off" && !isRemote(path) && !isArchiveLoc(path) && !isDevicePath(path);
  const [fill, setFill] = useState<Fill | undefined>(() => (watch ? cachedFill(path) : undefined));
  useEffect(() => {
    if (!watch) return setFill(undefined);
    const hit = cachedFill(path);
    if (hit) return setFill(hit);
    setFill(undefined);
    return askFill(path, setFill);
  }, [path, watch]);
  const sniffed = look ? SNIFFED_LOOKS[look] : undefined;
  return <FileIcon kind={sniffed?.category ?? kindOf(name, isDir)} name={name} look={look} size={size} full={watch && looksFull(fill, mode)} />;
}
