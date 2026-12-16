// Presets and profiles.
//
//  - Performance presets: twelve steps from "Barebones" to "God-like" on a
//    computer, and six much lighter steps on a phone or tablet. Each one is a
//    set of ordinary settings (threads, cache size, indexing, thumbnails…), so
//    after choosing one every value can still be changed by hand.
//  - Interface presets: Windows, macOS and Linux looks on a computer (layout,
//    colors, icons, corners, window buttons and keyboard shortcuts), and
//    Google, Samsung and Apple looks on a phone or tablet.
//  - Profiles: a saved copy of every setting, unlimited in number. Choosing one
//    applies it; changes made while a profile of your own is active are saved
//    into it automatically.
//
// A preset is a plain object of "setting key -> value" (the same keys the
// settings screen uses, with advanced options as "advanced.<key>"), so presets
// and the settings screen can never disagree about what a setting is called.

import type { Profile, Settings } from "../api";
import { PRESETS as LAYOUTS } from "../util/layout";
import { getSetting, setSetting } from "./schema";

export type Patch = Record<string, unknown>;

// ---------------------------------------------------------------------------
// Performance presets
// ---------------------------------------------------------------------------

export interface PerfPreset {
  id: string;
  name: string;
  /** What it does, in a sentence or two. */
  description: string;
  /** The kind of device it suits. */
  recommendedFor: string;
  /** Roughly the memory and CPU it is meant for, used to recommend one. */
  minRamGb: number;
  minCores: number;
  /** The most of the machine it may use: percent of CPU and of memory. 0 = no cap. */
  caps: { cpu: number; memory: number };
  patch: Patch;
}

interface Level {
  id: string;
  name: string;
  threads: number;
  cacheMb: number;
  index: boolean;
  allDrives: boolean;
  listings: boolean;
  prefetch: boolean;
  thumbs: boolean;
  thumbPx: number;
  overscan: number;
  folderSizes: boolean;
  sizeCache: boolean;
  thumbDiskMb: number;
  keepUsage: boolean;
  keepHardware: boolean;
  batterySaver: boolean;
  compactIdle: boolean;
  description: string;
  recommendedFor: string;
  minRamGb: number;
  minCores: number;
  /** Percent of all CPUs and of installed memory the app may use; 0 = no cap. */
  cpu: number;
  memory: number;
  /** Native GPU / rendering & latency tuning scaled alongside each tier. */
  renderBackend?: string;
  hwAccel?: boolean;
  gpuRaster?: boolean;
  zeroCopy?: boolean;
  vsync?: boolean;
  procPriority?: "auto" | "low" | "normal" | "high";
  loadRefresh?: "fast" | "normal" | "gentle";
  prefetchMs?: number;
  thumbMs?: number;
  thumbQuality?: "draft" | "normal" | "sharp";
  prewarmImages?: "auto" | "on" | "off";
  maxImageMb?: number;
  bgReadLimitKb?: number;
}

const LEVELS: Level[] = [
  {
    id: "barebones", name: "Barebones", threads: 1, cacheMb: 4, index: false, allDrives: false, listings: false, prefetch: false,
    thumbs: false, thumbPx: 48, overscan: 1, folderSizes: false, sizeCache: false, thumbDiskMb: 0, keepUsage: false,
    keepHardware: false, batterySaver: true, compactIdle: true,
    description: "True minimum footprint: 1 thread, software rendering, 4 MB cap, 1-row overscan, no disk thumbnail/listing cache, no shell-menu caching/prefetch, no folder-fill probing, and no background watchers.",
    recommendedFor: "Very old or very small devices: a Raspberry Pi Zero, a PC with 2 GB of memory or less, a thin client, or a remote desktop session over a slow link.",
    minRamGb: 0, minCores: 1, cpu: 5, memory: 1,
    renderBackend: "software", hwAccel: false, gpuRaster: false, zeroCopy: false, vsync: true, procPriority: "low", loadRefresh: "gentle", prefetchMs: 250, thumbMs: 250, thumbQuality: "draft", prewarmImages: "off", maxImageMb: 16, bgReadLimitKb: 2048,
  },
  {
    id: "feather", name: "Feather", threads: 1, cacheMb: 16, index: false, allDrives: false, listings: true, prefetch: false,
    thumbs: false, thumbPx: 48, overscan: 3, folderSizes: false, sizeCache: true, thumbDiskMb: 16, keepUsage: false,
    keepHardware: true, batterySaver: true, compactIdle: true,
    description: "Very light. Remembers a few folder listings, still no index or thumbnails, and keeps its work on one thread.",
    recommendedFor: "Old netbooks, single-board computers such as a Raspberry Pi 3, and budget tablets with 2 to 3 GB of memory.",
    minRamGb: 2, minCores: 1, cpu: 10, memory: 2,
    renderBackend: "auto", hwAccel: true, gpuRaster: false, zeroCopy: false, vsync: true, procPriority: "low", loadRefresh: "gentle", prefetchMs: 160, thumbMs: 180, thumbQuality: "draft", prewarmImages: "off", maxImageMb: 24, bgReadLimitKb: 8192,
  },
  {
    id: "reduced", name: "Reduced", threads: 2, cacheMb: 48, index: false, allDrives: false, listings: true, prefetch: false,
    thumbs: true, thumbPx: 64, overscan: 4, folderSizes: true, sizeCache: true, thumbDiskMb: 32, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: true,
    description: "Light. Small thumbnails and folder sizes come back, but there is still no background indexing, so nothing works while you are idle.",
    recommendedFor: "Older laptops and desktops with 3 to 4 GB of memory and two cores, or any machine you want kept quiet.",
    minRamGb: 3, minCores: 2, cpu: 20, memory: 4,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: false, vsync: true, procPriority: "normal", loadRefresh: "gentle", prefetchMs: 120, thumbMs: 140, thumbQuality: "draft", prewarmImages: "off", maxImageMb: 32, bgReadLimitKb: 16384,
  },
  {
    id: "acceptable", name: "Acceptable", threads: 2, cacheMb: 128, index: true, allDrives: false, listings: true, prefetch: false,
    thumbs: true, thumbPx: 64, overscan: 6, folderSizes: true, sizeCache: true, thumbDiskMb: 64, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: true,
    description: "Search becomes instant: your home folder is indexed in the background, using two threads. No preloading yet.",
    recommendedFor: "Basic laptops and mini PCs with 4 GB of memory, such as entry-level Chromebooks running Linux or older Celeron and Atom machines.",
    minRamGb: 4, minCores: 2, cpu: 35, memory: 8,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: false, vsync: true, procPriority: "normal", loadRefresh: "normal", prefetchMs: 90, thumbMs: 110, thumbQuality: "normal", prewarmImages: "off", maxImageMb: 48, bgReadLimitKb: 32768,
  },
  {
    id: "average", name: "Average", threads: 4, cacheMb: 256, index: true, allDrives: false, listings: true, prefetch: true,
    thumbs: true, thumbPx: 96, overscan: 8, folderSizes: true, sizeCache: true, thumbDiskMb: 128, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: false,
    description: "A sensible middle: four threads, a 256 MB cache, preloading of folders you are likely to open, and smooth animations when enabled.",
    recommendedFor: "Typical office laptops and older desktops with 4 to 8 GB of memory and four cores.",
    minRamGb: 6, minCores: 4, cpu: 50, memory: 10,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: true, vsync: true, procPriority: "normal", loadRefresh: "normal", prefetchMs: 70, thumbMs: 90, thumbQuality: "normal", prewarmImages: "off", maxImageMb: 64, bgReadLimitKb: 65536,
  },
  {
    id: "satisfactory", name: "Satisfactory", threads: 4, cacheMb: 384, index: true, allDrives: false, listings: true, prefetch: true,
    thumbs: true, thumbPx: 96, overscan: 10, folderSizes: true, sizeCache: true, thumbDiskMb: 192, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: false,
    description: "Like Average with a larger cache and a longer list of remembered folders, so going back and forth stays instant.",
    recommendedFor: "Mainstream laptops with 8 GB of memory, such as a 2018 to 2021 ultrabook.",
    minRamGb: 8, minCores: 4, cpu: 50, memory: 12,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: true, vsync: true, procPriority: "normal", loadRefresh: "normal", prefetchMs: 60, thumbMs: 75, thumbQuality: "normal", prewarmImages: "off", maxImageMb: 96, bgReadLimitKb: 131072,
  },
  {
    id: "decent", name: "Decent", threads: 6, cacheMb: 512, index: true, allDrives: true, listings: true, prefetch: true,
    thumbs: true, thumbPx: 128, overscan: 12, folderSizes: true, sizeCache: true, thumbDiskMb: 256, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: false,
    description: "Indexes every local drive, uses six threads and makes sharper thumbnails with GPU rasterization.",
    recommendedFor: "Good laptops and desktops with 8 to 16 GB of memory and six cores, and people who keep files on several drives.",
    minRamGb: 8, minCores: 6, cpu: 60, memory: 15,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: true, vsync: true, procPriority: "normal", loadRefresh: "fast", prefetchMs: 50, thumbMs: 60, thumbQuality: "normal", prewarmImages: "auto", maxImageMb: 128,
  },
  {
    id: "performance", name: "Performance", threads: 8, cacheMb: 1024, index: true, allDrives: true, listings: true, prefetch: true,
    thumbs: true, thumbPx: 128, overscan: 16, folderSizes: true, sizeCache: true, thumbDiskMb: 512, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: false,
    description: "Built for speed on capable hardware: eight threads, a 1 GB cache, GPU zero-copy textures, and generous preloading.",
    recommendedFor: "Modern laptops and desktops with 16 GB of memory and eight cores, such as a recent Core i7 or Ryzen 7.",
    minRamGb: 16, minCores: 8, cpu: 70, memory: 20,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: true, vsync: true, procPriority: "auto", loadRefresh: "fast", prefetchMs: 35, thumbMs: 45, thumbQuality: "normal", prewarmImages: "auto", maxImageMb: 256,
  },
  {
    id: "power", name: "Power", threads: 12, cacheMb: 2048, index: true, allDrives: true, listings: true, prefetch: true,
    thumbs: true, thumbPx: 160, overscan: 20, folderSizes: true, sizeCache: true, thumbDiskMb: 1024, keepUsage: true,
    keepHardware: true, batterySaver: false, compactIdle: false,
    description: "Heavy use of the machine: twelve threads, a 2 GB cache, high scheduling priority, pre-decoded galleries, and no battery slowdown.",
    recommendedFor: "Workstations and gaming desktops with 16 to 32 GB of memory and twelve or more threads.",
    minRamGb: 16, minCores: 12, cpu: 80, memory: 25,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: true, vsync: true, procPriority: "high", loadRefresh: "fast", prefetchMs: 25, thumbMs: 25, thumbQuality: "sharp", prewarmImages: "on", maxImageMb: 512,
  },
  {
    id: "excelling", name: "Excelling", threads: 16, cacheMb: 3072, index: true, allDrives: true, listings: true, prefetch: true,
    thumbs: true, thumbPx: 192, overscan: 30, folderSizes: true, sizeCache: true, thumbDiskMb: 2048, keepUsage: true,
    keepHardware: true, batterySaver: false, compactIdle: false,
    description: "Sixteen threads, a 3 GB cache, native GPU acceleration and aggressive preloading so huge folders open without a pause.",
    recommendedFor: "High-end desktops and mobile workstations with 32 GB of memory, such as a Ryzen 9 or Core i9.",
    minRamGb: 32, minCores: 16, cpu: 85, memory: 30,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: true, vsync: true, procPriority: "high", loadRefresh: "fast", prefetchMs: 15, thumbMs: 15, thumbQuality: "sharp", prewarmImages: "on", maxImageMb: 1024,
  },
  {
    id: "exceptional", name: "Exceptional", threads: 24, cacheMb: 4096, index: true, allDrives: true, listings: true, prefetch: true,
    thumbs: true, thumbPx: 224, overscan: 48, folderSizes: true, sizeCache: true, thumbDiskMb: 4096, keepUsage: true,
    keepHardware: true, batterySaver: false, compactIdle: false,
    description: "Twenty-four threads, a 4 GB cache, uncapped VSync and full-folder pre-decoding. Uses CPU, GPU and memory freely to avoid waiting.",
    recommendedFor: "Workstations and servers with 48 GB of memory or more and 24 or more threads, for people who handle huge folders all day.",
    minRamGb: 48, minCores: 24, cpu: 90, memory: 40,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: true, vsync: false, procPriority: "high", loadRefresh: "fast", prefetchMs: 5, thumbMs: 5, thumbQuality: "sharp", prewarmImages: "on", maxImageMb: 0,
  },
  {
    id: "godlike", name: "God-like", threads: 0, cacheMb: 0, index: true, allDrives: true, listings: true, prefetch: true,
    thumbs: true, thumbPx: 256, overscan: 80, folderSizes: true, sizeCache: true, thumbDiskMb: 0, keepUsage: true,
    keepHardware: true, batterySaver: false, compactIdle: false,
    description: "Everything unlocked at maximum capacity: all CPU cores for I/O and thumbnail decoding, zero settle delays, uncapped frame pacing, high OS priority, GPU rasterization with zero-copy textures, and massive pre-rendering buffers.",
    recommendedFor: "Top-end workstations, render machines and servers with 64 GB of memory or more and 32 or more threads. Not for laptops on battery.",
    minRamGb: 64, minCores: 32, cpu: 0, memory: 0,
    renderBackend: "auto", hwAccel: true, gpuRaster: true, zeroCopy: true, vsync: false, procPriority: "high", loadRefresh: "fast", prefetchMs: 0, thumbMs: 0, thumbQuality: "sharp", prewarmImages: "on", maxImageMb: 0,
  },
];

/** The per-view thumbnail switches a level sets (Settings > Thumbnails). */
export function thumbViews(l: Pick<Level, "thumbs" | "thumbPx">): Patch {
  const on = l.thumbs;
  return {
    "advanced.thumbs.inDetails": on && l.thumbPx >= 160,
    "advanced.thumbs.inList": on && l.thumbPx >= 160,
    "advanced.thumbs.inSmall": on && l.thumbPx >= 96,
    "advanced.thumbs.inMedium": on,
    "advanced.thumbs.inLarge": on,
    "advanced.thumbs.inXl": on,
    "advanced.thumbs.inPane": on,
    "advanced.thumbs.onDevices": on,
    "advanced.thumbs.highPerfAlways": on && l.thumbPx >= 128,
    "advanced.thumbs.videoPrewarm": on && l.thumbPx >= 128 ? "auto" : "off",
  };
}

function perfPatch(l: Level): Patch {
  const ultraLight = l.id === "barebones" || l.id === "m-essential";
  return {
    "performance.priority": "manual",
    "performance.maxThreads": l.threads,
    "performance.maxCacheMb": l.cacheMb,
    "performance.maxCpuPercent": l.cpu,
    "performance.maxMemoryPercent": l.memory,
    "performance.backgroundIndexing": l.index,
    "performance.indexDrives": l.allDrives,
    "performance.metadataCaching": l.listings,
    "performance.predictivePrefetch": l.prefetch,
    "performance.lazyLoading": true,
    "performance.thumbnails": l.thumbs,
    "performance.thumbnailSize": l.thumbPx,
    "performance.reduceOnBattery": l.batterySaver,
    // Machines that can spare it only halve the work while minimized; the rest drop to the minimum.
    "performance.backgroundMode": l.threads === 0 || l.threads >= 16 ? "gentle" : "aggressive",
    "performance.renderBackend": l.renderBackend ?? "auto",
    "performance.hardwareAcceleration": l.hwAccel ?? true,
    "performance.gpuRasterization": l.gpuRaster ?? true,
    "performance.zeroCopy": l.zeroCopy ?? (l.cacheMb === 0 || l.cacheMb >= 256),
    "performance.vsync": l.vsync ?? true,
    "performance.processPriority": l.procPriority ?? "auto",
    "advanced.perf.overscanRows": l.overscan,
    "advanced.perf.prefetchDelayMs": l.prefetchMs ?? 70,
    "advanced.perf.thumbDelayMs": l.thumbMs ?? 90,
    "advanced.perf.bgReadLimitKb": l.bgReadLimitKb ?? 0,
    "advanced.perf.loadRefresh": l.loadRefresh ?? "auto",
    "advanced.files.folderSizes": l.folderSizes,
    "advanced.files.remoteFolderSizes": l.folderSizes && (l.id.startsWith("m-") || l.threads === 0 || l.threads >= 4),
    "advanced.files.sizeCache": l.sizeCache,
    // Every level that has thumbnails has them for pictures, documents and videos. How much
    // work that is stays down through the level's thread, size and cache limits instead.
    "advanced.thumbs.images": l.thumbs,
    "advanced.thumbs.documents": l.thumbs,
    "advanced.thumbs.videos": l.thumbs,
    // Which views show pictures follows the level too, so a lighter level really does show fewer: none without
    // thumbnails, then the three icon views and the details pane, then the small icons, and only the strongest levels
    // put them in the Details and List rows or force them on in every large view.
    ...thumbViews(l),
    ...(l.id.startsWith("m-") ? { "advanced.thumbs.inSmall": l.thumbs && l.thumbPx >= 48 } : {}),
    "advanced.thumbs.quality": l.thumbQuality ?? "normal",
    "advanced.thumbs.prewarmImages": l.prewarmImages ?? "auto",
    "advanced.thumbs.maxImageMb": l.maxImageMb ?? 64,
    "advanced.thumbs.memoryDepth": 1,
    "advanced.thumbs.bgCacheEnabled": false,
    "advanced.cache.thumbnails": l.thumbs,
    "advanced.cache.thumbnailsMaxMb": l.thumbDiskMb,
    "advanced.cache.usageSnapshots": l.keepUsage,
    "advanced.cache.predictions": l.prefetch,
    "advanced.cache.hardware": l.keepHardware,
    "advanced.cache.tempMaxFolders": !l.listings ? (ultraLight ? 4 : 16) : l.cacheMb === 0 ? 512 : l.cacheMb >= 2048 ? 256 : l.cacheMb >= 512 ? 128 : l.cacheMb >= 128 ? 64 : 32,
    "advanced.cache.memoryDepth": ultraLight ? 0 : 1,
    "advanced.cache.everythingInMemory": false,
    "advanced.cache.tempTtlSecs": !l.listings ? 60 : l.cacheMb === 0 || l.cacheMb >= 2048 ? 3600 : l.cacheMb >= 256 ? 900 : 300,
    "advanced.cache.persistentListings": l.listings && l.cacheMb >= 64,
    "advanced.cache.persistentListingsMaxMb": !l.listings || l.cacheMb < 64 ? 16 : l.cacheMb === 0 ? 2048 : Math.min(2048, Math.max(64, Math.round(l.cacheMb / 2))),
    "advanced.cache.indexSpeed": l.threads === 0 || l.threads >= 16 ? "max" : l.threads >= 8 ? "fast" : l.threads >= 4 ? "balanced" : "gentle",
    "advanced.cache.autoMeasureSelection": l.folderSizes && l.listings,
    "advanced.perf.compactWhenIdle": l.compactIdle,
    "advanced.perf.uiUnload": ultraLight ? "aggressive" : "auto",
    "advanced.perf.shellMenuCache": ultraLight ? "off" : "auto",
    "advanced.perf.shellMenuPrefetch": ultraLight ? "off" : "auto",
    "advanced.files.folderFill": ultraLight ? "off" : "files",
    "advanced.live.enabled": !ultraLight,
  };
}

const presetOf = (l: Level): PerfPreset => ({
  id: l.id,
  name: l.name,
  description: l.description,
  recommendedFor: l.recommendedFor,
  minRamGb: l.minRamGb,
  minCores: l.minCores,
  caps: { cpu: l.cpu, memory: l.memory },
  patch: perfPatch(l),
});

export const PERF_PRESETS: PerfPreset[] = LEVELS.map(presetOf);

// Phones and tablets. A phone shares a few gigabytes between every open app, runs on a
// battery, and closes whichever app holds the most memory when it runs short. So these
// are far lighter than the computer presets at the same memory size: the heaviest one
// here uses less than "Average" does on a computer. Every step gives memory back when the
// app is in the background and slows down on battery; none of them may be told not to.
const MOBILE_LEVELS: Level[] = [
  {
    id: "m-essential", name: "Essential", threads: 1, cacheMb: 8, index: false, allDrives: false, listings: false, prefetch: false,
    thumbs: false, thumbPx: 48, overscan: 2, folderSizes: false, sizeCache: false, thumbDiskMb: 0, keepUsage: false,
    keepHardware: false, batterySaver: true, compactIdle: true, thumbMs: 120, thumbQuality: "draft", prewarmImages: "off", maxImageMb: 24, bgReadLimitKb: 2048,
    description: "The least it can do: one worker thread, nothing kept in memory or on storage, no thumbnails, no folder sizes and no search index. Search looks through the folder you are in.",
    recommendedFor: "Phones with 2 GB of memory or less: Android Go phones, phones from before about 2018, and very old tablets.",
    minRamGb: 0, minCores: 1, cpu: 8, memory: 2,
  },
  {
    id: "m-light", name: "Light", threads: 1, cacheMb: 16, index: false, allDrives: false, listings: true, prefetch: false,
    thumbs: true, thumbPx: 48, overscan: 3, folderSizes: false, sizeCache: false, thumbDiskMb: 16, keepUsage: false,
    keepHardware: true, batterySaver: true, compactIdle: true, thumbMs: 65, thumbQuality: "draft", prewarmImages: "off", maxImageMb: 32, bgReadLimitKb: 4096,
    description: "Still one thread. Remembers the last few folders so going back is instant, and shows small thumbnails. No folder sizes or search index.",
    recommendedFor: "Phones with 3 GB of memory: entry-level phones and older tablets.",
    minRamGb: 3, minCores: 4, cpu: 10, memory: 2,
  },
  {
    id: "m-balanced", name: "Balanced", threads: 1, cacheMb: 24, index: false, allDrives: false, listings: true, prefetch: false,
    thumbs: true, thumbPx: 48, overscan: 3, folderSizes: false, sizeCache: true, thumbDiskMb: 24, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: true, thumbMs: 55, thumbQuality: "draft", prewarmImages: "off", maxImageMb: 40, bgReadLimitKb: 4096,
    description: "One thread and a lean 24 MB cache. Thumbnails are kept on storage at battery-friendly resolution; no background folder sizing or indexing.",
    recommendedFor: "Phones with 4 GB of memory: most budget phones of the last few years.",
    minRamGb: 4, minCores: 6, cpu: 15, memory: 3,
  },
  {
    id: "m-smooth", name: "Smooth", threads: 1, cacheMb: 40, index: false, allDrives: false, listings: true, prefetch: false,
    thumbs: true, thumbPx: 64, overscan: 5, folderSizes: false, sizeCache: true, thumbDiskMb: 48, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: true, thumbMs: 40, thumbQuality: "draft", prewarmImages: "auto", maxImageMb: 48, bgReadLimitKb: 8192,
    description: "Crisper thumbnails on one thread with strict battery caps and zero background search indexing.",
    recommendedFor: "Phones with 6 GB of memory: mid-range phones and most tablets.",
    minRamGb: 6, minCores: 8, cpu: 20, memory: 4,
  },
  {
    id: "m-fast", name: "Fast", threads: 2, cacheMb: 64, index: true, allDrives: false, listings: true, prefetch: true,
    thumbs: true, thumbPx: 96, overscan: 6, folderSizes: true, sizeCache: true, thumbDiskMb: 96, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: true, thumbMs: 30, thumbQuality: "normal", prewarmImages: "auto", maxImageMb: 64, bgReadLimitKb: 12288,
    description: "Search becomes instant: built-in storage is indexed gently on two threads while staying conservative on phone battery.",
    recommendedFor: "Phones with 8 GB of memory: flagship phones of the last few years and good tablets.",
    minRamGb: 8, minCores: 8, cpu: 25, memory: 5,
  },
  {
    id: "m-max", name: "Maximum", threads: 2, cacheMb: 96, index: true, allDrives: false, listings: true, prefetch: true,
    thumbs: true, thumbPx: 128, overscan: 8, folderSizes: true, sizeCache: true, thumbDiskMb: 160, keepUsage: true,
    keepHardware: true, batterySaver: true, compactIdle: true, thumbMs: 24, thumbQuality: "normal", prewarmImages: "auto", maxImageMb: 80, bgReadLimitKb: 16384,
    description: "The strongest mobile tier: two threads and a 96 MB cache with aggressive battery throttling and idle memory compaction.",
    recommendedFor: "Phones and tablets with 12 GB of memory or more: current flagships, foldables and large tablets.",
    minRamGb: 12, minCores: 8, cpu: 35, memory: 6,
  },
];

export const MOBILE_PERF_PRESETS: PerfPreset[] = MOBILE_LEVELS.map(presetOf);

/** The performance presets for the kind of device: a computer, or a phone or tablet. */
export function perfPresetsFor(mobile: boolean): PerfPreset[] {
  return mobile ? MOBILE_PERF_PRESETS : PERF_PRESETS;
}

/** Which phone preset suits a device: the strongest one its memory AND cores support. */
export function recommendMobilePerf(totalRamMb: number, cpus: number): PerfPreset {
  // A phone reports noticeably less than the size on its box (an "8 GB" phone says about 7.3), so round up.
  const gb = Math.ceil(totalRamMb / 1024 - 0.05);
  let best = 0;
  MOBILE_PERF_PRESETS.forEach((p, i) => {
    if (gb >= p.minRamGb && cpus >= p.minCores) best = i;
  });
  return MOBILE_PERF_PRESETS[best];
}

/** Which performance preset suits a machine: the strongest one its memory AND cores support. */
export function recommendPerf(totalRamMb: number, cpus: number, laptop: boolean): PerfPreset {
  const gb = totalRamMb / 1024 + 0.25; // installed memory is reported a little under its label
  let best = 0;
  PERF_PRESETS.forEach((p, i) => {
    if (gb >= p.minRamGb && cpus >= p.minCores) best = i;
  });
  // Battery-capable laptops step two tiers down and never default above Decent to protect battery life.
  if (laptop) best = Math.min(Math.max(0, best - 2), PERF_PRESETS.findIndex((p) => p.id === "decent"));
  return PERF_PRESETS[best];
}

// ---------------------------------------------------------------------------
// Interface presets (Windows, macOS, Linux; Google, Samsung, Apple on phones)
// ---------------------------------------------------------------------------

export type Platform =
  | "windows"
  | "windows10"
  | "win7"
  | "winxp"
  | "win95"
  | "mac-glass"
  | "macos"
  | "mac-classic"
  | "linux"
  | "kde"
  | "xfce"
  | "simplified"
  | "google"
  | "samsung"
  | "apple";

export type OsGroup = "windows" | "macos" | "linux" | "simple" | "mobile";

export const OS_GROUPS: ReadonlyArray<{ id: Exclude<OsGroup, "mobile">; label: string }> = [
  { id: "windows", label: "Windows" },
  { id: "macos", label: "macOS" },
  { id: "linux", label: "Linux" },
  { id: "simple", label: "Simple (Barebones)" },
];

export interface UiPreset {
  id: Platform;
  name: string;
  /** Which operating-system section this preset belongs to in Appearance / Presets. */
  osGroup: OsGroup;
  /** Visual era tag shown alongside the preset card. */
  era?: "modern" | "classic";
  description: string;
  recommendedFor: string;
  /** Colors: the dark and light themes to use. */
  themes: { dark: string; light: string };
  patch: Patch;
  /** Values set when the style is chosen but not part of what it "is", so changing them later does not make the style read as customized. */
  start?: Patch;
  /** A phone and tablet look, modelled on a phone's own file manager. */
  mobile?: boolean;
}

const layoutOf = (id: string) => LAYOUTS.find((l) => l.id === id)!.layout;

/** Keyboard shortcuts that differ from the app's defaults. Ctrl means Cmd on a Mac. */
const MAC_KEYS: Record<string, string> = {
  open: "Ctrl+ArrowDown",
  rename: "Enter",
  delete: "Ctrl+Backspace",
  newFolder: "Ctrl+Shift+N",
  properties: "Ctrl+I",
  // Cmd+I is Get Info here, so inverting the selection keeps its numeric-keypad key and takes a second key.
  invertSelection: "Ctrl+Shift+I",
  goUp: "Ctrl+ArrowUp",
  back: "Ctrl+[",
  forward: "Ctrl+]",
  focusAddress: "Ctrl+Shift+G",
  focusSearch: "Ctrl+F",
  toggleHidden: "Ctrl+Shift+>",
  newTab: "Ctrl+T",
  closeTab: "Ctrl+W",
  settings: "Ctrl+,",
  toggleSidebar: "Ctrl+Alt+S",
  toggleDetails: "Ctrl+Alt+I",
  home: "Ctrl+Shift+H",
  thisPc: "Ctrl+Shift+C",
};

const LINUX_KEYS: Record<string, string> = {
  open: "Enter",
  rename: "F2",
  delete: "Delete",
  newFolder: "Ctrl+Shift+N",
  properties: "Alt+Enter",
  goUp: "Alt+ArrowUp",
  back: "Alt+ArrowLeft",
  forward: "Alt+ArrowRight",
  focusAddress: "Ctrl+L",
  focusSearch: "Ctrl+F",
  toggleHidden: "Ctrl+H",
  toggleSidebar: "F9",
  home: "Alt+Home",
};

export const UI_PRESETS: UiPreset[] = [
  {
    id: "windows",
    name: "Windows 11",
    osGroup: "windows",
    era: "modern",
    description: "Arranged like File Explorer in Windows 11: tabs, then the address bar, then the command bar; navigation pane on the left, details view. Windows 11 colors, rounded corners, Fluent-style icons, window buttons on the right and Windows shortcuts (F2 rename, Alt+Up, Alt+Enter).",
    recommendedFor: "Anyone used to Windows 11, on any system.",
    themes: { dark: "win11-dark", light: "win11-light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "appearance.layout": layoutOf("modern"),
      "advanced.ui.chrome": "windows",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 16,
      "appearance.density": "comfortable",
      "appearance.style.icons": "fluent",
      "appearance.style.radius": 8,
      "appearance.style.menu": "glass",
      "appearance.style.folderColor": "classic",
      "appearance.style.font": "system",
      "appearance.showDetailsPane": false,
      "advanced.ui.windowControlsSide": "right",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "windows",
      keys: {},
    },
  },
  {
    id: "windows10",
    name: "Windows 10",
    osGroup: "windows",
    era: "modern",
    description: "Arranged like File Explorer in Windows 10: sharp square corners, Quick Access shortcuts in the title bar, the ribbon-style command bar above the address bar with nuanced top actions (Select all/none/invert, Copy path, Properties, Show/hide), compact rows, outline icons, Windows 10 colors, window buttons on the right and Windows shortcuts.",
    recommendedFor: "Anyone who prefers classic Windows 10 File Explorer.",
    themes: { dark: "win10-dark", light: "win10-light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "appearance.layout": layoutOf("classic"),
      "advanced.ui.chrome": "windows10",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 20,
      "appearance.density": "compact",
      "appearance.style.icons": "outline",
      "appearance.style.radius": 2,
      "appearance.style.menu": "flat",
      "appearance.style.folderColor": "classic",
      "appearance.style.font": "system",
      "appearance.showDetailsPane": false,
      "advanced.ui.windowControlsSide": "right",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "windows",
      keys: {},
    },
  },
  {
    id: "win7",
    name: "Windows 7 Aero",
    osGroup: "windows",
    era: "classic",
    description: "Translucent Aero Glass title bar with pill Back/Forward buttons, glossy command bar, Favorites/Computer/Network sidebar, and bottom Details pane.",
    recommendedFor: "Fans of classic Windows 7 Aero clarity and depth.",
    themes: { dark: "win7-dark", light: "win7-light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "appearance.layout": {
        ...layoutOf("modern"),
        details: { ...layoutOf("modern").details, dock: "bottom" },
      },
      "advanced.ui.chrome": "win7",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 18,
      "appearance.density": "compact",
      "appearance.style.icons": "fluent",
      "appearance.style.radius": 4,
      "appearance.style.menu": "glass",
      "appearance.style.folderColor": "classic",
      "appearance.style.font": "system",
      "appearance.showDetailsPane": true,
      "advanced.ui.windowControlsSide": "right",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "windows",
      keys: {},
    },
  },
  {
    id: "winxp",
    name: "Windows XP",
    osGroup: "windows",
    era: "classic",
    description: "Luna-inspired Explorer with warm beige-blue chrome, framed File and Folder Tasks sidebar, bold blue highlights, crisp headers and classic XP File Explorer geometry.",
    recommendedFor: "Fans of Windows XP Luna clarity and color contrast.",
    themes: { dark: "winxp-dark", light: "winxp-light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "appearance.layout": layoutOf("classic"),
      "advanced.ui.chrome": "winxp",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 18,
      "appearance.density": "compact",
      "appearance.style.icons": "bold",
      "appearance.style.radius": 4,
      "appearance.style.menu": "outlined",
      "appearance.style.folderColor": "classic",
      "appearance.style.font": "system",
      "appearance.showDetailsPane": false,
      "advanced.ui.windowControlsSide": "right",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "windows",
      keys: {},
    },
  },
  {
    id: "win95",
    name: "Windows 95 Classic",
    osGroup: "windows",
    era: "classic",
    description: "Crisp 0px corners, beveled 3D borders, navy title accent, dense rows, no blur and zero wasted space—built after Windows 95/98 Explorer.",
    recommendedFor: "Minimalists and classic desktop traditionalists who want ultra-sharp 3D frames.",
    themes: { dark: "win95-dark", light: "win95-light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "appearance.layout": layoutOf("classic"),
      "advanced.ui.chrome": "win95",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 16,
      "appearance.density": "compact",
      "appearance.style.icons": "bold",
      "appearance.style.radius": 0,
      "appearance.style.menu": "outlined",
      "appearance.style.folderColor": "classic",
      "appearance.style.font": "system",
      "appearance.showDetailsPane": false,
      "advanced.ui.windowControlsSide": "right",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "windows",
      keys: {},
    },
  },
  {
    id: "mac-glass",
    name: "macOS Liquid Glass",
    osGroup: "macos",
    era: "modern",
    description: "Luminous frosted-glass toolbar and translucent floating sidebar pills inspired by modern macOS Liquid Glass, paired with blue folders and Finder shortcuts.",
    recommendedFor: "Mac users wanting translucent Liquid Glass depth across chrome panels.",
    themes: { dark: "mac-glass-dark", light: "mac-glass-light" },
    start: { "appearance.viewLevel": 3 },
    patch: {
      "appearance.layout": {
        ...layoutOf("modern"),
        address: { ...layoutOf("modern").address, order: 0 },
        commands: { ...layoutOf("modern").commands, dock: "popout", order: 0 },
        tabs: { ...layoutOf("modern").tabs, order: 1 },
        details: { ...layoutOf("modern").details, dock: "hidden" },
      },
      "advanced.ui.chrome": "mac-glass",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 16,
      "appearance.density": "comfortable",
      "appearance.style.icons": "thin",
      "appearance.style.radius": 14,
      "appearance.style.menu": "glass",
      "appearance.style.folderColor": "blue",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": false,
      "advanced.ui.windowControlsSide": "left",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "decimal",
      keys: MAC_KEYS,
    },
  },
  {
    id: "macos",
    name: "macOS",
    osGroup: "macos",
    era: "modern",
    description: "Arranged like Finder: one toolbar across the top with the window buttons, back and forward, the folder name, view, sort and share buttons and search; tabs appear only when you open a second one; a Favorites and Locations sidebar; the path along the bottom under the item count; icon view. Thin icons, blue folders and Mac shortcuts (Return renames, Cmd+Down opens, Cmd+[ and ] for back and forward).",
    recommendedFor: "Mac users, or anyone who prefers Finder's layout.",
    themes: { dark: "mac-dark", light: "mac-light" },
    start: { "appearance.viewLevel": 3 },
    patch: {
      "appearance.layout": {
        ...layoutOf("modern"),
        address: { ...layoutOf("modern").address, order: 0 },
        commands: { ...layoutOf("modern").commands, dock: "popout", order: 0 },
        tabs: { ...layoutOf("modern").tabs, order: 1 },
        details: { ...layoutOf("modern").details, dock: "hidden" },
      },
      "advanced.ui.chrome": "macos",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 16,
      "appearance.density": "comfortable",
      "appearance.style.icons": "thin",
      "appearance.style.radius": 10,
      "appearance.style.menu": "glass",
      "appearance.style.folderColor": "blue",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": false,
      "advanced.ui.windowControlsSide": "left",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "decimal",
      keys: MAC_KEYS,
    },
  },
  {
    id: "mac-classic",
    name: "Classic Mac OS",
    osGroup: "macos",
    era: "classic",
    description: "Platinum-era Finder aesthetic with crisp horizontal pinstripe accents, rectangular bevels, structured chrome, and classic Macintosh blue folder glyphs.",
    recommendedFor: "Longtime Mac users who miss System 8/9 Platinum clarity.",
    themes: { dark: "mac-classic-dark", light: "mac-classic-light" },
    start: { "appearance.viewLevel": 2 },
    patch: {
      "appearance.layout": {
        ...layoutOf("modern"),
        address: { ...layoutOf("modern").address, order: 0 },
        commands: { ...layoutOf("modern").commands, dock: "popout", order: 0 },
        tabs: { ...layoutOf("modern").tabs, order: 1 },
        details: { ...layoutOf("modern").details, dock: "hidden" },
      },
      "advanced.ui.chrome": "mac-classic",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 16,
      "appearance.density": "compact",
      "appearance.style.icons": "outline",
      "appearance.style.radius": 3,
      "appearance.style.menu": "outlined",
      "appearance.style.folderColor": "blue",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": false,
      "advanced.ui.windowControlsSide": "left",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "decimal",
      keys: MAC_KEYS,
    },
  },
  {
    id: "linux",
    name: "Linux",
    osGroup: "linux",
    era: "modern",
    description: "Arranged like GNOME Files: one header bar with back and forward, the path, search, view and menu buttons and the window buttons; tabs appear only when you open a second one; a Places sidebar; no command bar or status bar (the same actions are in the menu and the right-click menu); icon view. Adwaita-style colors, outline icons and the usual Linux shortcuts (Ctrl+L, Ctrl+H, F9).",
    recommendedFor: "Linux users, or anyone who prefers a simpler window.",
    themes: { dark: "adwaita-dark", light: "adwaita-light" },
    start: { "appearance.viewLevel": 4 },
    patch: {
      "appearance.layout": {
        ...layoutOf("modern"),
        address: { ...layoutOf("modern").address, order: 0 },
        tabs: { ...layoutOf("modern").tabs, order: 1 },
        commands: { ...layoutOf("modern").commands, dock: "popout", order: 0 },
        details: { ...layoutOf("modern").details, dock: "hidden" },
      },
      "advanced.ui.chrome": "linux",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": false,
      "advanced.ui.iconSize": 16,
      "appearance.density": "comfortable",
      "appearance.style.icons": "outline",
      "appearance.style.radius": 12,
      "appearance.style.menu": "floating",
      "appearance.style.folderColor": "blue",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": false,
      "advanced.ui.windowControlsSide": "right",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "decimal",
      keys: LINUX_KEYS,
    },
  },
  {
    id: "kde",
    name: "KDE Plasma (Dolphin)",
    osGroup: "linux",
    era: "modern",
    description: "KDE Breeze styling inspired by Dolphin: clean cyan highlight framing, visible toolbar actions and status bar, Places sidebar, and Linux shortcuts.",
    recommendedFor: "KDE Plasma users who prefer Dolphin's crisp hairline borders and quick tools.",
    themes: { dark: "breeze-dark", light: "breeze-light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "appearance.layout": layoutOf("modern"),
      "advanced.ui.chrome": "kde",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 16,
      "appearance.density": "compact",
      "appearance.style.icons": "outline",
      "appearance.style.radius": 5,
      "appearance.style.menu": "outlined",
      "appearance.style.folderColor": "blue",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": true,
      "advanced.ui.windowControlsSide": "right",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "decimal",
      keys: LINUX_KEYS,
    },
  },
  {
    id: "xfce",
    name: "XFCE (Thunar)",
    osGroup: "linux",
    era: "classic",
    description: "Lightweight XFCE Thunar aesthetic: compact monochrome spacing, straight toolbar, fast response, status bar, and classic desktop Linux shortcuts.",
    recommendedFor: "XFCE and lightweight Linux desktop fans seeking speed and clarity.",
    themes: { dark: "xfce-dark", light: "xfce-light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "appearance.layout": layoutOf("classic"),
      "advanced.ui.chrome": "xfce",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": true,
      "advanced.ui.iconSize": 16,
      "appearance.density": "compact",
      "appearance.style.icons": "outline",
      "appearance.style.radius": 4,
      "appearance.style.menu": "flat",
      "appearance.style.folderColor": "blue",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": false,
      "advanced.ui.windowControlsSide": "right",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "decimal",
      keys: LINUX_KEYS,
    },
  },
  {
    id: "simplified",
    name: "Simplified",
    osGroup: "simple",
    description: "Barebones, calm layout separate from any OS: tabs, the directory bar, a clean left navigation bar (Home, Folders, Drives), and a streamlined content viewer.",
    recommendedFor: "Newcomers or anyone who wants only the essentials on screen.",
    themes: { dark: "dark", light: "light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "appearance.layout": layoutOf("simplified"),
      "advanced.ui.chrome": "simplified",
      "advanced.ui.animations": true,
      "advanced.ui.statusBar": false,
      "advanced.ui.iconSize": 16,
      "appearance.density": "comfortable",
      "appearance.style.icons": "fluent",
      "appearance.style.radius": 8,
      "appearance.style.menu": "solid",
      "appearance.style.folderColor": "classic",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": false,
      "appearance.showFrequent": false,
      "advanced.ui.windowControlsSide": "right",
      "advanced.files.singleClickOpen": false,
      "advanced.files.sizeUnits": "decimal",
      keys: {},
    },
  },
  // ---- Phones and tablets. The phone layout has no docks or window buttons, so these
  // ---- set the arrangement, colors, shapes and how items open, and nothing else.
  {
    id: "google",
    name: "Google",
    osGroup: "mobile",
    mobile: true,
    description: "Arranged like Files by Google: a rounded search bar on top, a Browse page with categories and storage, a bar along the bottom to switch pages, and a simple list with a menu button on every row. Material colors, pill-shaped buttons and large rounded sheets.",
    recommendedFor: "Pixel, Motorola, Nokia, OnePlus and most other Android phones.",
    themes: { dark: "material-dark", light: "material-light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "advanced.ui.chrome": "google",
      "advanced.ui.statusBar": false,
      "appearance.density": "comfortable",
      "appearance.style.icons": "outline",
      "appearance.style.radius": 16,
      "appearance.style.menu": "floating",
      "appearance.style.folderColor": "mono",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": false,
      "advanced.files.singleClickOpen": true,
      "advanced.files.sizeUnits": "decimal",
      keys: {},
    },
  },
  {
    id: "samsung",
    name: "Samsung",
    osGroup: "mobile",
    mobile: true,
    description: "Arranged like My Files on a Galaxy: a large title that leaves room for your thumb, categories as round colored buttons, storage and tools in rounded cards, the path across the top of every folder, and Move, Copy, Share and Delete along the bottom while you select. One UI colors and yellow folders.",
    recommendedFor: "Samsung Galaxy phones and tablets.",
    themes: { dark: "oneui-dark", light: "oneui-light" },
    start: { "appearance.viewLevel": 0 },
    patch: {
      "advanced.ui.chrome": "samsung",
      "advanced.ui.statusBar": false,
      "appearance.density": "comfortable",
      "appearance.style.icons": "bold",
      "appearance.style.radius": 22,
      "appearance.style.menu": "floating",
      "appearance.style.folderColor": "classic",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": false,
      "advanced.files.singleClickOpen": true,
      "advanced.files.sizeUnits": "decimal",
      keys: {},
    },
  },
  {
    id: "apple",
    name: "Apple",
    osGroup: "mobile",
    mobile: true,
    description: "Arranged like Files on an iPhone: a large Browse title with a search field, Locations and Favorites in grouped lists, Recents and Browse in a bar along the bottom, blue folders in a grid, a back button that names where you came from, and a round menu button for Select, New Folder, view and sorting.",
    recommendedFor: "iPhone and iPad.",
    themes: { dark: "ios-dark", light: "ios-light" },
    start: { "appearance.viewLevel": 3 },
    patch: {
      "advanced.ui.chrome": "apple",
      "advanced.ui.statusBar": false,
      "appearance.density": "comfortable",
      "appearance.style.icons": "thin",
      "appearance.style.radius": 12,
      "appearance.style.menu": "glass",
      "appearance.style.folderColor": "blue",
      "appearance.style.font": "ui",
      "appearance.showDetailsPane": false,
      "advanced.files.singleClickOpen": true,
      "advanced.files.sizeUnits": "decimal",
      keys: {},
    },
  },
];

/** The interface presets for the kind of device. */
export function uiPresetsFor(mobile: boolean): UiPreset[] {
  return UI_PRESETS.filter((p) => !!p.mobile === mobile);
}

/**
 * The interface preset that matches this device. On Android the maker decides between the
 * Samsung and the Google look; `maker` is the manufacturer's name when it is known.
 */
export function platformFor(os: string | undefined, maker?: string): Platform {
  if (os === "ios") return "apple";
  if (os === "android") return /samsung/i.test(maker ?? "") ? "samsung" : "google";
  return os === "macos" ? "macos" : os === "linux" ? "linux" : "windows";
}

/** The phone look that goes with a system when the phone layout is shown on a computer. */
export function mobilePlatformFor(os: string | undefined, maker?: string): Platform {
  if (os === "macos" || os === "ios") return "apple";
  return /samsung/i.test(maker ?? "") ? "samsung" : "google";
}

// ---------------------------------------------------------------------------
// Applying presets and working with profiles
// ---------------------------------------------------------------------------

export const RENDERING_LOCKED_KEYS = new Set([
  "performance.renderBackend",
  "performance.hardwareAcceleration",
  "performance.gpuRasterization",
  "performance.zeroCopy",
  "performance.vsync",
  "performance.processPriority",
]);

export const PRESET_CONTROLLED_KEYS = new Set(Object.keys(PERF_PRESETS[0].patch));

/** Whether a performance preset should skip `key` because the user locked it directly or via group lock. */
export function isSettingLocked(settings: Settings, key: string): boolean {
  if (key === "performance.backgroundMode" && settings.performance.backgroundLocked) return true;
  if (RENDERING_LOCKED_KEYS.has(key) && settings.performance.renderingLocked) return true;
  return (settings.performance.lockedKeys ?? []).includes(key);
}

/** Toggle the explicit per-setting preset lock (and handle group lock flags transparently). */
export function toggleSettingLock(settings: Settings, key: string): void {
  if (key === "performance.backgroundMode") {
    settings.performance.backgroundLocked = !settings.performance.backgroundLocked;
    return;
  }
  const current = new Set(settings.performance.lockedKeys ?? []);
  if (isSettingLocked(settings, key)) {
    if (RENDERING_LOCKED_KEYS.has(key) && settings.performance.renderingLocked) {
      // Unpin this one key while keeping the rest of the rendering settings locked.
      settings.performance.renderingLocked = false;
      for (const k of RENDERING_LOCKED_KEYS) {
        if (k !== key) current.add(k);
      }
    }
    current.delete(key);
  } else {
    current.add(key);
  }
  settings.performance.lockedKeys = [...current];
}

/** Apply a preset's patch to a settings object (mutates it). */
export function applyPatch(settings: Settings, patch: Patch): void {
  for (const [key, value] of Object.entries(patch)) {
    if (isSettingLocked(settings, key)) continue;
    if (key === "keys") settings.keys = { ...(value as Record<string, string>) };
    else setSetting(settings, key, structuredClone(value));
  }
}

/** Apply an interface preset, choosing the dark or light variant of its theme. */
export function applyUiPreset(settings: Settings, preset: UiPreset, systemDark: boolean): void {
  applyPatch(settings, preset.patch);
  if (preset.start) applyPatch(settings, preset.start);
  const current = settings.appearance.theme;
  const wantDark = current === "system" ? systemDark : !/light/i.test(current) && !["sepia", "rose", "solarized-light"].includes(current);
  settings.appearance.theme = wantDark ? preset.themes.dark : preset.themes.light;
  settings.appearance.accent = "#4cc2ff"; // let the theme's own accent show
}

/** JSON with object keys in a fixed order, so equal values compare equal however they were built or saved. */
function stable(v: unknown): string {
  return JSON.stringify(v, (_k, x) => (x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).sort(([a], [b]) => a.localeCompare(b))) : x));
}

/** Which of a preset's values differ from the current settings (empty means "already applied"). */
export function differences(settings: Settings, patch: Patch): string[] {
  return Object.entries(patch)
    .filter(([key, value]) => {
      if (isSettingLocked(settings, key)) return false;
      if (key === "keys") return stable(sorted(settings.keys ?? {})) !== stable(sorted(value as Record<string, string>));
      return stable(getSetting(settings, key)) !== stable(value);
    })
    .map(([key]) => key);
}

const sorted = (o: Record<string, string>) => Object.fromEntries(Object.entries(o).sort(([a], [b]) => a.localeCompare(b)));

/** The preset whose values all match the settings, if any (computer and phone presets alike). */
export function currentPerfPreset(settings: Settings): PerfPreset | undefined {
  return [...PERF_PRESETS, ...MOBILE_PERF_PRESETS].find((p) => differences(settings, p.patch).length === 0);
}

/** Everything that belongs in a profile: the settings without the profile bookkeeping. */
export function snapshotOf(settings: Settings): Record<string, unknown> {
  const copy = structuredClone(settings) as unknown as Record<string, unknown>;
  delete copy.profiles;
  delete copy.activeProfile;
  delete copy.setupDone;
  // The access token belongs to this computer, not to a profile or an export.
  if (isObject(copy.updates)) delete copy.updates.token;
  return copy;
}

const isObject = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);

function merge(into: Record<string, unknown>, from: Record<string, unknown>): void {
  for (const [k, v] of Object.entries(from)) {
    if (isObject(v) && isObject(into[k])) merge(into[k] as Record<string, unknown>, v);
    else into[k] = structuredClone(v);
  }
}

/** Apply a saved profile. Options added to the app since it was saved keep their current values. */
export function applyProfile(settings: Settings, profile: Profile): void {
  const target = settings as unknown as Record<string, unknown>;
  const { advanced, keys, ...rest } = profile.snapshot as { advanced?: Record<string, unknown>; keys?: Record<string, string> } & Record<string, unknown>;
  merge(target, rest);
  if (advanced) {
    // Where the pane was folded is about this window, not about a style of working.
    const local = Object.fromEntries(Object.entries(settings.advanced).filter(([k]) => k === "sidebar.folded"));
    settings.advanced = { ...structuredClone(advanced), ...local };
  }
  if (keys) settings.keys = { ...keys };
  settings.activeProfile = profile.id;
}

let nextProfileSeq = 0;

export function newProfile(settings: Settings, name: string, description = ""): Profile {
  nextProfileSeq = (nextProfileSeq + 1) % 1679616;
  const id = `p${Date.now().toString(36)}${nextProfileSeq.toString(36)}${Math.random().toString(36).slice(2, 6)}`;
  return { id, name: name.trim() || "My profile", description, builtIn: false, snapshot: snapshotOf(settings) };
}

/** "Uses at most 50% of the processor and 10% of memory", or that nothing is capped. */
export function capsText(p: PerfPreset): string {
  if (!p.caps.cpu && !p.caps.memory) return "No cap: it may use as much of the processor and memory as it needs.";
  return `Uses at most ${p.caps.cpu}% of the processor and ${p.caps.memory}% of memory (you can change both in Settings > Performance).`;
}
