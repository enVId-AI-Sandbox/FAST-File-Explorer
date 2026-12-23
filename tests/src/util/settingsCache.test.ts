import { afterEach, describe, expect, it, vi } from "vitest";
import { api } from "../../../src/api";
import { _resetSettingsCacheForTest, getSettingsCache, invalidateSettingsCache, prefetchSettingsData } from "../../../src/util/settingsCache";

describe("settingsCache & Settings open preloading", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    _resetSettingsCacheForTest();
  });

  it("preloads mostly-static Settings panels on open and caches results cleanly", async () => {
    const cacheUsageMock = vi.spyOn(api, "cacheUsage").mockResolvedValue([
      {
        id: "thumbnails",
        label: "Thumbnails",
        description: "",
        diskBytes: 1024,
        memoryBytes: 512,
        items: 5,
        rebuildable: true,
        active: false,
        scanItems: 0,
        scanBytes: 0,
        writeCount: 2,
      },
    ]);
    vi.spyOn(api, "historyInfo").mockResolvedValue({ records: 3, routes: 2, bytes: 128 });
    vi.spyOn(api, "crashFolder").mockResolvedValue("C:\\Users\\test\\crash-logs");
    vi.spyOn(api, "crashLogs").mockResolvedValue([{ name: "crash-1.txt", bytes: 42, modified: 100, sent: false }]);
    vi.spyOn(api, "indexMemoryEstimate").mockResolvedValue({
      diskBytes: 0,
      totalEntries: 0,
      estimatedFullRamBytes: 0,
      inMemoryBytes: 0,
      inMemoryEntries: 0,
      systemTotalBytes: 1,
      systemPercent: 0,
    });
    vi.spyOn(api, "transferMethods").mockResolvedValue({ installed: [], stats: [], jobs: [], instantMoves: 0 });
    vi.spyOn(api, "resourceUsage").mockResolvedValue({
      cpuPercent: 1,
      memoryBytes: 1024,
      virtualBytes: 2048,
      diskReadTotal: 0,
      diskWriteTotal: 0,
      threads: 4,
      cpus: 8,
      systemTotalBytes: 1024,
      systemAvailableBytes: 512,
      storedDiskBytes: 0,
      cachedMemoryBytes: 0,
      webviewMemoryBytes: 0,
      webviewCpuPercent: 0,
      webviewProcesses: [],
    });
    vi.spyOn(api, "systemReport").mockRejectedValue(new Error("offline"));
    vi.spyOn(api, "activityLog").mockResolvedValue({ events: [], active: [], lastSeq: 0, folder: "" });
    vi.spyOn(api, "defaultFmStatus").mockResolvedValue({
      supported: true,
      active: false,
      previous: null,
      detail: "",
      limits: [],
    });

    await prefetchSettingsData({ os: "windows" });

    const snap = getSettingsCache();
    expect(snap.cacheUsage?.[0]?.memoryBytes).toBe(512);
    expect(snap.crashFolder).toBe("C:\\Users\\test\\crash-logs");
    expect(snap.crashLogs).toHaveLength(1);
    expect(snap.historyInfo?.records).toBe(3);

    // Cooldown skips redundant re-fetch immediately after warm-up; invalidate clears targeted keys.
    await prefetchSettingsData({ os: "windows" });
    expect(cacheUsageMock).toHaveBeenCalledTimes(1);

    invalidateSettingsCache(["cacheUsage", "crashLogs"]);
    expect(getSettingsCache().cacheUsage).toBeNull();
    expect(getSettingsCache().crashLogs).toBeNull();
    expect(getSettingsCache().crashFolder).toBe("C:\\Users\\test\\crash-logs");
  });
});
