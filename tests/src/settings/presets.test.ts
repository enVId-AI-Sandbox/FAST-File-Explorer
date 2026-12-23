import { describe, expect, it } from "vitest";
import type { Settings } from "../../../src/api";
import { ADVANCED } from "../../../src/settings/advanced";
import { KEY_COMMANDS } from "../../../src/settings/keys";
import {
  PERF_PRESETS,
  UI_PRESETS,
  applyPatch,
  applyProfile,
  applyUiPreset,
  currentPerfPreset,
  differences,
  isSettingLocked,
  newProfile,
  platformFor,
  recommendPerf,
  capsText,
  snapshotOf,
  toggleSettingLock,
} from "../../../src/settings/presets";
import { resolveLayout } from "../../../src/util/layout";
import { THEMES } from "../../../src/util/themes";
import { getSetting, SETTINGS } from "../../../src/settings/schema";

const blank = (): Settings =>
  ({
    general: { showHidden: false },
    appearance: { theme: "dark", accent: "#4cc2ff", density: "compact", hideNetworkAddress: true, layout: {}, style: { icons: "outline", radius: 8, menu: "glass", folderColor: "classic", font: "system" }, showDetailsPane: true },
    performance: { priority: "dynamic", maxThreads: 0, maxCacheMb: 256, maxCpuPercent: 0, maxMemoryPercent: 0, backgroundIndexing: true, indexDrives: true, lazyLoading: true, metadataCaching: true, thumbnails: true, thumbnailSize: 96, predictivePrefetch: true, reduceOnBattery: true, backgroundMode: "aggressive", backgroundLocked: false, keepRunningInBackground: false, renderBackend: "auto", hardwareAcceleration: true, gpuRasterization: true, zeroCopy: true, vsync: true, processPriority: "auto", renderingLocked: false, lockedKeys: [] },
    transfer: {},
    search: {},
    contextMenu: { hidden: [] },
    terminal: {},
    advanced: {},
    keys: {},
    customActions: [],
    userCommands: [],
    profiles: [],
    activeProfile: "",
    setupDone: false,
  }) as unknown as Settings;

describe("performance presets", () => {
  it("has the twelve named steps in order", () => {
    expect(PERF_PRESETS.map((p) => p.name)).toEqual([
      "Barebones", "Feather", "Reduced", "Acceptable", "Average", "Satisfactory", "Decent", "Performance", "Power", "Excelling", "Exceptional", "God-like",
    ]);
    for (const p of PERF_PRESETS) {
      expect(p.description.length).toBeGreaterThan(20);
      expect(p.recommendedFor.length).toBeGreaterThan(20);
    }
  });
  it("only sets real settings", () => {
    const known = new Set(ADVANCED.map((a) => `advanced.${a.key}`));
    for (const p of PERF_PRESETS) {
      for (const key of Object.keys(p.patch)) {
        if (key.startsWith("advanced.")) expect(known.has(key), `${p.id}: ${key}`).toBe(true);
        else expect(getSetting(blank(), key), `${p.id}: ${key}`).not.toBeUndefined();
      }
    }
  });
  it("never enables keepRunningInBackground automatically in any preset", () => {
    for (const p of PERF_PRESETS) {
      expect((p.patch as Record<string, unknown>)["performance.keepRunningInBackground"]).toBeUndefined();
      const s = blank();
      applyPatch(s, p.patch);
      expect(s.performance.keepRunningInBackground).toBe(false);
    }
  });
  it("sets the background saver, unless the person chose their own", () => {
    const s = blank();
    applyPatch(s, PERF_PRESETS[0].patch);
    expect(s.performance.backgroundMode).toBe("aggressive");
    applyPatch(s, PERF_PRESETS[PERF_PRESETS.length - 1].patch);
    expect(s.performance.backgroundMode).toBe("gentle");
    s.performance.backgroundMode = "off";
    s.performance.backgroundLocked = true;
    applyPatch(s, PERF_PRESETS[0].patch);
    expect(s.performance.backgroundMode, "kept").toBe("off");
    expect(differences(s, { "performance.backgroundMode": "aggressive" })).toEqual([]);
    s.performance.backgroundLocked = false;
    applyPatch(s, PERF_PRESETS[0].patch);
    expect(s.performance.backgroundMode).toBe("aggressive");
  });
  it("grows the cache and thread limit step by step", () => {
    const caches = PERF_PRESETS.slice(0, -1).map((p) => p.patch["performance.maxCacheMb"] as number);
    expect([...caches].sort((a, b) => a - b)).toEqual(caches);
    const threads = PERF_PRESETS.slice(0, -1).map((p) => p.patch["performance.maxThreads"] as number);
    expect([...threads].sort((a, b) => a - b)).toEqual(threads);
  });
  it("caps what each step may use, growing step by step, and God-like has no cap", () => {
    const capped = PERF_PRESETS.slice(0, -1);
    for (const key of ["performance.maxCpuPercent", "performance.maxMemoryPercent"]) {
      const v = capped.map((p) => p.patch[key] as number);
      expect(v.every((x) => x > 0 && x <= 100), key).toBe(true);
      expect([...v].sort((a, b) => a - b), key).toEqual(v);
    }
    const god = PERF_PRESETS[PERF_PRESETS.length - 1];
    expect(god.id).toBe("godlike");
    expect(god.patch["performance.maxCpuPercent"]).toBe(0);
    expect(god.patch["performance.maxMemoryPercent"]).toBe(0);
    expect(god.patch["performance.maxCacheMb"]).toBe(0);
    expect(god.patch["performance.maxThreads"]).toBe(0);
    expect(god.patch["performance.vsync"]).toBe(false);
    expect(god.patch["performance.processPriority"]).toBe("high");
    expect(god.patch["advanced.perf.overscanRows"]).toBe(80);
    expect(god.patch["advanced.perf.thumbDelayMs"]).toBe(0);
    expect(god.patch["advanced.thumbs.prewarmImages"]).toBe("on");
    expect(capsText(god)).toMatch(/No cap/);
    expect(capsText(PERF_PRESETS[4])).toMatch(/50%.*10%/);
  });
  it("keeps locked rendering settings and custom lockedKeys untouched when presets change", () => {
    const s = blank();
    s.performance.renderBackend = "vulkan";
    s.performance.vsync = true;
    s.performance.renderingLocked = true;
    toggleSettingLock(s, "performance.maxThreads");
    s.performance.maxThreads = 12;
    applyPatch(s, PERF_PRESETS[PERF_PRESETS.length - 1].patch);
    expect(s.performance.renderBackend).toBe("vulkan");
    expect(s.performance.vsync).toBe(true);
    expect(s.performance.maxThreads).toBe(12);
    expect(isSettingLocked(s, "performance.renderBackend")).toBe(true);
    expect(differences(s, { "performance.renderBackend": "auto", "performance.maxThreads": 0 })).toEqual([]);
    s.performance.renderingLocked = false;
    toggleSettingLock(s, "performance.maxThreads");
    applyPatch(s, PERF_PRESETS[PERF_PRESETS.length - 1].patch);
    expect(s.performance.renderBackend).toBe("auto");
    expect(s.performance.vsync).toBe(false);
    expect(s.performance.maxThreads).toBe(0);
  });
  it("recommends by memory and cores, and two steps lower for laptops", () => {
    expect(recommendPerf(1024, 1, false).id).toBe("barebones");
    expect(recommendPerf(16 * 1024, 8, false).id).toBe("performance");
    expect(recommendPerf(16 * 1024, 8, true).id).toBe("satisfactory");
    expect(recommendPerf(128 * 1024, 64, false).id).toBe("godlike");
    expect(recommendPerf(128 * 1024, 4, false).id).not.toBe("godlike"); // cores limit it too
    expect(["decent", "satisfactory", "average"]).toContain(recommendPerf(256 * 1024, 64, true).id);
  });
  it("is recognized once applied", () => {
    const s = blank();
    expect(currentPerfPreset(s)).toBeUndefined();
    applyPatch(s, PERF_PRESETS[4].patch);
    expect(currentPerfPreset(s)?.id).toBe("average");
    s.performance.maxThreads = 3;
    expect(currentPerfPreset(s)).toBeUndefined();
  });
});

describe("interface presets", () => {
  it("covers the platforms and phone looks with real themes and shortcut ids", () => {
    expect(UI_PRESETS.map((p) => p.id)).toEqual([
      "windows",
      "windows10",
      "win7",
      "winxp",
      "win95",
      "mac-glass",
      "macos",
      "mac-classic",
      "linux",
      "kde",
      "xfce",
      "simplified",
      "google",
      "samsung",
      "apple",
    ]);
    expect(UI_PRESETS.find((p) => p.id === "windows")?.name).toBe("Windows 11");
    expect(UI_PRESETS.find((p) => p.id === "windows10")?.name).toBe("Windows 10");
    const ids = new Set(THEMES.map((t) => t.id));
    const commands = new Set(KEY_COMMANDS.map((k) => k.id));
    for (const p of UI_PRESETS) {
      expect(ids.has(p.themes.dark) && ids.has(p.themes.light)).toBe(true);
      for (const id of Object.keys((p.patch.keys as Record<string, string>) ?? {})) expect(commands.has(id), `${p.id}: ${id}`).toBe(true);
    }
  });
  it("applies the dark or light variant and swaps shortcuts", () => {
    const s = blank();
    const byId = (id: string) => UI_PRESETS.find((p) => p.id === id)!;
    applyUiPreset(s, byId("macos"), true);
    expect(s.appearance.theme).toBe("mac-dark");
    expect(s.keys.rename).toBe("Enter");
    expect(s.advanced["ui.windowControlsSide"]).toBe("left");
    applyUiPreset(s, byId("windows"), false);
    expect(s.keys).toEqual({});
    expect(s.appearance.style.icons).toBe("fluent");
    expect(s.appearance.theme).toBe("win11-dark");
    expect(differences(s, byId("windows").patch)).toEqual([]);
    s.appearance.theme = "system";
    applyUiPreset(s, byId("windows10"), false);
    expect(s.appearance.theme).toBe("win10-light");
    expect(s.appearance.style.icons).toBe("outline");
    expect(s.appearance.style.radius).toBeLessThanOrEqual(2);
    expect(s.appearance.density).toBe("compact");
    expect(s.advanced["ui.iconSize"]).toBe(20);
    const win10Layout = resolveLayout(s.appearance.layout);
    expect(win10Layout.commands.order).toBeLessThan(win10Layout.address.order);
    expect(differences(s, byId("windows10").patch)).toEqual([]);
  });
  it("recognizes an applied preset even when saved keys come back in another order", () => {
    const s = blank();
    const linux = UI_PRESETS.find((p) => p.id === "linux")!;
    applyUiPreset(s, linux, true);
    // The backend returns object keys alphabetically.
    const sortDeep = (o: unknown): unknown => (o && typeof o === "object" && !Array.isArray(o) ? Object.fromEntries(Object.entries(o).sort(([a], [b]) => b.localeCompare(a)).map(([k, v]) => [k, sortDeep(v)])) : o);
    s.appearance.layout = sortDeep(s.appearance.layout);
    expect(differences(s, linux.patch)).toEqual([]);
  });
  it("gives no two shortcuts the same key within a preset", () => {
    for (const p of UI_PRESETS) {
      // Space is shared by Quick look and ticking a box on purpose, and the split view's own keys (F5, Tab) win in a pane.
      const own = KEY_COMMANDS.filter((k) => k.scope !== "panes" && k.id !== "toggleCheck");
      const keys = { ...Object.fromEntries(own.map((k) => [k.id, k.default])), ...((p.patch.keys as Record<string, string>) ?? {}) };
      const seen = new Map<string, string>();
      for (const [id, combo] of Object.entries(keys)) {
        if (!combo) continue;
        expect(seen.has(combo), `${p.id}: ${id} and ${seen.get(combo)} both use ${combo}`).toBe(false);
        seen.set(combo, id);
      }
    }
  });
  it("picks the style that matches the operating system", () => {
    expect(platformFor("macos")).toBe("macos");
    expect(platformFor("linux")).toBe("linux");
    expect(platformFor("windows")).toBe("windows");
    expect(platformFor(undefined)).toBe("windows");
  });
  it("groups desktop interface presets by OS and references real themes and chrome options", () => {
    const themeIds = new Set(THEMES.map((t) => t.id));
    const chromeDef = ADVANCED.find((a) => a.key === "ui.chrome")!;
    const chromeOpts = new Set(
      chromeDef.control.type === "select" ? chromeDef.control.options.map((o) => o.value) : [],
    );
    const desktopGroups = new Set<string>();
    for (const p of UI_PRESETS) {
      expect(themeIds.has(p.themes.dark), `${p.id} dark theme`).toBe(true);
      expect(themeIds.has(p.themes.light), `${p.id} light theme`).toBe(true);
      expect(chromeOpts.has(String(p.patch["advanced.ui.chrome"])), `${p.id} chrome`).toBe(true);
      expect(p.osGroup).toBeTruthy();
      if (!p.mobile) desktopGroups.add(p.osGroup);
    }
    expect([...desktopGroups].sort()).toEqual(["linux", "macos", "simple", "windows"]);
  });
});

describe("profiles", () => {
  it("round-trips settings and leaves the profile list out of a snapshot", () => {
    const s = blank();
    s.appearance.theme = "nord";
    s.advanced = { "ui.zebra": true };
    const p = newProfile(s, "Work");
    expect(p.snapshot).not.toHaveProperty("profiles");
    expect(p.snapshot).not.toHaveProperty("setupDone");
    const other = blank();
    other.appearance.theme = "light";
    other.advanced = { "sidebar.folded": "x" };
    applyProfile(other, p);
    expect(other.appearance.theme).toBe("nord");
    expect(other.advanced["ui.zebra"]).toBe(true);
    expect(other.advanced["sidebar.folded"]).toBe("x"); // window-local state survives
    expect(other.activeProfile).toBe(p.id);
    expect(other.profiles).toEqual([]);
  });
  it("exposes ultra-compact density and customizable alternating folder/row colors off by default", () => {
    const s = blank();
    const densityDef = SETTINGS.find((d) => d.key === "appearance.density");
    expect(densityDef?.control.type).toBe("select");
    if (densityDef?.control.type === "select") {
      expect(densityDef.control.options.map((o) => o.value)).toEqual(["ultraCompact", "compact", "comfortable"]);
    }
    const zebraDef = SETTINGS.find((d) => d.key === "advanced.ui.zebra");
    expect(zebraDef?.alsoIn).toContain("Themes");
    expect(getSetting(s, "advanced.ui.zebra")).toBe(false);
    expect(getSetting(s, "advanced.ui.zebraScope")).toBe("all");
    expect(getSetting(s, "advanced.ui.zebraAutoColor")).toBe(true);
    expect(getSetting(s, "advanced.ui.zebraOpacity")).toBe(4);
    expect(getSetting(s, "appearance.density")).toBe("compact");
  });
  it("keeps an unlimited number with distinct ids", () => {
    const s = blank();
    const ids = new Set(Array.from({ length: 200 }, (_, i) => newProfile(s, `P${i}`).id));
    expect(ids.size).toBe(200);
    expect(snapshotOf(s)).not.toBe(s);
  });
  it("strips background watchers, shell prefetch, folder-fill probing, and deep caches in Barebones", () => {
    const s = blank();
    const bare = PERF_PRESETS.find((p) => p.id === "barebones")!;
    applyPatch(s, bare.patch);
    expect(s.performance.maxCacheMb).toBe(4);
    expect(s.advanced["perf.overscanRows"]).toBe(1);
    expect(s.advanced["cache.memoryDepth"]).toBe(0);
    expect(s.advanced["cache.tempMaxFolders"]).toBe(4);
    expect(s.advanced["cache.thumbnailsMaxMb"]).toBe(0);
    expect(s.advanced["perf.uiUnload"]).toBe("aggressive");
    expect(s.advanced["perf.shellMenuCache"]).toBe("off");
    expect(s.advanced["perf.shellMenuPrefetch"]).toBe("off");
    expect(s.advanced["files.folderFill"]).toBe("off");
    expect(s.advanced["live.enabled"]).toBe(false);

    // Stepping back up to Average restores normal interactive helpers automatically.
    const avg = PERF_PRESETS.find((p) => p.id === "average")!;
    applyPatch(s, avg.patch);
    expect(s.advanced["live.enabled"]).toBe(true);
    expect(s.advanced["files.folderFill"]).toBe("files");
    expect(s.advanced["perf.shellMenuCache"]).toBe("auto");
  });
});
