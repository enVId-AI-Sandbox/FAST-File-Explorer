import { createElement, type ComponentType, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../../../src/App";
import { UI_PRESETS, applyUiPreset } from "../../../src/settings/presets";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { PRESETS as LAYOUT_PRESETS } from "../../../src/util/layout";
import { CaptionStrip, CommandBar, FilterPanel, Sidebar, TabBar, Toolbar } from "../../../src/components/Chrome";
import { Shell } from "../../../src/components/Layout";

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

describe("Exhaustive UI Presets, Chrome Orientations & Layout Variants", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders every UI preset (desktop and mobile) through Shell and dark/light themes cleanly", () => {
    expect(UI_PRESETS.length).toBe(15);
    for (const preset of UI_PRESETS) {
      setupUiTestEnv(preset.mobile ? "android" : preset.osGroup === "macos" ? "macos" : preset.osGroup === "linux" ? "linux" : "windows");
      for (const systemDark of [true, false]) {
        const settings = structuredClone(useStore.getState().settings!);
        applyUiPreset(settings, preset, systemDark);
        useStore.setState({ settings });

        assertUiRender(
          `Shell/preset-${preset.id}-${systemDark ? "dark" : "light"}`,
          () =>
            createElement(Shell, {
              render: (id, dock) =>
                dock === "hidden" ? null : createElement("div", { "data-panel": id, "data-dock": dock }, `${id}:${dock}`),
              content: createElement("div", { "data-preset": preset.id }, `Preset ${preset.name}`),
            }),
          { repeats: 2, maxMs: 90, maxHeapMb: 14, mustContain: [`Preset ${preset.name}`] },
        );
      }
    }
  });

  it("renders all 7 Layout presets including Vertical tabs, Focus, Dual-side, and Simplified", () => {
    expect(LAYOUT_PRESETS.length).toBe(7);
    for (const lp of LAYOUT_PRESETS) {
      const s = structuredClone(useStore.getState().settings!);
      useStore.setState({
        settings: {
          ...s,
          appearance: { ...s.appearance, layout: structuredClone(lp.layout) },
        },
        layoutEdit: lp.id === "focus",
      });
      assertUiRender(
        `Layout/${lp.id}`,
        () =>
          createElement(Shell, {
            render: (id) => createElement("div", null, id),
            content: createElement("main", null, lp.name),
          }),
        { repeats: 3, maxMs: 90, mustContain: [lp.name] },
      );
    }
  });

  it("renders TabBar across tab groups, vertical strips, archive/remote/home/search tabs", () => {
    useStore.setState({
      groups: [
        { id: "grp-work", name: "Work", color: "#3b82f6", collapsed: false },
        { id: "grp-fold", name: "Archived", color: "#f59e0b", collapsed: true },
      ],
      tabs: [
        { id: "t1", location: "C:\\Users\\test\\Projects", groupId: "grp-work", history: ["C:\\Users\\test"], historyIndex: 1 },
        { id: "t2", location: "sftp://demo@files.local:22/srv", groupId: "grp-work", history: [], historyIndex: 0 },
        { id: "t3", location: "archive://C:/backup.zip!/photos", groupId: "grp-fold", history: [], historyIndex: 0 },
        { id: "t4", location: "fast://home", groupId: null, history: [], historyIndex: 0 },
        { id: "t5", location: "fast://search?q=report", groupId: null, history: [], historyIndex: 0 },
      ],
      activeTab: "t1",
    });

    const TypedTabBar = TabBar as ComponentType<{ controls?: boolean; vertical?: boolean }>;
    assertUiRender("TabBar/horizontal-grouped", () => createElement(TypedTabBar, { controls: true, vertical: false }), {
      repeats: 5,
      maxMs: 90,
      mustContain: ["Work", "Projects"],
    });
    assertUiRender("TabBar/vertical-nocontrols", () => createElement(TypedTabBar, { controls: false, vertical: true }), {
      mustContain: ["Work"],
    });
  });

  it("renders Toolbar with hideNetworkAddress toggle, history states, and partial sections", () => {
    const base = structuredClone(useStore.getState().settings!);
    useStore.setState({
      tabs: [
        {
          id: "net-tab",
          location: "Z:\\Media\\Movies",
          groupId: null,
          history: ["C:\\Users\\test", "Z:\\Media\\Movies", "fast://drives"],
          historyIndex: 1,
        },
      ],
      activeTab: "net-tab",
    });

    const TypedToolbar = Toolbar as ComponentType<{ parts?: ("nav" | "path" | "search")[]; controls?: boolean }>;
    useStore.setState({
      settings: { ...base, appearance: { ...base.appearance, hideNetworkAddress: true } },
    });
    assertUiRender("Toolbar/hidden-net-addr", () => createElement(TypedToolbar, { controls: true }), {
      mustContain: ["Back", "Forward"],
    });

    useStore.setState({
      settings: { ...base, appearance: { ...base.appearance, hideNetworkAddress: false } },
    });
    assertUiRender("Toolbar/nav-only", () => createElement(TypedToolbar, { parts: ["nav", "path"] }), {
      mustContain: ["Back"],
    });
  });

  it("renders CommandBar across vertical, iconOnly, selected-items, and Simplified App mode", () => {
    useStore.setState({
      selection: ["C:\\Users\\test\\a.txt", "C:\\Users\\test\\b.txt"],
      undo: [{ kind: "create", path: "C:\\Users\\test\\a.txt" }],
      redo: [{ kind: "create", path: "C:\\Users\\test\\b.txt" }],
    });

    assertUiRender("CommandBar/vertical-icons", () => createElement(CommandBar, { onFilter: () => {}, vertical: true, iconOnly: true }), {
      mustContain: ["Settings"],
    });

    const simplified = UI_PRESETS.find((p) => p.id === "simplified")!;
    const settings = structuredClone(useStore.getState().settings!);
    applyUiPreset(settings, simplified, true);
    useStore.setState({ settings });
    const simplifiedHtml = assertUiRender("App/simplified-mode", () => createElement(App), {
      repeats: 4,
      maxMs: 180,
      maxHeapMb: 28,
      mustContain: ["NAS Media", "Name"],
    });
    expect(simplifiedHtml).not.toContain("data-panel=\"commands\"");
    expect(simplifiedHtml).not.toContain("data-panel=\"details\"");
    expect(simplifiedHtml).not.toContain("Map network location");
  });

  it("renders Sidebar collapsed, horizontal, with drive space, saved servers, and FilterPanel facets", () => {
    const s = structuredClone(useStore.getState().settings!);
    const TypedSidebar = Sidebar as ComponentType<{ horizontal?: boolean }>;
    const prevFilter = useStore.getState().filter;
    useStore.setState({
      settings: {
        ...s,
        appearance: { ...s.appearance, sidebarDriveSpace: true, sidebarCollapsed: true },
      },
      servers: [
        { name: "Build NAS", protocol: "sftp", host: "nas.local", port: 22, user: "ci", tls: false, path: "/builds" },
      ],
      facets: {
        kinds: [["Document", 14], ["Image", 9]],
        extensions: [["pdf", 8], ["png", 9]],
      },
      filter: { ...prevFilter, text: "", kinds: ["Document"], extensions: ["png"] },
    });

    assertUiRender("Sidebar/collapsed-servers", () => createElement(TypedSidebar, { horizontal: false }), {
      mustContain: ["Build NAS"],
    });
    assertUiRender("Sidebar/horizontal", () => createElement(TypedSidebar, { horizontal: true }), {
      mustContain: ["Home"],
    });
    assertUiRender(
      "FilterPanel/populated-facets",
      () => createElement(FilterPanel, { anchor: new DOMRect(60, 100, 140, 32), onClose: () => {} }),
      { mustContain: ["Document", "Image", ".pdf", ".png"] },
    );
    assertUiRender("CaptionStrip/standalone", () => createElement(CaptionStrip), { allowEmpty: true });
  });

  it("ensures top search bar uses flexible width and never crunches across themes", async () => {
    const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
      readFileSync: (p: string, enc: string) => string;
    };
    const appCss = readFileSync("src/styles/app.css", "utf8");
    const shellCss = readFileSync("src/styles/shell.css", "utf8");
    expect(appCss).toContain("flex: 0.45 1 280px; width: auto; min-width: 220px;");
    expect(shellCss).toContain(".toolbar:not(:has(.address-bar)) .search-box { flex: 1 1 calc(300px * var(--bar-scale, 1));");
    expect(shellCss).not.toContain('.toolbar:not([data-parts="address"]) .search-box { width: 190px;');
    // Navigation buttons never have zero gap between bordered circular pills on Liquid Glass.
    expect(shellCss).toContain(':root[data-chrome="mac-glass"] .toolbar:not([data-parts="address"]) .nav-buttons { gap: 8px; }');
    expect(shellCss).toContain(':root[data-chrome="mac-glass"] .workspace {');
  });

  it("renders full App with Settings accessible under every desktop OS preset and Barebones mode", () => {
    for (const preset of UI_PRESETS.filter((p) => !p.mobile)) {
      const s = structuredClone(useStore.getState().settings!);
      applyUiPreset(s, preset, true);
      useStore.setState({ settings: s, setupOpen: false });
      const html = assertUiRender(`App/settings-visible-${preset.id}`, () => createElement(App), {
        repeats: 2,
        maxMs: 140,
        mustContain: ["Settings"],
      });
      if (preset.id === "simplified") {
        expect(html).toContain("toolbar-settings-btn");
      }
    }
  });
});
