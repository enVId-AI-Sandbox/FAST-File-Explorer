import { afterEach, describe, expect, it } from "vitest";
import {
  clearSessionSizes,
  mergeFolderSizeEvent,
  peekSessionFolderSizeByPath,
  peekSessionFolderSizes,
  rememberSessionFolderSize,
  rememberSessionFolderSizesBatch,
} from "../../../src/util/sessionFolderSizes";

describe("sessionFolderSizes incremental merge & frontier preservation", () => {
  afterEach(() => {
    clearSessionSizes();
  });

  it("never regresses a cached or partial folder size back to 0 on incomplete progress updates", () => {
    const dir = "D:\\Projects";
    const complete100Gb = {
      dir,
      name: "Datasets",
      bytes: 100 * 1024 ** 3,
      files: 120_000,
      complete: true,
      cached: true,
    };
    rememberSessionFolderSize(complete100Gb);

    // Spurious or background incomplete event starting at 0 or 5 MB must keep 100 GB.
    rememberSessionFolderSize({
      dir,
      name: "Datasets",
      bytes: 0,
      files: 0,
      complete: false,
      cached: false,
    });
    rememberSessionFolderSize({
      dir,
      name: "Datasets",
      bytes: 5 * 1024 * 1024,
      files: 12,
      complete: false,
      cached: false,
    });
    const kept = peekSessionFolderSizeByPath(`${dir}\\Datasets`, dir, "Datasets")!;
    expect(kept.bytes).toBe(100 * 1024 ** 3);
    expect(kept.files).toBe(120_000);
    expect(kept.complete).toBe(true);

    // Authoritative complete adjustment (e.g. subfolder deleted, now 80 GB) updates cleanly.
    rememberSessionFolderSize({
      dir,
      name: "Datasets",
      bytes: 80 * 1024 ** 3,
      files: 95_000,
      complete: true,
      cached: false,
    });
    expect(peekSessionFolderSizeByPath(`${dir}\\Datasets`, dir, "Datasets")!.bytes).toBe(80 * 1024 ** 3);

    // Partial-to-partial progress preserves high-water mark and accepts growth.
    const partial60 = mergeFolderSizeEvent(undefined, {
      dir,
      name: "Media",
      bytes: 60_000,
      files: 10,
      complete: false,
      cached: false,
    });
    const dropped = mergeFolderSizeEvent(partial60, {
      dir,
      name: "Media",
      bytes: 1_000,
      files: 1,
      complete: false,
      cached: false,
    });
    expect(dropped.bytes).toBe(60_000);
    const grown = mergeFolderSizeEvent(dropped, {
      dir,
      name: "Media",
      bytes: 75_000,
      files: 14,
      complete: false,
      cached: false,
    });
    expect(grown.bytes).toBe(75_000);
  });

  it("retains warmed sizes one folder up and one folder down across navigation", () => {
    rememberSessionFolderSizesBatch([
      { dir: "D:\\", name: "Projects", bytes: 50_000_000, files: 200, complete: true, cached: true },
      { dir: "D:\\Projects", name: "App", bytes: 30_000_000, files: 120, complete: true, cached: true },
      { dir: "D:\\Projects\\App", name: "src", bytes: 10_000_000, files: 80, complete: true, cached: true },
    ]);
    expect(peekSessionFolderSizes("D:\\")?.Projects?.bytes).toBe(50_000_000);
    expect(peekSessionFolderSizes("D:\\Projects")?.App?.bytes).toBe(30_000_000);
    expect(peekSessionFolderSizes("D:\\Projects\\App")?.src?.bytes).toBe(10_000_000);
  });
});
