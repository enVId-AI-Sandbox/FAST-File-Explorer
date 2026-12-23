import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../../src/api";
import { askFill, cachedFill, clearFolderFillCache, looksFull, trimFolderFillCache } from "../../../src/util/folderFill";

describe("folderFill batching, cancellation, cache bounds, and error recovery", () => {
  beforeEach(() => {
    clearFolderFillCache();
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    clearFolderFillCache();
  });

  it("batches asks, skips cancelled callbacks, and falls back safely on IPC error", async () => {
    const spy = vi.spyOn(api, "folderFill").mockResolvedValue(["empty", "files"]);
    const got: string[] = [];
    const cancelled: string[] = [];

    askFill("A:\\Empty", (f) => got.push(`empty:${f}`));
    const unsub = askFill("A:\\Cancelled", (f) => cancelled.push(f));
    askFill("A:\\Full", (f) => got.push(`full:${f}`));
    unsub();

    await vi.advanceTimersByTimeAsync(50);
    expect(spy).toHaveBeenCalledTimes(1);
    expect(spy).toHaveBeenCalledWith(["A:\\Empty", "A:\\Full"]);
    expect(got).toEqual(["empty:empty", "full:files"]);
    expect(cancelled).toEqual([]);
    expect(cachedFill("A:\\Empty")).toBe("empty");

    // Failed IPC falls back cleanly to "files" without throwing unhandled rejections.
    spy.mockRejectedValueOnce(new Error("offline"));
    let errResult = "";
    askFill("A:\\Broken", (f) => {
      errResult = f;
    });
    await vi.advanceTimersByTimeAsync(50);
    expect(errResult).toBe("files");
  });

  it("evicts stale/overflow entries via trimFolderFillCache and applies looksFull modes", async () => {
    const spy = vi.spyOn(api, "folderFill").mockImplementation(async (paths) => paths.map(() => "onlyFolders"));
    for (let i = 0; i < 10; i++) {
      askFill(`A:\\Dir\\${i}`, () => {});
    }
    await vi.advanceTimersByTimeAsync(50);
    expect(spy).toHaveBeenCalled();

    trimFolderFillCache(3);
    let hits = 0;
    for (let i = 0; i < 10; i++) if (cachedFill(`A:\\Dir\\${i}`)) hits++;
    expect(hits).toBe(3);

    expect(looksFull("onlyFolders", "off")).toBe(false);
    expect(looksFull("onlyFolders", "files")).toBe(false);
    expect(looksFull("onlyFolders", "anything")).toBe(true);
    expect(looksFull("empty", "anything")).toBe(false);
  });
});
