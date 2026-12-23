import { describe, expect, it } from "vitest";
import { ADVANCED } from "../../src/settings/advanced";
import { OS_GROUPS, UI_PRESETS, applyUiPreset } from "../../src/settings/presets";
import type { Settings } from "../../src/api";
import { resolveLayout } from "../../src/util/layout";
import { isSimplifiedSidebarSection } from "../../src/components/Chrome";

function makeBlankSettings(): Settings {
  return {
    setupDone: false,
    activeProfile: null,
    profiles: [],
    general: { showHidden: false, showSystem: false, startPath: "home", confirmDelete: true },
    appearance: {
      theme: "system",
      accent: "#4cc2ff",
      fontSize: 13,
      density: "comfortable",
      showDetailsPane: true,
      viewLevel: 0,
      sidebarWidth: 220,
      sidebarCollapsed: false,
      showFrequent: true,
      showPinned: true,
      showDrives: true,
      showDriveSpace: false,
      sidebarDriveSpace: false,
      showLocalDrives: true,
      showNetworkDrives: true,
      hideNetworkAddress: false,
      driveNames: {},
      layout: undefined,
      style: { icons: "fluent", radius: 8, menu: "glass", folderColor: "classic", font: "ui" },
    },
    transfer: {
      defaultConflict: "ask",
      largeFileThresholdMb: 8,
      maxParallel: 0,
      method: "auto",
      preserveTimestamps: true,
      defaultPriority: "normal",
    },
    performance: {
      priority: "balanced",
      ioThreads: 4,
      indexThreads: 2,
      thumbnailSize: 256,
      searchThreads: 2,
      backgroundLocked: false,
      renderingLocked: false,
      lockedKeys: [],
    },
    shortcuts: [],
    columns: ["name", "size", "modified", "type"],
    folderColumns: {},
    columnSet: ["name", "size", "modified", "type"],
    folderViews: {},
    view: {},
    keys: {},
    advanced: Object.fromEntries(ADVANCED.map((a) => [a.key, a.default])),
  } as unknown as Settings;
}

describe("Simplified barebones start layout", () => {
  it("lives in its own 'simple' group separate from Windows, macOS, and Linux OS groups", () => {
    const simplified = UI_PRESETS.find((p) => p.id === "simplified");
    expect(simplified).toBeDefined();
    expect(simplified!.osGroup).toBe("simple");
    expect(simplified!.mobile).toBeFalsy();
    expect(OS_GROUPS.map((g) => g.id)).toContain("simple");
  });

  it("applies barebones layout: tabs + directory bar + left sidebar, no command bar or details pane or status bar", () => {
    const s = makeBlankSettings();
    const preset = UI_PRESETS.find((p) => p.id === "simplified")!;
    applyUiPreset(s, preset, true);

    const layout = resolveLayout(s.appearance.layout);
    expect(layout.tabs.dock).toBe("top");
    expect(layout.address.dock).toBe("top");
    expect(layout.sidebar.dock).toBe("left");
    expect(layout.commands.dock).toBe("hidden");
    expect(layout.details.dock).toBe("hidden");
    expect(s.appearance.showDetailsPane).toBe(false);
    expect(s.appearance.showFrequent).toBe(false);
    expect(s.advanced["ui.chrome"]).toBe("simplified");
    expect(s.advanced["ui.statusBar"]).toBe(false);
  });

  it("keeps only pinned folders and drives sections in Simplified Sidebar and renders barebones option in Setup", async () => {
    expect(isSimplifiedSidebarSection("pinned")).toBe(true);
    expect(isSimplifiedSidebarSection("drives")).toBe(true);
    expect(isSimplifiedSidebarSection("frequent")).toBe(false);
    expect(isSimplifiedSidebarSection("recents")).toBe(false);

    const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
      readFileSync: (p: URL, enc: string) => string;
    };
    const setupSrc = readFileSync(new URL("../../src/components/Setup.tsx", import.meta.url), "utf8");
    const appSrc = readFileSync(new URL("../../src/App.tsx", import.meta.url), "utf8");
    expect(setupSrc).toContain('pickUi("simplified")');
    expect(appSrc).toContain('if (chrome === "simplified")');
    expect(appSrc).toContain('<Toolbar parts={["nav", "address"]}');
    expect(appSrc).toContain("showSettings");
    expect(appSrc).toContain('only={["view", "sort", "share", "settings", "more"]}');
  });
});
