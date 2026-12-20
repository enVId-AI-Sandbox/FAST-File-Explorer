/**
 * Viewport-priority parallel thumbnail scheduler & persistent in-memory blob cache.
 *
 * Jobs closest to the center of the current viewport execute first (non-sequentially),
 * saturating up to `limit` parallel worker slots immediately instead of waiting for rows
 * above the fold. Cached blobs stay across folder navigations and reuse larger pixel
 * buckets when a smaller view size is requested.
 */

export const PRIORITY = {
  1: { gap: 120, settle: 2.5, extra: -99 },
  2: { gap: 50, settle: 1.5, extra: -1 },
  3: { gap: 16, settle: 1, extra: 1 },
  4: { gap: 8, settle: 0.6, extra: 3 },
  5: { gap: 0, settle: 0, extra: 8 },
} as const;

export type ThumbPriorityLevel = 1 | 2 | 3 | 4 | 5;

/** How many thumbnails to make at once for a priority, given worker threads and battery state. */
export function priorityParallelism(priority: number, threads: number, constrained = false): number {
  const p = PRIORITY[Math.max(1, Math.min(5, Math.round(priority))) as ThumbPriorityLevel];
  const cap = constrained ? 2 : Math.max(8, Math.min(64, threads));
  return Math.max(1, Math.min(cap, p.extra === -99 ? 1 : threads + p.extra));
}

interface CacheEntry {
  url: string;
  px: number;
  baseKey: string;
}

let maxCached = 600;
const MAX_FAILED = 2000;
const RETRY_MS = 20_000;

const cache = new Map<string, CacheEntry>();
/** Index from `${path}|${modified}|${videoPercent}` -> Set of full keys, for larger-px reuse. */
const variantsByBase = new Map<string, Set<string>>();
const failed = new Map<string, number>();
const showing = new Map<string, number>();

export function thumbBaseKey(path: string, modified: number | null, videoPercent: number): string {
  return `${path}|${modified}|${videoPercent}`;
}

export function thumbCacheKey(path: string, modified: number | null, px: number, videoPercent: number): string {
  return `${path}|${modified}|${px}|${videoPercent}`;
}

/** How many decoded blob URLs to keep across folder visits (0..=25,000 across tiers). */
export function setThumbCacheSize(n: number): void {
  maxCached = Math.max(0, Math.min(25_000, Math.round(n)));
  if (cache.size > maxCached) {
    trimThumbCache(maxCached);
  }
}

function removeCacheKey(key: string): void {
  const entry = cache.get(key);
  if (!entry) return;
  URL.revokeObjectURL(entry.url);
  cache.delete(key);
  const group = variantsByBase.get(entry.baseKey);
  if (group) {
    group.delete(key);
    if (group.size === 0) variantsByBase.delete(entry.baseKey);
  }
}

/** Lookup exact match or a larger already-decoded bucket for the same file version, returning both key and URL. */
export function getCachedThumbWithKey(
  path: string,
  modified: number | null,
  px: number,
  videoPercent: number,
): { key: string; url: string } | undefined {
  const exactKey = thumbCacheKey(path, modified, px, videoPercent);
  const exact = cache.get(exactKey);
  if (exact) {
    cache.delete(exactKey);
    cache.set(exactKey, exact);
    return { key: exactKey, url: exact.url };
  }
  const base = thumbBaseKey(path, modified, videoPercent);
  const keys = variantsByBase.get(base);
  if (!keys) return undefined;
  let bestKey: string | undefined;
  let bestPx = Infinity;
  for (const k of keys) {
    const e = cache.get(k);
    if (e && e.px >= px && e.px < bestPx) {
      bestPx = e.px;
      bestKey = k;
    }
  }
  if (!bestKey) return undefined;
  const hit = cache.get(bestKey)!;
  cache.delete(bestKey);
  cache.set(bestKey, hit);
  return { key: bestKey, url: hit.url };
}

/** Lookup exact match or a larger already-decoded bucket for the same file version. */
export function getCachedThumb(
  path: string,
  modified: number | null,
  px: number,
  videoPercent: number,
): string | undefined {
  return getCachedThumbWithKey(path, modified, px, videoPercent)?.url;
}

export function rememberThumb(
  path: string,
  modified: number | null,
  px: number,
  videoPercent: number,
  url: string,
): void {
  const key = thumbCacheKey(path, modified, px, videoPercent);
  const baseKey = thumbBaseKey(path, modified, videoPercent);
  const prev = cache.get(key);
  if (prev && prev.url !== url) {
    URL.revokeObjectURL(prev.url);
  }
  cache.delete(key);
  cache.set(key, { url, px, baseKey });
  let group = variantsByBase.get(baseKey);
  if (!group) {
    group = new Set();
    variantsByBase.set(baseKey, group);
  }
  group.add(key);

  if (cache.size > maxCached) {
    for (const k of cache.keys()) {
      if (k === key || showing.has(k)) continue;
      removeCacheKey(k);
      if (cache.size <= maxCached) break;
    }
  }
}

export function markThumbShowing(key: string, visible: boolean): () => void {
  if (!visible) return () => {};
  showing.set(key, (showing.get(key) ?? 0) + 1);
  return () => {
    const n = (showing.get(key) ?? 1) - 1;
    if (n <= 0) showing.delete(key);
    else showing.set(key, n);
  };
}

/** Trim off-screen blob URLs down to at most `keep` entries. */
export function trimThumbCache(keep: number): void {
  const target = Math.max(0, Math.round(keep));
  if (cache.size <= target) return;
  for (const k of [...cache.keys()]) {
    if (showing.has(k)) continue;
    removeCacheKey(k);
    if (cache.size <= target) break;
  }
}

/** Drop off-screen blob URLs (only when shrinking memory in background, never on folder switch). */
export function dropThumbCache(): void {
  trimThumbCache(0);
  failed.clear();
}

const normDir = (p: string) => p.replace(/[\\/]+$/, "").replace(/\\/g, "/").toLowerCase();

/** Directory layer distance of a file's parent folder from `activeDir` (`null` if unrelated branch). */
export function thumbDirDepth(filePath: string, activeDir: string): number | null {
  const normFile = filePath.replace(/\\/g, "/");
  const slash = normFile.lastIndexOf("/");
  const parent = slash > 0 ? normFile.slice(0, slash).toLowerCase() : "";
  const root = normDir(activeDir);
  if (!parent || !root) return null;
  if (parent === root) return 0;
  if (parent.startsWith(`${root}/`)) {
    const rel = parent.slice(root.length + 1);
    return rel ? rel.split("/").filter(Boolean).length : 0;
  }
  if (root.startsWith(`${parent}/`)) {
    const rel = root.slice(parent.length + 1);
    return rel ? rel.split("/").filter(Boolean).length : 0;
  }
  return null;
}

/** Smart caching eviction: keep off-screen decoded thumbnails only up to `maxDepth` layers from `activeDir`. */
export function pruneThumbsOutsideFrontier(activeDir: string, maxDepth: number): void {
  if (!activeDir) return;
  const depthCap = Math.max(0, Math.round(maxDepth));
  for (const k of [...cache.keys()]) {
    if (showing.has(k)) continue;
    const sep = k.indexOf("|");
    const filePath = sep > 0 ? k.slice(0, sep) : k;
    const d = thumbDirDepth(filePath, activeDir);
    if (d === null || d > depthCap) {
      removeCacheKey(k);
    }
  }
}

export function noteThumbFailure(key: string): void {
  failed.set(key, Date.now());
  if (failed.size > MAX_FAILED) {
    const oldest = failed.keys().next().value;
    if (oldest !== undefined) failed.delete(oldest);
  }
}

export function hasThumbFailed(key: string): boolean {
  const at = failed.get(key);
  if (at === undefined) return false;
  if (Date.now() - at < RETRY_MS) return true;
  failed.delete(key);
  return false;
}

// ---------------------------------------------------------------------------
// Non-sequential, viewport-center-first scheduler
// ---------------------------------------------------------------------------

export interface ThumbJob {
  key: string;
  rowIndex: number;
  gen?: number;
  run: (gen: number) => Promise<void>;
}

interface QueuedJob extends ThumbJob {
  gen: number;
  seq: number;
}

const waiting: QueuedJob[] = [];
let running = 0;
let limit = 4;
let settleScale = 1;
let viewFirst = 0;
let viewLast = 0;
let generation = 0;
let seqCounter = 0;
let scrollingFast = false;

export function setThumbParallelism(n: number): void {
  limit = Math.max(1, Math.min(64, Math.round(n)));
  pump();
}

export function setThumbPriority(priority: number): void {
  const p = PRIORITY[Math.max(1, Math.min(5, Math.round(priority))) as ThumbPriorityLevel];
  settleScale = p.settle;
}

export function thumbSettleScale(): number {
  return settleScale;
}

export function currentThumbGeneration(): number {
  return generation;
}

export function bumpThumbGeneration(): number {
  generation += 1;
  waiting.length = 0;
  return generation;
}

export function syncThumbGeneration(serverGen: number): void {
  if (serverGen > generation) {
    generation = serverGen;
    waiting.length = 0;
  }
}

export function setViewportRange(firstRow: number, lastRow: number): void {
  viewFirst = Math.max(0, firstRow);
  viewLast = Math.max(viewFirst, lastRow);
  // Proactively drop any queued jobs far outside the mounted viewport band.
  const margin = Math.max(6, Math.ceil((viewLast - viewFirst + 1) * 0.5));
  const lo = viewFirst - margin;
  const hi = viewLast + margin;
  for (let i = waiting.length - 1; i >= 0; i--) {
    const r = waiting[i].rowIndex;
    if (r < lo || r > hi) {
      waiting.splice(i, 1);
    }
  }
}

export function setScrollingFast(fast: boolean): void {
  if (scrollingFast === fast) return;
  scrollingFast = fast;
  if (!fast) pump();
}

function pickNextIndex(): number {
  if (waiting.length === 0) return -1;
  const center = (viewFirst + viewLast) * 0.5;
  let bestIdx = 0;
  let bestDist = Math.abs(waiting[0].rowIndex - center);
  let bestSeq = waiting[0].seq;
  for (let i = 1; i < waiting.length; i++) {
    const d = Math.abs(waiting[i].rowIndex - center);
    if (d < bestDist || (d === bestDist && waiting[i].seq > bestSeq)) {
      bestDist = d;
      bestSeq = waiting[i].seq;
      bestIdx = i;
    }
  }
  return bestIdx;
}

export function pump(): void {
  while (running < limit && !scrollingFast && waiting.length > 0) {
    const idx = pickNextIndex();
    if (idx < 0) break;
    const [job] = waiting.splice(idx, 1);
    if (job.gen !== generation) continue;
    running += 1;
    void job.run(job.gen).finally(() => {
      running = Math.max(0, running - 1);
      pump();
    });
  }
}

export function enqueueThumbJob(job: ThumbJob): () => void {
  const entry: QueuedJob = {
    ...job,
    gen: job.gen ?? generation,
    seq: ++seqCounter,
  };
  waiting.push(entry);
  pump();
  return () => {
    const i = waiting.indexOf(entry);
    if (i >= 0) waiting.splice(i, 1);
  };
}

/** Test-only helper to reset module queue and cache state cleanly between specs. */
export function _resetThumbQueueForTest(): void {
  waiting.length = 0;
  running = 0;
  limit = 4;
  settleScale = 1;
  viewFirst = 0;
  viewLast = 0;
  generation = 0;
  seqCounter = 0;
  scrollingFast = false;
  for (const k of [...cache.keys()]) {
    URL.revokeObjectURL(cache.get(k)!.url);
  }
  cache.clear();
  variantsByBase.clear();
  failed.clear();
  showing.clear();
}
