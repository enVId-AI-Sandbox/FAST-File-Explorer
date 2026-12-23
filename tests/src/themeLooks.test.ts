import { describe, expect, it } from "vitest";
import { ADVANCED } from "../../src/settings/advanced";
import { UI_PRESETS, applyUiPreset } from "../../src/settings/presets";
import type { Settings } from "../../src/api";
import { asChrome, isWindowsChrome, SIDE_NAMES } from "../../src/util/chrome";
import { resolveLayout } from "../../src/util/layout";

const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
  readFileSync: (p: URL, enc: string) => string;
};
const shellCss = readFileSync(new URL("../../src/styles/shell.css", import.meta.url), "utf8");
const tokensCss = readFileSync(new URL("../../src/styles/tokens.css", import.meta.url), "utf8");
const appSrc = readFileSync(new URL("../../src/App.tsx", import.meta.url), "utf8");

function makeBlankSettings(): Settings {
  return {
    setupDone: true,
    activeProfile: null,
    profiles: [],
    general: { showHidden: false, showSystem: false, startPath: "home", confirmDelete: true },
    appearance: {
      theme: "system",
      accent: "#4cc2ff",
      fontSize: 13,
      density: "comfortable",
      showDetailsPane: false,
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
    columnSet: { order: ["name", "size", "modified", "type"], widths: {} },
    folderViews: {},
    view: {},
    keys: {},
    advanced: Object.fromEntries(ADVANCED.map((a) => [a.key, a.default])),
  } as unknown as Settings;
}

describe("Windows 7 Aero, Windows 95 Classic, and macOS Liquid Glass looks", () => {
  it("provides authentic Windows 7 Aero preset, themes, bottom details pane, and Aero glass CSS", () => {
    expect(asChrome("win7")).toBe("win7");
    expect(isWindowsChrome("win7")).toBe(true);
    expect(SIDE_NAMES.win7).toEqual({ Pinned: "Favorites", Drives: "Computer", Servers: "Network" });

    const s = makeBlankSettings();
    const win7 = UI_PRESETS.find((p) => p.id === "win7")!;
    applyUiPreset(s, win7, false);
    expect(s.appearance.theme).toBe("win7-light");
    expect(s.appearance.showDetailsPane).toBe(true);
    expect(resolveLayout(s.appearance.layout).details.dock).toBe("bottom");

    expect(tokensCss).toContain(':root[data-theme="win7-light"]');
    expect(tokensCss).toContain(':root[data-theme="win7-dark"]');
    expect(shellCss).toContain(':root[data-chrome="win7"] .toolbar .nav-buttons button:first-child');
    expect(shellCss).toContain("backdrop-filter: blur(10px) saturate(1.25)");
  });

  it("enforces authentic Windows 95 Classic 0px corners, zero blur, navy header, and 3D bevels", () => {
    expect(tokensCss).toMatch(/:root\[data-theme="win95-light"\][\s\S]*--bg:\s*#c0c0c0/);
    expect(tokensCss).toMatch(/:root\[data-theme="win95-light"\][\s\S]*--accent:\s*#000080/);
    expect(shellCss).toContain(':root[data-chrome="win95"] .title-bar');
    expect(shellCss).toContain("backdrop-filter: none !important;");
    expect(shellCss).toContain("border-radius: 0 !important;");
  });

  it("wires macOS Liquid Glass Finder toolbar, bottom pathbar, deep blur, and floating capsule sidebar", () => {
    expect(appSrc).toContain('chrome === "macos" || chrome === "mac-glass"');
    expect(appSrc).toContain('{(chrome === "macos" || chrome === "mac-glass") && loc.kind === "folder" && <Toolbar parts={["address"]} />}');
    expect(shellCss).toContain(':root[data-chrome="mac-glass"] .sidebar-wrap');
    expect(shellCss).toContain("blur(12px) saturate(1.35)");
  });
});
