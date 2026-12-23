import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CopyMethod, Progress } from "../../../src/api";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { ActivityLogPanel } from "../../../src/components/ActivityLogPanel";
import { AnalyzerView } from "../../../src/components/Analyzer";
import { DetachedMetrics, MetricsPanel } from "../../../src/components/Metrics";
import { Notices } from "../../../src/components/Notices";
import { SmartClearView } from "../../../src/components/SmartClear";
import { DetachedTransfers, SpeedGraph, Transfers } from "../../../src/components/Transfers";

vi.mock("react", async (importOriginal) => {
  const actual = await importOriginal<typeof import("react")>();
  const wrappedSyncExternalStore = <T>(
    subscribe: (onStoreChange: () => void) => () => void,
    getSnapshot: () => T,
  ) => actual.useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return {
    ...actual,
    useSyncExternalStore: wrappedSyncExternalStore,
  };
});

vi.mock("zustand", async (importOriginal) => {
  const actual = await importOriginal<typeof import("zustand")>();
  const makeLiveServerCreate = ((createState?: unknown) => {
    if (!createState) return actual.create;
    const store = (actual.create as (fn: unknown) => {
      subscribe: (l: () => void) => () => void;
      getState: () => unknown;
      setState: (...a: unknown[]) => void;
    })(createState);
    const liveApi = { ...store, getInitialState: store.getState };
    const wrapped = (sel?: (s: unknown) => unknown) =>
      (actual.useStore as (a: unknown, s?: unknown) => unknown)(liveApi, sel);
    Object.assign(wrapped, store);
    return wrapped;
  }) as typeof actual.create;
  return {
    ...actual,
    create: makeLiveServerCreate,
    default: makeLiveServerCreate,
  };
});

vi.mock("react-dom", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-dom")>()),
  createPortal: (node: ReactNode) => node,
}));

vi.mock("@tauri-apps/api/window", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@tauri-apps/api/window")>();
  return {
    ...actual,
    getCurrentWindow: () => ({
      label: "main",
      minimize: async () => {},
      toggleMaximize: async () => {},
      close: async () => {},
      isMaximized: async () => false,
      isFullscreen: async () => false,
      setFullscreen: async () => {},
      onResized: async () => () => {},
      onFocusChanged: async () => () => {},
    }),
  };
});

function makeProgress(
  id: number,
  phase: Progress["phase"],
  method: CopyMethod,
  overheadShare: number,
  extra: Partial<Progress> = {},
): Progress {
  return {
    id,
    op: "copy",
    phase,
    strategy: overheadShare > 0.7 ? "smallParallel" : "largeSequential",
    method,
    destDir: `Z:\\Dest_${id}`,
    filesTotal: 1_000,
    filesDone: 450,
    bytesTotal: 250_000_000,
    bytesDone: 112_500_000,
    skipped: 2,
    bytesPerSec: 18_500_000,
    filesPerSec: 140,
    etaSecs: 7,
    etaConfidence: 0.9,
    display: overheadShare > 0.7 ? "files" : "mixed",
    overheadShare,
    dataSecs: 10 * (1 - overheadShare),
    metaSecs: 10 * overheadShare,
    metaBreakdown: { dirsSecs: 2 * overheadShare, openCloseSecs: 5 * overheadShare, attrsSecs: 3 * overheadShare },
    timeSplitMeasured: overheadShare > 0.1,
    current: `C:\\Users\\test\\item_${id}.bin`,
    errors: [],
    errorCount: 0,
    elapsedSecs: 10,
    fraction: 0.45,
    avgBytesPerSec: 16_000_000,
    avgFilesPerSec: 120,
    peakBytesPerSec: 25_000_000,
    peakFilesPerSec: 210,
    route: { src: "C:\\", dst: "Z:\\", srcMedia: "ssd", dstMedia: "network", srcName: "Local", dstName: "NAS" },
    plan: null,
    prediction: null,
    ...extra,
  };
}

describe("Exhaustive Transfers, Metadata/Data Splits, Notices, Metrics & Analyzers", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders all 7 transfer phases, all 6 transfer methods, data vs metadata splits, conflicts and errors", () => {
    const phases: Progress["phase"][] = ["queued", "scanning", "running", "paused", "done", "cancelled", "failed"];
    const methods: CopyMethod[] = ["native", "robocopy", "rsync", "rclone", "smb", "nfs"];

    const map: Record<number, Progress> = {};
    const series: Record<number, { t: number; filesPerSec: number; bytesPerSec: number }[]> = {};
    const shown: Record<number, number> = {};

    phases.forEach((phase, idx) => {
      const id = 100 + idx;
      const method = methods[idx % methods.length];
      map[id] = makeProgress(id, phase, method, idx === 0 ? 0.0 : idx === 2 ? 0.92 : 0.45, {
        queuedDisk: phase === "queued" ? "Archive (D:)" : undefined,
        counting: phase === "scanning",
        readingStalled: phase === "scanning",
        timedOut: phase === "paused",
        conflict:
          phase === "running"
            ? {
                name: "config.json",
                src: "C:\\src\\config.json",
                dst: "Z:\\dst\\config.json",
                srcSize: 2048,
                dstSize: 1024,
                srcModified: 1_700_000_000,
                dstModified: 1_699_000_000,
                number: 1,
              }
            : undefined,
        errors:
          phase === "failed"
            ? [{ path: "C:\\Protected\\secret.db", message: "Access is denied", needsElevation: true, dest: "Z:\\secret.db" }]
            : [],
        errorCount: phase === "failed" ? 1 : 0,
      });
      series[id] = [
        { t: 1, filesPerSec: 120, bytesPerSec: 15_000_000 },
        { t: 5, filesPerSec: 180, bytesPerSec: 21_000_000 },
      ];
      shown[id] = 0.45;
    });

    const finishedItem = makeProgress(50, "done", "robocopy", 0.72, { fraction: 1, bytesDone: 250_000_000 });
    useStore.setState({
      transfersOpen: true,
      transfersHidden: false,
      finishedOpen: true,
      transfers: map,
      series,
      shown,
      finished: {
        "transfer-50": { kind: "transfer", p: finishedItem, at: Date.now() },
      },
    });

    assertUiRender("Transfers/all-7-phases-expanded", () => createElement(Transfers), {
      repeats: 4,
      maxMs: 120,
      maxHeapMb: 18,
      mustContain: ["Stop all jobs", "ARCHIVE (D:)", "Preparing to copy", "Dest_102"],
    });
    assertUiRender("Transfers/DetachedTransfers", () => createElement(DetachedTransfers), {
      repeats: 3,
      maxMs: 120,
      mustContain: ["Dest_102"],
    });
    assertUiRender("SpeedGraph/items-finished-empty", () =>
      createElement(SpeedGraph, { samples: [], total: 1000, bytes: false, fraction: 1, finished: true, ranFor: 12 }),
    );
  });

  it("enforces tight latency & memory budget across 20 concurrent transfer cards", () => {
    const bulk: Record<number, Progress> = {};
    const shown: Record<number, number> = {};
    for (let i = 1; i <= 20; i++) {
      bulk[i] = makeProgress(i, "running", i % 2 === 0 ? "rclone" : "robocopy", 0.65);
      shown[i] = 0.65;
    }
    useStore.setState({ transfersOpen: false, transfers: bulk, shown });
    assertUiRender("Transfers/20-card-stress", () => createElement(Transfers), {
      repeats: 5,
      maxMs: 140,
      maxHeapMb: 20,
      mustContain: ["Dest_1", "Dest_20"],
    });
  });

  it("renders Notices across bell/popup modes, badge visible vs hidden, disabled, and facts popups", () => {
    const base = structuredClone(useStore.getState().settings!);
    const richNotices = [
      {
        id: 1,
        kind: "copy" as const,
        title: "Copied 120 items",
        detail: "to Backup",
        at: Date.now(),
        facts: [["Data time", "2.1 s"], ["Metadata time", "4.8 s"]] as [string, string][],
        names: ["a.txt", "b.txt"],
        actions: [{ label: "Undo", run: () => {} }],
        popup: true,
      },
      {
        id: 2,
        kind: "error" as const,
        title: "Delete skipped locked folder",
        at: Date.now(),
        popup: false,
      },
    ];

    useStore.setState({
      noticesOpen: true,
      unreadNotices: 3,
      notices: richNotices,
      transfersHidden: false,
      transfers: { 901: makeProgress(901, "running", "native", 0.25) },
      shown: { 901: 0.25 },
      settings: {
        ...base,
        advanced: { ...base.advanced, "notify.enabled": true, "notify.mode": "popup", "notify.showBadge": true, "notify.seconds": 3 },
      },
    });
    const withBadge = assertUiRender("Notices/badge-on", () => createElement(Notices), {
      mustContain: ["Copied 120 items", "Delete skipped locked folder"],
    });
    expect(withBadge).toContain("<span class=\"notice-badge\"");

    useStore.setState({
      settings: {
        ...base,
        advanced: { ...base.advanced, "notify.enabled": true, "notify.mode": "bell", "notify.showBadge": false },
      },
    });
    const withoutBadge = assertUiRender("Notices/badge-off", () => createElement(Notices), {
      mustContain: ["Copied 120 items", "aria-pressed=\"false\""],
    });
    expect(withoutBadge).not.toContain("<span class=\"notice-badge\"");

    useStore.setState({
      settings: { ...base, advanced: { ...base.advanced, "notify.enabled": false } },
    });
    assertUiRender("Notices/disabled", () => createElement(Notices), { allowEmpty: true });
  });

  it("renders MetricsPanel (started vs paused), DetachedMetrics, ActivityLogPanel, AnalyzerView & SmartClearView", () => {
    assertUiRender("Metrics/started", () => createElement(MetricsPanel, { clientId: "deep-m", autoStart: true, detached: true }), {
      repeats: 3,
      maxMs: 120,
    });
    assertUiRender("Metrics/Detached", () => createElement(DetachedMetrics));
    assertUiRender("ActivityLog/live", () => createElement(ActivityLogPanel), { mustContain: ["activity"] });
    assertUiRender("Analyzer/drive-root", () => createElement(AnalyzerView, { path: "C:\\" }), { repeats: 3, maxMs: 90 });
    assertUiRender("SmartClear/all-drives", () => createElement(SmartClearView, { drive: null }), { repeats: 3, maxMs: 90 });
  });
});
