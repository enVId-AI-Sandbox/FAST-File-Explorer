// Synchronous JS-side LRU listing cache for <5ms zero-IPC folder switching.
// Holds the active frontier (recently visited folders + parent + immediate subfolders
// pre-warmed by Rust), plus a compact boot listing snapshot for instant cold launch.

import type { FileEntry, Listing } from "../api";

const MAX_DEFAULT = 96;
let maxEntries = MAX_DEFAULT;

const BOOT_LISTING_KEY = "fast.boot.listing.v1";
const MAX_BOOT_ENTRIES = 350;

const cache = new Map<string, Listing>();
const entryMapCache = new WeakMap<readonly FileEntry[], Map<string, FileEntry>>();

function normInstantPath(path: string): string {
  return path.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase() || path;
}

export function instantDirKey(path: string, showHidden: boolean): string {
  return `${normInstantPath(path)}\x00${showHidden ? "1" : "0"}`;
}

export function setInstantListingCap(cap: number): void {
  maxEntries = Math.max(0, Math.min(2048, Math.round(cap)));
  trimInstantListingCache(maxEntries);
}

/** Synchronous pure O(1) lookup for zero-wait folder switching (<0.05ms, StrictMode-safe). */
export function peekInstantListing(path: string, showHidden: boolean): Listing | null {
  if (!path || maxEntries === 0) return null;
  return cache.get(instantDirKey(path, showHidden)) ?? null;
}

/** Lazily cached `name -> FileEntry` lookup map per cached Listing for zero-allocation drag metrics. */
export function peekInstantEntryMap(path: string, showHidden: boolean): Map<string, FileEntry> | null {
  const hit = peekInstantListing(path, showHidden);
  if (!hit) return null;
  let map = entryMapCache.get(hit.entries);
  if (!map) {
    map = new Map<string, FileEntry>();
    for (const e of hit.entries) map.set(e.name, e);
    entryMapCache.set(hit.entries, map);
  }
  return map;
}

export function putInstantListing(listing: Listing, showHidden: boolean): void {
  if (!listing?.path || maxEntries === 0) return;
  const k = instantDirKey(listing.path, showHidden);
  cache.delete(k);
  cache.set(k, listing);
  if (cache.size > maxEntries) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
}

export function putInstantListingsBatch(listings: Listing[], showHidden: boolean): void {
  for (const l of listings) {
    // Only fill frontier entries if not already hotter in cache to avoid churning order.
    const k = instantDirKey(l.path, showHidden);
    if (!cache.has(k)) {
      putInstantListing(l, showHidden);
    }
  }
}

export function patchInstantListing(path: string, transform: (listing: Listing) => Listing): boolean {
  const norm = normInstantPath(path);
  let changed = false;
  for (const suffix of ["\x000", "\x001"] as const) {
    const k = `${norm}${suffix}`;
    const existing = cache.get(k);
    if (!existing) continue;
    const updated = transform(existing);
    if (updated !== existing) {
      cache.set(k, updated);
      changed = true;
    }
  }
  try {
    const raw = localStorage.getItem(BOOT_LISTING_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as { showHidden?: boolean; listing?: Listing };
      if (parsed?.listing?.path && normInstantPath(parsed.listing.path) === norm) {
        const updated = transform(parsed.listing);
        if (updated !== parsed.listing) {
          localStorage.setItem(BOOT_LISTING_KEY, JSON.stringify({ ...parsed, listing: updated }));
          changed = true;
        }
      }
    }
  } catch {
    /* ignore storage quota / test env without localStorage */
  }
  return changed;
}

export function evictInstantListing(path: string): void {
  lastBootSig = "";
  const norm = normInstantPath(path);
  cache.delete(`${norm}\x000`);
  cache.delete(`${norm}\x001`);
  try {
    const raw = localStorage.getItem(BOOT_LISTING_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as { listing?: Listing };
      if (parsed?.listing?.path && normInstantPath(parsed.listing.path) === norm) {
        localStorage.removeItem(BOOT_LISTING_KEY);
      }
    }
  } catch {
    /* ignore */
  }
}

/** Evict `path` and every cached descendant directory when subtrees are deleted or moved away. */
export function evictInstantSubtrees(paths: string[]): void {
  lastBootSig = "";
  if (!paths.length) return;
  const norms = paths.map(normInstantPath).filter(Boolean);
  if (!norms.length) return;
  const matchesTarget = (dirNorm: string) =>
    norms.some((n) => dirNorm === n || dirNorm.startsWith(n.endsWith("/") ? n : `${n}/`));
  for (const k of [...cache.keys()]) {
    const sep = k.indexOf("\x00");
    const dirNorm = sep >= 0 ? k.slice(0, sep) : k;
    if (matchesTarget(dirNorm)) cache.delete(k);
  }
  try {
    const raw = localStorage.getItem(BOOT_LISTING_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as { listing?: Listing };
      if (parsed?.listing?.path && matchesTarget(normInstantPath(parsed.listing.path))) {
        localStorage.removeItem(BOOT_LISTING_KEY);
      }
    }
  } catch {
    /* ignore */
  }
}

export function trimInstantListingCache(keep: number): void {
  const target = Math.max(0, Math.round(keep));
  while (cache.size > target) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
}

export function clearInstantListingCache(): void {
  lastBootSig = "";
  lastBootStorageRef = null;
  cache.clear();
}

export function instantListingCount(): number {
  return cache.size;
}

let lastBootSig = "";
let lastBootStorageRef: Storage | null = null;

/** Save a tiny slice of the active folder listing so startup paints files on frame 0. */
export function saveBootListing(listing: Listing, showHidden: boolean): void {
  const first = listing.entries[0];
  const sig = `${listing.path}\0${showHidden ? 1 : 0}\0${listing.entries.length}\0${first?.name ?? ""}\0${first?.size ?? 0}`;
  const storage = typeof localStorage !== "undefined" ? localStorage : null;
  if (sig === lastBootSig && storage === lastBootStorageRef) return;
  lastBootSig = sig;
  lastBootStorageRef = storage;
  try {
    const compact: Listing = {
      path: listing.path,
      parent: listing.parent,
      entries: listing.entries.slice(0, MAX_BOOT_ENTRIES),
      cached: true,
    };
    localStorage.setItem(BOOT_LISTING_KEY, JSON.stringify({ showHidden, listing: compact }));
  } catch {
    /* ignore storage quota / test env without localStorage */
  }
}

/** Hydrate the synchronous cache at boot from the last active folder snapshot. */
export function hydrateBootListing(showHidden: boolean): Listing | null {
  try {
    const raw = localStorage.getItem(BOOT_LISTING_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as { showHidden?: boolean; listing?: Listing };
    if (!parsed?.listing?.path || Boolean(parsed.showHidden) !== Boolean(showHidden)) return null;
    putInstantListing(parsed.listing, showHidden);
    return parsed.listing;
  } catch {
    return null;
  }
}
