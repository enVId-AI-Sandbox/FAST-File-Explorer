import { createElement, type ComponentType, type ReactNode } from "react";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import type { Progress } from "../../../src/api";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { ActivityLogPanel } from "../../../src/components/ActivityLogPanel";
import { AnalyzerView } from "../../../src/components/Analyzer";
import { InspectorPeek } from "../../../src/components/InspectorPeek";
import { DeleteGuardPanel, LockDialog, LockedCard, LocksPanel, SshLoginsPanel } from "../../../src/components/Locks";
import { DetachedMetrics, MetricsModal, MetricsPanel, MetricsSettingsSection } from "../../../src/components/Metrics";
import { ShareDialog } from "../../../src/components/Share";
import { SmartClearView } from "../../../src/components/SmartClear";
import { TasksView } from "../../../src/components/Tasks";
import { DetachedTerminal, TerminalPanel } from "../../../src/components/Terminal";
import { TerminalDropPreview, useTerminalDrag } from "../../../src/components/TerminalDrag";
import { TodoDialog } from "../../../src/components/Todo";
import { Tools } from "../../../src/components/Tools";
import { DetachedTransfers, SpeedGraph, Transfers } from "../../../src/components/Transfers";
import { TrashView } from "../../../src/components/Trash";
import { ButtonBar, CommandLine } from "../../../src/components/UserCommands";
import { Viewer } from "../../../src/components/Viewer";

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

function sampleProgress(): Progress {
  return {
    id: 77,
    op: "copy",
    phase: "running",
    strategy: "smallParallel",
    method: "robocopy",
    destDir: "Z:\\Backup",
    filesTotal: 400,
    filesDone: 160,
    bytesTotal: 80_000_000,
    bytesDone: 32_000_000,
    skipped: 0,
    bytesPerSec: 12_000_000,
    filesPerSec: 85,
    etaSecs: 4,
    etaConfidence: 0.85,
    display: "mixed",
    overheadShare: 0.35,
    dataSecs: 2.6,
    metaSecs: 1.4,
    metaBreakdown: { dirsSecs: 0.4, openCloseSecs: 0.6, attrsSecs: 0.4 },
    timeSplitMeasured: true,
    current: "C:\\Users\\test\\data.bin",
    errors: [],
    errorCount: 0,
    elapsedSecs: 4,
    fraction: 0.4,
    avgBytesPerSec: 10_000_000,
    avgFilesPerSec: 60,
    peakBytesPerSec: 16_000_000,
    peakFilesPerSec: 110,
    route: null,
    plan: null,
    prediction: null,
  };
}

describe("UI Feature Panels, Transfers, Terminal, Metrics & Tools", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => {
    useTerminalDrag.setState(null);
    teardownUiTestEnv();
  });

  it("renders Transfers, DetachedTransfers, and SpeedGraph cleanly with metadata breakdown", () => {
    const p = sampleProgress();
    useStore.setState({
      transfersOpen: true,
      transfersHidden: false,
      transfers: { [p.id]: p },
      series: { [p.id]: [{ t: 1, bytesPerSec: 8_000_000, filesPerSec: 50 }, { t: 2, bytesPerSec: 12_000_000, filesPerSec: 85 }] },
      shown: { [p.id]: 0.4 },
    });

    assertUiRender("Transfers/SpeedGraph", () =>
      createElement(SpeedGraph, {
        samples: [{ t: 1, bytesPerSec: 8_000_000, filesPerSec: 50 }, { t: 2, bytesPerSec: 12_000_000, filesPerSec: 85 }],
        total: p.bytesTotal,
        etaSecs: p.etaSecs,
        fraction: 0.4,
      }),
    );
    assertUiRender("Transfers/Transfers", () => createElement(Transfers), {
      repeats: 5,
      maxMs: 90,
      mustContain: ["Backup"],
    });
    assertUiRender("Transfers/DetachedTransfers", () => createElement(DetachedTransfers), {
      repeats: 4,
      maxMs: 90,
    });
  });

  it("renders AnalyzerView, Viewer, and InspectorPeek", () => {
    assertUiRender("Analyzer/AnalyzerView", () => createElement(AnalyzerView, { path: "C:\\Users\\test" }), {
      repeats: 4,
      maxMs: 90,
      mustContain: ["Measuring"],
    });

    assertUiRender("Viewer/closed", () => createElement(Viewer), { allowEmpty: true });
    useStore.setState({
      viewer: { path: "C:\\Users\\test\\notes.md", quick: false, siblings: ["C:\\Users\\test\\notes.md"], serial: 1 },
    });
    assertUiRender("Viewer/open", () => createElement(Viewer), { mustContain: ["notes.md"] });

    assertUiRender(
      "InspectorPeek/file",
      () =>
        createElement(InspectorPeek, {
          path: "C:\\Users\\test\\notes.md",
          name: "notes.md",
          isDir: false,
          size: 4096,
          modified: 1700000000,
        }),
      { mustContain: ["Content peek"] },
    );
  });

  it("renders TerminalPanel, DetachedTerminal, and TerminalDropPreview", () => {
    assertUiRender("Terminal/TerminalPanel", () => createElement(TerminalPanel, { dock: "bottom" }), {
      allowEmpty: true,
    });
    assertUiRender("Terminal/DetachedTerminal", () => createElement(DetachedTerminal, { sid: "term-1" }), {
      repeats: 4,
      maxMs: 90,
    });
    assertUiRender("TerminalDrag/closed", () => createElement(TerminalDropPreview), { allowEmpty: true });
    useTerminalDrag.setState({ x: 300, y: 200, zone: "bottom" });
    assertUiRender("TerminalDrag/preview", () => createElement(TerminalDropPreview), {
      mustContain: ["Terminal: Bottom"],
    });
  });

  it("renders TasksView, Tools, SmartClearView, TrashView, ShareDialog, TodoDialog, and ActivityLogPanel", () => {
    assertUiRender("Tasks/TasksView", () => createElement(TasksView), { repeats: 4, maxMs: 90 });

    assertUiRender("Tools/closed", () => createElement(Tools), { allowEmpty: true });
    useStore.setState({
      tools: { tab: "compareFiles", folder: "C:\\Users\\test", paths: ["C:\\Users\\test\\a.txt"], serial: 1 },
    });
    assertUiRender("Tools/open", () => createElement(Tools), { repeats: 4, maxMs: 90 });

    assertUiRender("SmartClear/SmartClearView", () => createElement(SmartClearView, { drive: "C:\\" }), {
      repeats: 4,
      maxMs: 90,
    });
    assertUiRender("Trash/TrashView", () => createElement(TrashView), { repeats: 4, maxMs: 90 });

    assertUiRender("Share/closed", () => createElement(ShareDialog), { allowEmpty: true });
    useStore.setState({ shareFor: ["C:\\Users\\test\\report.pdf"] });
    assertUiRender("Share/open", () => createElement(ShareDialog), { mustContain: ["Temporary download link"] });

    assertUiRender("Todo/closed", () => createElement(TodoDialog), { allowEmpty: true });
    useStore.setState({ todoFor: "C:\\Users\\test" });
    assertUiRender("Todo/open", () => createElement(TodoDialog), { mustContain: ["To-do: test"] });

    assertUiRender("ActivityLog/panel", () => createElement(ActivityLogPanel), { mustContain: ["activity"] });
  });

  it("renders Locks panels (LockedCard, LockDialog, LocksPanel, DeleteGuardPanel, SshLoginsPanel)", () => {
    assertUiRender(
      "Locks/LockedCard",
      () => createElement(LockedCard, { path: "C:\\Secret", onOpened: () => {} }),
      { mustContain: ["locked"] },
    );
    assertUiRender("Locks/LockDialog-closed", () => createElement(LockDialog), { allowEmpty: true });
    useStore.setState({ lockDialog: "C:\\Secret" });
    assertUiRender("Locks/LockDialog-open", () => createElement(LockDialog), { mustContain: ["Passcode"] });
    assertUiRender("Locks/LocksPanel", () => createElement(LocksPanel), { repeats: 4, maxMs: 90 });
    assertUiRender("Locks/DeleteGuardPanel", () => createElement(DeleteGuardPanel));
    assertUiRender("Locks/SshLoginsPanel", () => createElement(SshLoginsPanel));
  });

  it("renders Metrics components and UserCommands components", () => {
    assertUiRender(
      "Metrics/MetricsPanel",
      () => createElement(MetricsPanel, { clientId: "test-metrics", autoStart: false }),
      { repeats: 4, maxMs: 120, mustContain: ["Live Metrics"] },
    );
    assertUiRender("Metrics/MetricsSettingsSection", () => createElement(MetricsSettingsSection));
    assertUiRender("Metrics/MetricsModal-closed", () => createElement(MetricsModal), { allowEmpty: true });
    useStore.setState({ metricsOpen: true });
    assertUiRender("Metrics/MetricsModal-open", () => createElement(MetricsModal));
    assertUiRender("Metrics/DetachedMetrics", () => createElement(DetachedMetrics));

    const TypedButtonBar = ButtonBar as ComponentType<Record<string, never>>;
    const TypedCommandLine = CommandLine as ComponentType<Record<string, never>>;
    assertUiRender("UserCommands/ButtonBar", () => createElement(TypedButtonBar), { allowEmpty: true });
    assertUiRender("UserCommands/CommandLine", () => createElement(TypedCommandLine), { allowEmpty: true });
  });

  it("renders AnalyzerView cleanly across Windows, macOS, and Linux drive targets within strict budget", () => {
    for (const [os, path] of [
      ["windows", "C:\\"],
      ["macos", "/System/Volumes/Data"],
      ["linux", "/mnt/data"],
    ] as const) {
      setupUiTestEnv(os);
      assertUiRender(`Analyzer/${os}`, () => createElement(AnalyzerView, { path }), {
        repeats: 4,
        maxMs: 80,
        mustContain: ["Measuring"],
      });
      teardownUiTestEnv();
    }
  });
});
