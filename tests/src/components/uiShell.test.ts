import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import App from "../../../src/App";
import { applyUiPreset, UI_PRESETS } from "../../../src/settings/presets";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { GHOST } from "../../../src/util/splitLayout";
import { AddressBreadcrumbs } from "../../../src/components/AddressBreadcrumbs";
import { CaptionStrip, CommandBar, FilterPanel, Sidebar, TabBar, Toolbar } from "../../../src/components/Chrome";
import { Shell } from "../../../src/components/Layout";
import { MillerColumns, SplitPane } from "../../../src/components/Panes";
import { PaneTabs } from "../../../src/components/PaneTabs";
import { Mini, SplitArea } from "../../../src/components/Split";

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

describe("UI Shell, Navigation, Chrome & Split Panes", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders Chrome components (CaptionStrip, TabBar, Toolbar, CommandBar, FilterPanel, Sidebar)", () => {
    assertUiRender("Chrome/CaptionStrip", () => createElement(CaptionStrip), { allowEmpty: true });
    assertUiRender("Chrome/TabBar", () => createElement(TabBar), {
      repeats: 6,
      maxMs: 90,
      mustContain: ["role=\"tablist\""],
    });
    assertUiRender("Chrome/Toolbar", () => createElement(Toolbar), {
      mustContain: ["Back", "Forward"],
    });
    assertUiRender(
      "Chrome/AddressBreadcrumbs",
      () =>
        createElement(AddressBreadcrumbs, {
          trail: [
            { label: "This PC", path: "fast://thispc", icon: "pc" },
            { label: "C:", path: "C:\\" },
            { label: "Projects", path: "C:\\Projects" },
          ],
          deviceSnap: { devices: [], drives: [], os: "windows", devicesLoaded: true, drivesLoaded: true },
          onNavigate: () => {},
        }),
      { mustContain: ["breadcrumbs", "Projects", 'data-drop-path="C:\\Projects"'] },
    );
    assertUiRender(
      "Chrome/CommandBar",
      () => createElement(CommandBar, { onFilter: () => {} }),
      { mustContain: ["New", "Settings"] },
    );
    assertUiRender(
      "Chrome/FilterPanel",
      () =>
        createElement(FilterPanel, {
          anchor: new DOMRect(40, 80, 120, 32),
          onClose: () => {},
        }),
      { mustContain: ["filter-panel"] },
    );
    assertUiRender("Chrome/Sidebar", () => createElement(Sidebar), {
      repeats: 6,
      maxMs: 90,
      mustContain: ["Home", "Map network location"],
    });
  });

  it("renders Shell cleanly across Windows 7, Windows 95, macOS Liquid Glass, and Simplified presets", () => {
    for (const presetId of ["windows", "win7", "win95", "mac-glass", "simplified"]) {
      const preset = UI_PRESETS.find((p) => p.id === presetId)!;
      const settings = structuredClone(useStore.getState().settings!);
      applyUiPreset(settings, preset, true);
      useStore.setState({ settings });

      assertUiRender(
        `Shell/${presetId}`,
        () =>
          createElement(Shell, {
            render: (id) => createElement("div", { "data-panel": id }, `Panel ${id}`),
            content: createElement("main", null, "Content area"),
          }),
        { repeats: 4, maxMs: 90, maxHeapMb: 18, mustContain: ["Content area"] },
      );
    }
  });

  it("renders PaneTabs, SplitArea, Mini, SplitPane, and MillerColumns without crashes", () => {
    assertUiRender("PaneTabs/slot-1", () => createElement(PaneTabs, { slot: 1 }), { allowEmpty: true });
    assertUiRender(
      "Split/Mini",
      () =>
        createElement(Mini, {
          tree: { dir: "row", shares: [0.5, 0.5], kids: [0, GHOST] },
        }),
      { mustContain: ["mini-branch", "data-ghost"] },
    );
    assertUiRender(
      "Split/SplitArea",
      () =>
        createElement(SplitArea, {
          main: createElement("div", null, "Primary pane"),
          folder: "C:\\Users\\test",
          allowed: true,
        }),
      { mustContain: ["Primary pane"] },
    );
    assertUiRender(
      "Panes/SplitPane",
      () => createElement(SplitPane, { slot: 1, leftFolder: "C:\\Users\\test" }),
      { allowEmpty: true },
    );
    assertUiRender(
      "Panes/MillerColumns",
      () => createElement(MillerColumns, { path: "C:\\Users\\test\\Documents" }),
      { repeats: 4, maxMs: 90, mustContain: ["miller"] },
    );
  });

  it("renders full App across desktop (Windows/macOS/Linux) and mobile (Android) under memory budgets", () => {
    for (const os of ["windows", "macos", "linux", "android"] as const) {
      setupUiTestEnv(os);
      // On Android, App renders a React.lazy(() => import("../../../src/components/components/Mobile")) boundary with fallback={null},
      // while MobileApp itself is directly mounted and verified in uiViews.test.ts.
      assertUiRender(`App/${os}`, () => createElement(App), {
        repeats: 4,
        maxMs: 180,
        maxHeapMb: 28,
        allowEmpty: os === "android",
      });
    }
  });
});
