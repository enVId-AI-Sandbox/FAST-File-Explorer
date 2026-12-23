import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Markdown } from "../../../src/docs/markdown";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { About } from "../../../src/components/About";
import { BugReportModal } from "../../../src/components/BugReportModal";
import { Docs } from "../../../src/components/Docs";
import { FeatureRequestBox } from "../../../src/components/FeatureRequestBox";
import { AllCollections, DownloadBar, PackManager, PackPicker, PackSvg, type Packs } from "../../../src/components/IconCollections";
import { IconContextMenu, IconPickerDialog, IconsPanel } from "../../../src/components/IconPicker";
import { PerfPresetsPanel, ProfilesPanel, ResourcesPanel, UiPresetsPanel } from "../../../src/components/PresetPanels";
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
import { SettingsView } from "../../../src/components/SettingsView";
import { Setup } from "../../../src/components/Setup";
import { UpdatesPanel } from "../../../src/components/UpdatesPanel";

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

function makeTestPacks(): Packs {
  return {
    list: {
      packs: [
        {
          id: "lucide",
          label: "Lucide",
          about: "Clean icons",
          download: 120_000,
          disk: 0,
          installed: false,
        },
      ],
      disk: 0,
    },
    downloading: new Set(["lucide"]),
    locked: true,
    removing: false,
    progress: { lucide: { id: "lucide", phase: "downloading", done: 40, total: 100 } },
    error: "",
    setError: () => {},
    install: async () => true,
    remove: async () => true,
    clear: async () => true,
  };
}

describe("UI Settings, Presets, Icons, Setup, Updates, About & Docs", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders SettingsView across desktop and mobile without errors or memory leaks", () => {
    assertUiRender("SettingsView/desktop", () => createElement(SettingsView, { detached: false }), {
      repeats: 4,
      maxMs: 140,
      maxHeapMb: 20,
      mustContain: ["Settings"],
    });

    setupUiTestEnv("android");
    assertUiRender("SettingsView/mobile", () => createElement(SettingsView, { detached: false }), {
      repeats: 4,
      maxMs: 140,
      maxHeapMb: 20,
      mustContain: ["Settings"],
    });
  });

  it("renders every SettingsPanels exported panel cleanly", () => {
    assertUiRender("SettingsPanels/ThemeGallery", () => createElement(ThemeGallery), { mustContain: ["Dark"] });
    assertUiRender("SettingsPanels/FontPicker", () => createElement(FontPicker));
    assertUiRender(
      "SettingsPanels/FontSelect",
      () => createElement(FontSelect, { label: "UI Font", value: "", onChange: () => {}, defaultLabel: "System default" }),
      { mustContain: ["UI Font"] },
    );
    assertUiRender("SettingsPanels/FontAreasPanel", () => createElement(FontAreasPanel));
    assertUiRender("SettingsPanels/ImportsManager", () => createElement(ImportsManager));
    assertUiRender("SettingsPanels/LayoutEditor", () => createElement(LayoutEditor), { repeats: 4, maxMs: 90 });
    assertUiRender("SettingsPanels/TransferMethodsPanel", () => createElement(TransferMethodsPanel));
    assertUiRender("SettingsPanels/StoragePanel", () => createElement(StoragePanel), { repeats: 4, maxMs: 90 });
    assertUiRender("SettingsPanels/FolderViewsPanel", () => createElement(FolderViewsPanel));
    assertUiRender("SettingsPanels/KeysPanel", () => createElement(KeysPanel), { repeats: 4, maxMs: 90 });
    assertUiRender("SettingsPanels/CustomActionsPanel", () => createElement(CustomActionsPanel));
    assertUiRender("SettingsPanels/UserCommandsPanel", () => createElement(UserCommandsPanel));
    assertUiRender("SettingsPanels/MaintenancePanel", () => createElement(MaintenancePanel));
    assertUiRender("SettingsPanels/DefaultFileManagerPanel", () => createElement(DefaultFileManagerPanel));
    assertUiRender("SettingsPanels/ThumbBgDirsPanel", () => createElement(ThumbBgDirsPanel));
    assertUiRender("SettingsPanels/DataLimitsPanel", () => createElement(DataLimitsPanel));
  });

  it("renders PresetPanels (PerfPresetsPanel, UiPresetsPanel, ProfilesPanel, ResourcesPanel) and Setup", () => {
    assertUiRender("PresetPanels/PerfPresetsPanel", () => createElement(PerfPresetsPanel), {
      repeats: 4,
      maxMs: 90,
      mustContain: ["Performance level"],
    });
    assertUiRender("PresetPanels/UiPresetsPanel", () => createElement(UiPresetsPanel), {
      mustContain: ["Windows 7", "Windows 95", "Liquid Glass", "Simplified"],
    });
    assertUiRender("PresetPanels/ProfilesPanel", () => createElement(ProfilesPanel));
    assertUiRender("PresetPanels/ResourcesPanel", () => createElement(ResourcesPanel));
    assertUiRender("Setup/wizard", () => createElement(Setup), { repeats: 4, maxMs: 90 });
  });

  it("renders IconCollections and IconPicker components safely", () => {
    const packs = makeTestPacks();
    assertUiRender(
      "IconCollections/PackSvg",
      () => createElement(PackSvg, { svg: "<svg viewBox='0 0 16 16'><rect width='12' height='12'/></svg>" }),
      { mustContain: ["pack-svg"] },
    );
    assertUiRender("IconCollections/DownloadBar", () => createElement(DownloadBar, { packs, id: "lucide" }), {
      mustContain: ["progressbar"],
    });
    assertUiRender(
      "IconCollections/AllCollections",
      () => createElement(AllCollections, { query: "", packs, onPick: () => {} }),
      { mustContain: ["Icons from every collection"] },
    );
    assertUiRender(
      "IconCollections/PackPicker",
      () => createElement(PackPicker, { filter: "", packs, onPick: () => {} }),
      { mustContain: ["More icons", "Search every collection"] },
    );
    assertUiRender("IconCollections/PackManager", () => createElement(PackManager), { allowEmpty: true });

    assertUiRender("IconPicker/Dialog-closed", () => createElement(IconPickerDialog), { allowEmpty: true });
    useStore.setState({ iconPicker: { slot: "icon:home", label: "Home icon" } });
    assertUiRender("IconPicker/Dialog-open", () => createElement(IconPickerDialog), { mustContain: ["Home icon"] });
    assertUiRender("IconPicker/ContextMenu", () => createElement(IconContextMenu), { allowEmpty: true });
    assertUiRender("IconPicker/IconsPanel", () => createElement(IconsPanel), { repeats: 4, maxMs: 90 });
  });

  it("renders UpdatesPanel, About, BugReportModal, FeatureRequestBox, Docs and Markdown", () => {
    assertUiRender("UpdatesPanel/panel", () => createElement(UpdatesPanel), { mustContain: ["Check"] });
    assertUiRender("About/panel", () => createElement(About), { mustContain: ["44.10"] });
    assertUiRender(
      "BugReportModal/modal",
      () => createElement(BugReportModal, { name: "crash-test.txt", onClose: () => {} }),
      { mustContain: ["Review bug report before sending", "Send bug report"] },
    );
    assertUiRender("FeatureRequestBox/box", () => createElement(FeatureRequestBox), {
      mustContain: ["Request"],
    });
    assertUiRender("Docs/Docs", () => createElement(Docs), {
      repeats: 4,
      maxMs: 120,
      mustContain: ["Search the documentation"],
    });
    assertUiRender(
      "Docs/Markdown",
      () =>
        createElement(Markdown, {
          text: "# Heading\n\nA paragraph with `code` and [link](TRANSFERS.md#pause).\n\n- item 1\n- item 2",
          open: () => {},
        }),
      { repeats: 6, maxMs: 60, mustContain: ["Heading", "code"] },
    );
  });

  it("gives Settings controls adequate width so dropdown values like Comfortable never truncate", async () => {
    const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
      readFileSync: (p: URL, enc: string) => string;
    };
    const appCss = readFileSync(new URL("../../../src/styles/app.css", import.meta.url), "utf8").replace(/\r\n/g, "\n");
    expect(appCss).toContain(".setting .cs-trigger, .setting select { min-width: 175px;");
    expect(appCss).toContain(".setting-text { display: flex; flex-direction: column; gap: 3px; flex: 1 1 260px;");
    expect(appCss).toContain(".settings-nav .search-box { width: 100%; min-width: 0;");
  });
});
