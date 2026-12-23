import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { THEMES } from "../../../src/util/themes";
import {
  CustomActionsPanel,
  DataLimitsPanel,
  DefaultFileManagerPanel,
  FolderViewsPanel,
  FontAreasPanel,
  FontPicker,
  FontSelect,
  ImportsManager,
  KeysPanel,
  LayoutEditor,
  MaintenancePanel,
  StoragePanel,
  ThemeGallery,
  ThumbBgDirsPanel,
  TransferMethodsPanel,
  UserCommandsPanel,
} from "../../../src/components/SettingsPanels";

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

describe("SettingsPanels Populated & Interactive States", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders ThemeGallery across all built-in themes and custom accent state", () => {
    const html = assertUiRender("SettingsPanels/ThemeGallery-all", () => createElement(ThemeGallery), {
      repeats: 4,
      maxMs: 90,
      mustContain: ["Match system", "Windows 7 Aero Light", "Windows 95 Classic", "macOS Liquid Glass Dark", "High contrast"],
    });
    expect(THEMES.length).toBeGreaterThanOrEqual(8);
    expect(html).toContain(THEMES[0].name);
  });

  it("renders FontPicker, FontSelect, FontAreasPanel and ImportsManager", () => {
    assertUiRender("SettingsPanels/FontPicker", () => createElement(FontPicker));
    assertUiRender(
      "SettingsPanels/FontSelect",
      () => createElement(FontSelect, { label: "Code font", value: "Consolas", onChange: () => {}, defaultLabel: "Default" }),
      { mustContain: ["Code font"] },
    );
    assertUiRender("SettingsPanels/FontAreasPanel", () => createElement(FontAreasPanel), {
      repeats: 4,
      maxMs: 90,
      mustContain: ["File list and columns", "Navigation pane (left)", "Tabs, address bar and toolbar", "Terminal"],
    });
    assertUiRender("SettingsPanels/ImportsManager", () => createElement(ImportsManager));
  });

  it("renders LayoutEditor, FolderViewsPanel, StoragePanel and DataLimitsPanel with populated data", () => {
    assertUiRender("SettingsPanels/LayoutEditor-rich", () => createElement(LayoutEditor), {
      repeats: 4,
      maxMs: 90,
      mustContain: ["Navigation pane", "Details pane", "Terminal"],
    });
    assertUiRender("SettingsPanels/FolderViewsPanel", () => createElement(FolderViewsPanel), {
      mustContain: ["Same in every folder", "Remembered for each folder"],
    });
    assertUiRender("SettingsPanels/StoragePanel", () => createElement(StoragePanel), {
      repeats: 4,
      maxMs: 90,
    });
    assertUiRender("SettingsPanels/DataLimitsPanel", () => createElement(DataLimitsPanel), {
      mustContain: ["Rolling period usage"],
    });
  });

  it("renders KeysPanel, CustomActionsPanel, UserCommandsPanel, ThumbBgDirsPanel, TransferMethodsPanel, MaintenancePanel and DefaultFileManagerPanel", () => {
    const s = structuredClone(useStore.getState().settings!);
    useStore.setState({
      settings: {
        ...s,
        customActions: [
          { id: "act-1", label: "Open in Editor", program: "code.exe", args: "{path}", appliesTo: "any", extensions: "", allAtOnce: false },
        ],
        userCommands: [
          { id: "uc-1", label: "Copy Name", icon: "copy", program: "cmd.exe", params: "/c echo %N", startDir: "%p", runIn: "terminal", onButtonBar: true, inMenu: true },
        ],
        advanced: {
          ...s.advanced,
          "thumbs.bgCacheDirs": ["C:\\Users\\test\\Pictures"],
        },
      },
    });

    assertUiRender("SettingsPanels/KeysPanel", () => createElement(KeysPanel), {
      repeats: 4,
      maxMs: 90,
      mustContain: ["Command palette"],
    });
    assertUiRender("SettingsPanels/CustomActionsPanel-populated", () => createElement(CustomActionsPanel), {
      mustContain: ["Open in Editor", "code.exe"],
    });
    assertUiRender("SettingsPanels/UserCommandsPanel-populated", () => createElement(UserCommandsPanel), {
      mustContain: ["Copy Name", "cmd.exe"],
    });
    assertUiRender("SettingsPanels/ThumbBgDirsPanel-populated", () => createElement(ThumbBgDirsPanel), {
      mustContain: ["Pictures"],
    });
    assertUiRender("SettingsPanels/TransferMethodsPanel", () => createElement(TransferMethodsPanel));
    assertUiRender("SettingsPanels/MaintenancePanel", () => createElement(MaintenancePanel), {
      mustContain: ["Reset"],
    });
    assertUiRender("SettingsPanels/DefaultFileManagerPanel", () => createElement(DefaultFileManagerPanel));
  });
});
