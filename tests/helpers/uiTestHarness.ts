import { renderToStaticMarkup } from "react-dom/server";
import type { ReactElement } from "react";
import { expect, vi } from "vitest";
import { api, type AppInfo, type Drive, type Settings } from "../../src/api";
import { useStore } from "../../src/store";
import { DEFAULT_LAYOUT } from "../../src/util/layout";
import { assertMemoryCeiling, assertPerformanceTarget, runStrict } from "./strictHarness";

/** Builds a strictly-typed default `Settings` fixture with zero missing keys. */
export function makeTestSettings(overrides: Partial<Settings> = {}): Settings {
  return {
    general: {
      showHidden: false,
      showExtensions: true,
      openSearchResultInNewTab: false,
      restoreSession: true,
      confirmDelete: true,
      deleteToTrash: true,
      startPage: "home",
      foldersFirst: true,
      nativeProperties: true,
      shellExtras: true,
      liveRefresh: true,
    },
    appearance: {
      theme: "dark",
      accent: "#60cdff",
      density: "compact",
      customCss: "",
      driveChart: "bar",
      driveMetric: "used",
      showDetailsPane: true,
      viewLevel: 0,
      sidebarWidth: 232,
      sidebarCollapsed: false,
      showFrequent: true,
      showPinned: true,
      showDrives: true,
      showDriveSpace: true,
      sidebarDriveSpace: false,
      showLocalDrives: true,
      showNetworkDrives: true,
      hideNetworkAddress: true,
      driveNames: {},
      layout: structuredClone(DEFAULT_LAYOUT),
      style: {
        font: "",
        fontSize: 13,
        menu: "glass",
        icons: "outline",
        folderColor: "classic",
        background: "plain",
        backgroundImage: "",
        radius: 8,
        enabledSheets: [],
      },
    },
    performance: {
      priority: "dynamic",
      maxThreads: 0,
      maxCacheMb: 256,
      maxCpuPercent: 0,
      maxMemoryPercent: 0,
      backgroundIndexing: true,
      indexDrives: true,
      lazyLoading: true,
      metadataCaching: true,
      thumbnails: true,
      thumbnailSize: 192,
      predictivePrefetch: true,
      reduceOnBattery: true,
      backgroundMode: "gentle",
      backgroundLocked: false,
      keepRunningInBackground: false,
      renderBackend: "auto",
      hardwareAcceleration: true,
      gpuRasterization: true,
      zeroCopy: true,
      vsync: true,
      processPriority: "auto",
      renderingLocked: false,
      lockedKeys: [],
    },
    updates: {
      enabled: true,
      checkOnOpen: true,
      background: false,
      checkHours: 24,
      autoDownload: false,
      notify: true,
      includeUnreleased: false,
      repo: "enVId-tech/file-explorer",
      branch: "main",
      token: "",
      allowMobileData: false,
    },
    transfer: {
      conflict: "ask",
      preserveTimestamps: true,
      largeFileThresholdMb: 8,
      maxParallel: 0,
      rememberDeviceSpeeds: true,
      historyLimit: 500,
      maxSpeedKb: 0,
      targetSpeedKb: 0,
      maxMinutes: 0,
      onTimeLimit: "pause",
      periodCapMb: 0,
      periodMinutes: 60,
      onPeriodLimit: "pause",
      defaultPriority: "normal",
      maxActive: 2,
      sameDiskTurns: true,
      method: "auto",
      tryOtherMethods: true,
      progressIntervalMs: 100,
    },
    search: { limit: 200, includeHidden: false, scopeToCurrentFolder: false },
    contextMenu: { hidden: [] },
    terminal: {
      windowsShell: "cmd",
      linuxTerminal: "",
      macTerminal: "Terminal",
      startupCommand: "",
      customCommand: "",
      windowsProfile: "",
      shellProgram: "",
      newTab: false,
      useSelectedFolder: true,
      defaultFolder: "here",
    },
    advanced: {
      "notify.enabled": true,
      "notify.position": "bottom-right",
      "notify.mode": "popup",
      "notify.size": "normal",
      "notify.seconds": 5,
      "notify.maxPopups": 3,
      "notify.showBadge": true,
    },
    keys: {},
    customActions: [],
    userCommands: [],
    profiles: [],
    activeProfile: "",
    setupDone: true,
    rememberSshLogins: false,
    rememberSshPassphrase: false,
    macAccess: { asked: false, off: [] },
    ...overrides,
  };
}

/** Builds a strictly-typed `AppInfo` fixture across Windows, macOS, Linux, or Android. */
export function makeTestAppInfo(os: "windows" | "macos" | "linux" | "android" = "windows"): AppInfo {
  const isWin = os === "windows";
  return {
    os,
    version: "44.10.0",
    separator: isWin ? "\\" : "/",
    home: isWin ? "C:\\Users\\test" : "/home/test",
    budget: {
      tier: os === "android" ? "saver" : "full",
      ioThreads: os === "android" ? 2 : 8,
      indexThreads: 4,
      thumbThreads: 4,
      slowThumbThreads: 2,
      cacheMb: 256,
      indexMaxEntries: 500_000,
      listingCacheDirs: 128,
      listingCacheRamMb: 32,
      backgroundIndexing: os !== "android",
      prefetch: os !== "android",
      thumbnails: true,
      progressMs: 100,
      prewarmLimit: 64,
      prewarmImages: os !== "android",
      prefetchLimit: 64,
      folderFillLimit: 64,
      dirBatchMax: 64,
      intensity: os === "android" ? 30 : 90,
      background: false,
    },
    system: {
      cpus: 16,
      totalRamMb: 32768,
      availableRamMb: 16384,
      onBattery: os === "android",
      batteryPercent: os === "android" ? 80 : null,
    },
    index: {
      state: "ready",
      entries: 1200,
      memoryBytes: 256_000,
      builtAt: 1_700_000_000,
      truncated: false,
      roots: [isWin ? "C:\\" : "/"],
      drivesReady: 1,
      drivesTotal: 1,
    },
    thumbnailTypes: ["png", "jpg", "mp4", "pdf"],
    rendering: {
      requestedBackend: "auto",
      activeBackend: isWin ? "directx12" : "opengl",
      launchBackend: "auto",
      restartRequired: false,
      hardwareAcceleration: true,
      gpuRasterization: true,
      zeroCopy: true,
      vsync: true,
      availableBackends: ["auto", "software"],
      adapters: ["Test GPU"],
      launchArgs: "",
    },
  };
}

export const SAMPLE_DRIVES: Drive[] = [
  {
    name: "Local Disk",
    mount: "C:\\",
    fs: "NTFS",
    total: 1_000_000_000_000,
    available: 400_000_000_000,
    media: "ssd",
    removable: false,
    readOnly: false,
    online: true,
    remote: null,
  },
  {
    name: "NAS Media",
    mount: "Z:\\",
    fs: "SMB",
    total: 4_000_000_000_000,
    available: 1_200_000_000_000,
    media: "network",
    removable: false,
    readOnly: false,
    online: true,
    remote: "\\\\nas.local\\media",
  },
];

/** Installs clean DOM/storage/API stubs for rendering React UI components in Node Vitest. */
export function setupUiTestEnv(os: "windows" | "macos" | "linux" | "android" = "windows"): void {
  const storageMap = new Map<string, string>();
  const storageStub = {
    getItem: (k: string) => storageMap.get(k) ?? null,
    setItem: (k: string, v: string) => void storageMap.set(k, v),
    removeItem: (k: string) => void storageMap.delete(k),
    clear: () => storageMap.clear(),
  };

  const makeEl = (): Record<string, unknown> => ({
    style: { setProperty: () => {}, removeProperty: () => {}, getPropertyValue: () => "", zoom: "" },
    dataset: {},
    classList: { add: () => {}, remove: () => {}, toggle: () => {}, contains: () => false },
    setAttribute: () => {},
    removeAttribute: () => {},
    getAttribute: () => null,
    appendChild: () => {},
    removeChild: () => {},
    focus: () => {},
    blur: () => {},
    scrollIntoView: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 40, width: 200, height: 40, x: 0, y: 0 }),
    contains: () => false,
    querySelector: () => null,
    querySelectorAll: () => [],
  });

  const docStub = {
    documentElement: makeEl(),
    head: makeEl(),
    body: makeEl(),
    activeElement: null,
    visibilityState: "visible",
    hidden: false,
    createElement: () => makeEl(),
    getElementById: () => null,
    querySelector: () => null,
    querySelectorAll: () => [],
    elementsFromPoint: () => [],
    addEventListener: () => {},
    removeEventListener: () => {},
  };

  const winStub = {
    innerWidth: os === "android" ? 412 : 1280,
    innerHeight: os === "android" ? 915 : 800,
    devicePixelRatio: 1,
    location: { search: "", pathname: "/" },
    navigator: {
      onLine: true,
      language: "en-US",
      languages: ["en-US", "en"],
      userAgent: os === "android" ? "Mozilla/5.0 (Linux; Android 14)" : "Mozilla/5.0",
      clipboard: { writeText: async () => {}, readText: async () => "" },
    },
    matchMedia: (query: string) => ({
      matches: query.includes("dark"),
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    }),
    addEventListener: () => {},
    removeEventListener: () => {},
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    requestAnimationFrame: (cb: (t: number) => void) => setTimeout(() => cb(Date.now()), 0) as unknown as number,
    cancelAnimationFrame: (id: number) => clearTimeout(id as unknown as ReturnType<typeof setTimeout>),
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
  };

  vi.stubGlobal("localStorage", storageStub);
  vi.stubGlobal("document", docStub);
  vi.stubGlobal("window", winStub);
  vi.stubGlobal("navigator", winStub.navigator);
  vi.stubGlobal("matchMedia", winStub.matchMedia);
  vi.stubGlobal("requestAnimationFrame", winStub.requestAnimationFrame);
  vi.stubGlobal("cancelAnimationFrame", winStub.cancelAnimationFrame);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.stubGlobal(
    "DOMRect",
    class {
      left: number;
      top: number;
      right: number;
      bottom: number;
      width: number;
      height: number;
      x: number;
      y: number;
      constructor(x = 0, y = 0, width = 100, height = 32) {
        this.x = x;
        this.y = y;
        this.left = x;
        this.top = y;
        this.width = width;
        this.height = height;
        this.right = x + width;
        this.bottom = y + height;
      }
    },
  );

  // Stub all invoke-backed methods on `api` so SSR rendering or passive effects never touch missing Tauri IPC.
  const apiRecord = api as unknown as Record<string, (...args: unknown[]) => unknown>;
  for (const key of Object.keys(api)) {
    if (typeof apiRecord[key] === "function") {
      vi.spyOn(apiRecord, key).mockImplementation(() => Promise.resolve([]));
    }
  }
  vi.spyOn(api, "updateCheck").mockResolvedValue({
    status: "current",
    version: "44.10.0",
    sha: null,
    latest: null,
    ready: null,
    message: "",
    tokenSet: false,
    lastCheck: 0,
  });
  vi.spyOn(api, "accessStatus").mockResolvedValue({
    applies: os === "macos",
    fullAccess: false,
    appPath: "/Applications/FAST File Explorer.app",
    categories: [{ id: "desktop", label: "Desktop", where: "~/Desktop" }],
    problem: null,
    identity: "stable",
  });
  vi.spyOn(api, "defaultFmStatus").mockResolvedValue({
    supported: true,
    active: false,
    previous: null,
    detail: "Explorer handles folders",
    limits: [],
  });
  vi.spyOn(api, "locksList").mockResolvedValue({ hasMain: false, locks: [] });
  vi.spyOn(api, "sshCredentialsStatus").mockResolvedValue({ count: 0, withPassphrase: 0 });
  vi.spyOn(api, "activityLog").mockResolvedValue({ events: [], active: [], lastSeq: 0, folder: "" });
  vi.spyOn(api, "getDataLimitsStatus").mockResolvedValue({
    window: { enabled: false, capBytes: 0, windowSecs: 3600, pauseWhenFull: true, usedBytes: 0, remainingBytes: 0 },
    maxSpeedKb: 0,
    targetSpeedKb: 0,
    bgReadLimitKb: 0,
  });

  const info = makeTestAppInfo(os);
  const settings = makeTestSettings();
  const homeLoc = os === "windows" ? "C:\\Users\\test" : "/home/test";
  useStore.setState({
    ready: true,
    info,
    settings,
    budget: info.budget,
    indexStatus: info.index,
    tabs: [
      { id: "tab-1", location: homeLoc, groupId: null, history: [homeLoc], historyIndex: 0 },
      { id: "tab-2", location: "fast://home", groupId: null, history: ["fast://home"], historyIndex: 0 },
    ],
    activeTab: "tab-1",
    groups: [],
    closedTabs: [],
    pins: [{ path: homeLoc, label: "Home", builtin: true, isFile: false }],
    recent: [{ path: homeLoc, isDir: true, at: 1_700_000_000_000 }],
    frequent: [homeLoc],
    places: [{ label: "Home", path: homeLoc }, { label: "Downloads", path: `${homeLoc}${info.separator}Downloads` }],
    drives: SAMPLE_DRIVES,
    drivesLoaded: true,
    drivesFresh: true,
    devices: [],
    devicesLoaded: true,
    servers: [],
    selection: [],
    transfers: {},
    deletes: {},
    finished: {},
    queuedJobs: {},
    shown: {},
    notices: [],
    unreadNotices: 0,
    noticesOpen: false,
    toast: null,
    dialog: null,
    picker: null,
    viewer: null,
    tools: null,
    todoFor: null,
    properties: null,
    permissionsFor: null,
    batchRename: null,
    connect: null,
    signIn: null,
    shareFor: null,
    layoutEdit: false,
    popout: null,
    goToOpen: false,
    paletteOpen: false,
    quickSearchOpen: false,
    settingsOpen: false,
    tasksOpen: false,
    metricsOpen: false,
    setupOpen: false,
  });
}

export function teardownUiTestEnv(): void {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
}

export interface RenderCheckOpts {
  maxMs?: number;
  repeats?: number;
  maxHeapMb?: number;
  allowEmpty?: boolean;
  mustContain?: string[];
}

/**
 * Strictly renders a typed React UI element via `renderToStaticMarkup`, verifying:
 * - zero throws / panics
 * - strict render time ceiling (`maxMs`)
 * - bounded heap memory across repeated mounts (`repeats` / `maxHeapMb`)
 * - non-empty expected DOM markup assertions (`mustContain`)
 */
export function assertUiRender(
  label: string,
  buildElement: () => ReactElement,
  opts: RenderCheckOpts = {},
): string {
  const { maxMs = 80, repeats = 5, maxHeapMb = 24, allowEmpty = false, mustContain = [] } = opts;

  let html = "";
  assertPerformanceTarget(`${label}.first_render`, maxMs, () => {
    html = runStrict(`${label}.render`, () => renderToStaticMarkup(buildElement()));
  });

  if (!allowEmpty) {
    expect(html.length, `${label}: expected non-empty HTML markup`).toBeGreaterThan(0);
  }
  for (const snippet of mustContain) {
    expect(html, `${label}: markup missing "${snippet}"`).toContain(snippet);
  }

  assertMemoryCeiling(`${label}.repeat_heap_${repeats}x`, maxHeapMb, () => {
    for (let i = 0; i < repeats; i++) {
      const next = renderToStaticMarkup(buildElement());
      expect(typeof next).toBe("string");
    }
  });

  return html;
}
