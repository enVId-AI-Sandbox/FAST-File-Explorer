import { describe, expect, it, vi } from "vitest";
import type { FileEntry } from "../../../src/api";
import { NO_FILTER } from "../../../src/store";
import {
  ListingWorkerDispatcher,
  nextListingSeq,
  runListingPipelineSync,
  type ListingPipelineInput,
  type ListingPipelineOutput,
  type WorkerLike,
} from "../../../src/util/listingPipeline";

function mkEntries(count: number): FileEntry[] {
  const out: FileEntry[] = [];
  for (let i = 0; i < count; i++) {
    out.push({
      name: i % 5 === 0 ? `folder_${i}` : `file_${count - i}.txt`,
      isDir: i % 5 === 0,
      isSymlink: false,
      isHidden: false,
      size: i * 128,
      modified: 1_700_000_000_000 + i * 1000,
      created: 1_700_000_000_000 + i * 1000,
    });
  }
  return out;
}

describe("listingPipeline & ListingWorkerDispatcher", () => {
  it("computes sorted, filtered, and facets consistently with sortOpts", () => {
    const entries = mkEntries(40);
    const res = runListingPipelineSync({
      seq: 1,
      entries,
      sortKey: "size",
      sortAsc: false,
      foldersFirst: true,
      sortOpts: { natural: true, caseSensitive: false },
      filter: { ...NO_FILTER, extensions: ["txt"] },
      computeFacets: true,
    });
    expect(res.seq).toBe(1);
    expect(res.listed.every((e) => !e.isDir && e.name.endsWith(".txt"))).toBe(true);
    expect(res.facets?.kinds.some(([k]) => k === "folder")).toBe(true);
  });

  it("coalesces superseded jobs and drops stale worker replies on rapid navigation", () => {
    const posted: ListingPipelineInput[] = [];
    const msgListeners: ((ev: { data: ListingPipelineOutput }) => void)[] = [];
    const fakeWorker: WorkerLike = {
      postMessage(data) {
        posted.push(data);
      },
      addEventListener(type, cb) {
        if (type === "message") msgListeners.push(cb as (ev: { data: ListingPipelineOutput }) => void);
      },
      terminate: vi.fn(),
    };

    const dispatcher = new ListingWorkerDispatcher(() => fakeWorker);
    const cb1 = vi.fn();
    const cb2 = vi.fn();
    const cb3 = vi.fn();
    const sample = mkEntries(10);

    expect(dispatcher.schedule({ seq: 1, entries: sample, sortKey: "name", sortAsc: true, foldersFirst: true, filter: NO_FILTER }, cb1)).toBe(true);
    // While seq 1 is running in worker, seq 2 and seq 3 arrive; seq 2 must be dropped cleanly.
    expect(dispatcher.schedule({ seq: 2, entries: sample, sortKey: "name", sortAsc: true, foldersFirst: true, filter: NO_FILTER }, cb2)).toBe(true);
    expect(dispatcher.schedule({ seq: 3, entries: sample, sortKey: "size", sortAsc: false, foldersFirst: true, filter: NO_FILTER }, cb3)).toBe(true);

    expect(posted.map((p) => p.seq)).toEqual([1]);

    // Stale seq 1 finishes: must NOT invoke cb1, and immediately pump seq 3.
    msgListeners.forEach((fn) => fn({ data: { seq: 1, listed: sample } }));
    expect(cb1).not.toHaveBeenCalled();
    expect(posted.map((p) => p.seq)).toEqual([1, 3]);

    // Latest seq 3 finishes: must invoke cb3 cleanly.
    msgListeners.forEach((fn) => fn({ data: { seq: 3, listed: [] } }));
    expect(cb2).not.toHaveBeenCalled();
    expect(cb3).toHaveBeenCalledTimes(1);
    expect(cb3).toHaveBeenCalledWith({ seq: 3, listed: [] });

    dispatcher.dispose();
  });

  it("drops in-flight replies when cancelBelow advances during tab switch", () => {
    const msgListeners: ((ev: { data: ListingPipelineOutput }) => void)[] = [];
    const fakeWorker: WorkerLike = {
      postMessage() {},
      addEventListener(type, cb) {
        if (type === "message") msgListeners.push(cb as (ev: { data: ListingPipelineOutput }) => void);
      },
      terminate: vi.fn(),
    };
    const dispatcher = new ListingWorkerDispatcher(() => fakeWorker);
    const cb = vi.fn();
    dispatcher.schedule({ seq: 10, entries: mkEntries(5), sortKey: "name", sortAsc: true, foldersFirst: true, filter: NO_FILTER }, cb);
    dispatcher.cancelBelow(11);
    msgListeners.forEach((fn) => fn({ data: { seq: 10, listed: [] } }));
    expect(cb).not.toHaveBeenCalled();
    dispatcher.dispose();
  });

  it("generates strictly monotonic global sequences across simulated FileView remounts", () => {
    const a = nextListingSeq();
    const b = nextListingSeq();
    const c = nextListingSeq();
    expect(b).toBeGreaterThan(a);
    expect(c).toBeGreaterThan(b);
  });
});
