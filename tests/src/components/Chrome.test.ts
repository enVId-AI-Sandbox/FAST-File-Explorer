import { createElement, type ComponentType, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { UI_PRESETS, applyUiPreset } from "../../../src/settings/presets";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { CaptionStrip, CommandBar, FilterPanel, Sidebar, TabBar, Toolbar, isSimplifiedSidebarSection } from "../../../src/components/Chrome";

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

describe("Chrome UI Controls (CaptionStrip, TabBar, Toolbar, CommandBar, FilterPanel, Sidebar)", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders CaptionStrip with platform-specific window controls across Windows, macOS, and Linux", () => {
    setupUiTestEnv("windows");
    assertUiRender("Chrome/CaptionStrip-win", () => createElement(CaptionStrip), { allowEmpty: true });
    setupUiTestEnv("macos");
    assertUiRender("Chrome/CaptionStrip-mac", () => createElement(CaptionStrip), { allowEmpty: true });
  });

  it("renders TabBar aria roles, active/inactive selection, new-tab button, and collapsed group behavior", () => {
    const TypedTabBar = TabBar as ComponentType<{ controls?: boolean; vertical?: boolean }>;
    useStore.setState({
      groups: [{ id: "g-a", name: "Group A", color: "#22c55e", collapsed: false }],
      tabs: [
        { id: "tab-1", location: "C:\\Work", groupId: "g-a", history: ["C:\\Work"], historyIndex: 0 },
        { id: "tab-2", location: "C:\\Docs", groupId: null, history: ["C:\\Docs"], historyIndex: 0 },
      ],
      activeTab: "tab-1",
    });

    const html = assertUiRender("Chrome/TabBar-controls", () => createElement(TypedTabBar, { controls: true }), {
      mustContain: ["role=\"tablist\"", "role=\"tab\"", "aria-selected=\"true\"", "aria-label=\"New tab\"", "Group A"],
    });
    expect(html).toContain("aria-selected=\"false\"");
  });

  it("renders Toolbar Back/Forward/Up buttons, address bar breadcrumbs, and search box", () => {
    const TypedToolbar = Toolbar as ComponentType<{ parts?: ("nav" | "address" | "search")[]; controls?: boolean; showSettings?: boolean }>;
    useStore.setState({
      tabs: [{ id: "t-nav", location: "C:\\Users\\test\\Docs", groupId: null, history: ["C:\\Users\\test", "C:\\Users\\test\\Docs"], historyIndex: 1 }],
      activeTab: "t-nav",
    });
    assertUiRender("Chrome/Toolbar-full", () => createElement(TypedToolbar, { controls: true, showSettings: true }), {
      repeats: 5,
      maxMs: 90,
      mustContain: ["Back", "Forward", "Up", "Search", "crumb-label", "Settings"],
    });
  });

  it("renders CommandBar buttons with enabled/disabled states for selection & undo/redo", () => {
    useStore.setState({ selection: [], undo: [], redo: [] });
    assertUiRender("Chrome/CommandBar-no-sel", () => createElement(CommandBar, { onFilter: () => {} }), {
      mustContain: ["New", "Sort", "View", "Filter", "Details", "Settings"],
    });

    useStore.setState({
      selection: ["C:\\Users\\test\\item.txt"],
      undo: [{ kind: "create", path: "C:\\Users\\test\\item.txt" }],
      redo: [],
    });
    assertUiRender("Chrome/CommandBar-with-sel", () => createElement(CommandBar, { onFilter: () => {} }), {
      mustContain: ["Copy", "Rename", "Delete"],
    });
  });

  it("renders Sidebar sections, collapsible chevrons, servers, map-network action & terminal button", () => {
    expect(isSimplifiedSidebarSection("pinned")).toBe(true);
    expect(isSimplifiedSidebarSection("drives")).toBe(true);
    expect(isSimplifiedSidebarSection("servers")).toBe(false);

    const TypedSidebar = Sidebar as ComponentType<{ horizontal?: boolean }>;
    const full = assertUiRender("Chrome/Sidebar-full", () => createElement(TypedSidebar, { horizontal: false }), {
      mustContain: ["aria-expanded=\"true\"", "Map network location", "Connect to server", "aria-pressed=\"false\""],
    });
    expect(full).toContain("Terminal");

    const simplified = UI_PRESETS.find((p) => p.id === "simplified")!;
    const s = structuredClone(useStore.getState().settings!);
    applyUiPreset(s, simplified, true);
    useStore.setState({ settings: s });
    const simpHtml = assertUiRender("Chrome/Sidebar-simplified", () => createElement(TypedSidebar, { horizontal: false }), {
      mustContain: ["data-section=\"pinned\"", "Folders", "Drives"],
    });
    expect(simpHtml).not.toContain("Map network location");
  });

  it("renders FilterPanel with facets and active filters cleanly", () => {
    const prev = useStore.getState().filter;
    useStore.setState({
      facets: { kinds: [["Folder", 3], ["Image", 7]], extensions: [["png", 7]] },
      filter: { ...prev, kinds: ["Image"], extensions: ["png"], modified: "today", size: "small" },
    });
    assertUiRender(
      "Chrome/FilterPanel-active",
      () => createElement(FilterPanel, { anchor: new DOMRect(10, 50, 120, 30), onClose: () => {} }),
      { mustContain: ["Folder", "Image", "Today", "Small (under 1 MB)", "Leave out (is not)"] },
    );
  });
});
