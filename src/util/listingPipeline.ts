// Pure listing sort/filter/facet pipeline shared between main-thread fast path (<1.5k items)
// and dedicated Web Worker background execution for large directories and rapid tab switches.

import type { FileEntry } from "../api";
import type { FilterState, SortKey } from "../store";
import { rawValue } from "./cellValue";
import { applyColumnFilters } from "./columnFilter";
import { columnDef } from "./columns";
import { applyFilter, configureSort, facets, sortEntries } from "./filter";

export const LISTING_WORKER_THRESHOLD = 1500;

export interface ListingPipelineInput {
  seq: number;
  entries: FileEntry[];
  sortKey: SortKey;
  sortAsc: boolean;
  foldersFirst: boolean;
  sortOpts?: { natural: boolean; caseSensitive: boolean };
  filter: FilterState;
  extra?: Record<string, Record<string, string>>;
  computeFacets?: boolean;
}

export interface ListingPipelineOutput {
  seq: number;
  listed: FileEntry[];
  facets?: { kinds: [string, number][]; extensions: [string, number][] };
}

export interface WorkerLike {
  postMessage(data: ListingPipelineInput): void;
  addEventListener(type: "message", cb: (ev: { data: ListingPipelineOutput }) => void): void;
  addEventListener(type: "error", cb: (err: unknown) => void): void;
  terminate(): void;
}

/** Runs sorting, filtering, column filtering, and optional faceting synchronously (used directly for small folders and inside the Web Worker). */
export function runListingPipelineSync(input: ListingPipelineInput): ListingPipelineOutput {
  if (input.sortOpts) {
    configureSort(input.sortOpts);
  }
  const sortSrc = columnDef(input.sortKey);
  const extraMap = input.extra ?? {};
  const extraOpt =
    sortSrc && (sortSrc.source === "disk" || sortSrc.derive || sortSrc.kind === "number")
      ? { kind: sortSrc.kind, get: (e: FileEntry) => rawValue(sortSrc, e, extraMap[e.name]) }
      : undefined;
  const sorted = sortEntries(input.entries, input.sortKey, input.sortAsc, input.foldersFirst, extraOpt);
  const listed = applyColumnFilters(applyFilter(sorted, input.filter), input.filter.cols, columnDef, extraMap);
  return {
    seq: input.seq,
    listed,
    facets: input.computeFacets ? facets(input.entries) : undefined,
  };
}

/**
 * Coordinates Web Worker execution so at most one job runs at a time, superseded inputs coalesce
 * into a single pending slot, and stale worker responses (`seq < latestSeq`) are dropped.
 */
export class ListingWorkerDispatcher {
  private worker: WorkerLike | null = null;
  private workerFailed = false;
  private busy = false;
  private latestSeq = 0;
  private inflightCb: ((out: ListingPipelineOutput) => void) | null = null;
  private pending: { input: ListingPipelineInput; onResult: (out: ListingPipelineOutput) => void } | null = null;
  private readonly factory: () => WorkerLike | null;

  constructor(factory?: () => WorkerLike | null) {
    this.factory =
      factory ??
      (() => {
        if (typeof Worker === "undefined") return null;
        return new Worker(new URL("../workers/listingWorker.ts", import.meta.url), { type: "module" }) as unknown as WorkerLike;
      });
  }

  private ensureWorker(): WorkerLike | null {
    if (this.workerFailed) return null;
    if (this.worker) return this.worker;
    try {
      const w = this.factory();
      if (!w) {
        this.workerFailed = true;
        return null;
      }
      w.addEventListener("message", (ev) => {
        const cb = this.inflightCb;
        const out = ev.data;
        this.busy = false;
        this.inflightCb = null;
        if (cb && out && out.seq === this.latestSeq) {
          cb(out);
        }
        this.pump();
      });
      w.addEventListener("error", () => {
        this.busy = false;
        this.inflightCb = null;
        this.workerFailed = true;
        this.worker?.terminate();
        this.worker = null;
        const next = this.pending;
        this.pending = null;
        if (next && next.input.seq === this.latestSeq) {
          next.onResult(runListingPipelineSync(next.input));
        }
      });
      this.worker = w;
      return w;
    } catch {
      this.workerFailed = true;
      return null;
    }
  }

  private pump() {
    if (this.busy || !this.pending) return;
    const next = this.pending;
    this.pending = null;
    if (next.input.seq < this.latestSeq) return;
    const w = this.ensureWorker();
    if (!w) {
      next.onResult(runListingPipelineSync(next.input));
      return;
    }
    this.busy = true;
    this.inflightCb = next.onResult;
    w.postMessage(next.input);
  }

  /** Cancel older queued work and schedule `input` onto the background worker (or sync fallback in headless envs). */
  schedule(input: ListingPipelineInput, onResult: (out: ListingPipelineOutput) => void): boolean {
    if (input.seq > this.latestSeq) {
      this.latestSeq = input.seq;
    }
    const w = this.ensureWorker();
    if (!w) return false;
    this.pending = { input, onResult };
    this.pump();
    return true;
  }

  /** Marks any in-flight or queued worker result older than `minSeq` as stale. */
  cancelBelow(minSeq: number) {
    if (minSeq > this.latestSeq) {
      this.latestSeq = minSeq;
    }
    if (this.pending && this.pending.input.seq < this.latestSeq) {
      this.pending = null;
    }
  }

  dispose() {
    this.pending = null;
    this.inflightCb = null;
    this.busy = false;
    this.worker?.terminate();
    this.worker = null;
  }
}

let globalListingSeq = 0;

/** Monotonic sequence shared across all FileView mounts so remounting never drops worker jobs. */
export function nextListingSeq(): number {
  globalListingSeq += 1;
  return globalListingSeq;
}

export const sharedListingWorker = new ListingWorkerDispatcher();
