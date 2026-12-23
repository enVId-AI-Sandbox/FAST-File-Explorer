import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import { SECTIONS } from "../../../src/settings/schema";
import { UI_PRESETS, applyUiPreset } from "../../../src/settings/presets";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { BatchRename } from "../../../src/components/BatchRename";
import { ConnectServer } from "../../../src/components/ConnectServer";
import { MobileApp } from "../../../src/components/Mobile";
import { Dialog } from "../../../src/components/Overlays";
import { PerfPresetsPanel, UiPresetsPanel } from "../../../src/components/PresetPanels";
import { SettingsView } from "../../../src/components/SettingsView";
import { Setup } from "../../../src/components/Setup";
import { Tools } from "../../../src/components/Tools";
import type { ToolTab } from "../../../src/components/toolsOpen";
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

describe("Exhaustive Settings Sections, Server Protocols, File Tools, Dialogs & Mobile Screens", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders every SettingsView section individually on desktop (and macOS permissions on macOS)", () => {
    for (const sec of SECTIONS) {
      setupUiTestEnv(sec === "macOS permissions" ? "macos" : "windows");
      useStore.setState({ settingsSection: sec, settingsQuery: "" });
      assertUiRender(
        `SettingsSection/${sec}`,
        () => createElement(SettingsView, { detached: false }),
        { repeats: 2, maxMs: 140, maxHeapMb: 20, mustContain: [sec.replace(/&/g, "&amp;")] },
      );
    }
  });

  it("renders ConnectServer across SMB, FTP, FTPS, SFTP, SSH and WebDAV URLs", () => {
    const urls = [
      "smb://fileserver.local/shared",
      "ftp://anonymous@ftp.local:21/pub",
      "ftps://admin@secure.local:990/drop",
      "sftp://deploy@prod.local:22/srv/www",
      "ssh://root@box.local:22/etc",
      "https://user@cloud.local/remote.php/dav",
    ];
    for (const url of urls) {
      useStore.setState({ connect: { url } });
      assertUiRender(`ConnectServer/${url.split("://")[0]}`, () => createElement(ConnectServer), {
        mustContain: ["Connect to server"],
      });
    }
  });

  it("renders Tools dialog across all 7 file tool tabs cleanly", () => {
    const tabs: ToolTab[] = ["compareFiles", "compareDirs", "duplicates", "split", "encode", "convert", "grep"];
    for (const tab of tabs) {
      useStore.setState({
        tools: {
          tab,
          folder: "C:\\Users\\test",
          paths: ["C:\\Users\\test\\a.txt", "C:\\Users\\test\\b.txt"],
          serial: 1,
        },
      });
      assertUiRender(`Tools/${tab}`, () => createElement(Tools), { repeats: 2, maxMs: 90 });
    }
  });

  it("renders Dialog variants (select, secret passphrase, danger confirmation) and BatchRename conflict state", () => {
    useStore.setState({
      dialog: {
        title: "Choose transfer option",
        message: "Select handling mode:",
        select: {
          label: "Collision rule",
          options: [
            { value: "skip", label: "Skip existing" },
            { value: "replace", label: "Replace" },
          ],
        },
        secret: { label: "Enter vault passphrase" },
        buttons: [{ id: "ok", label: "Apply", primary: true, danger: true }, { id: "cancel", label: "Cancel" }],
        resolve: () => {},
      },
    });
    assertUiRender("Dialog/select-and-secret", () => createElement(Dialog), {
      mustContain: ["Choose transfer option", "Enter vault passphrase", "Collision rule", "data-danger=\"true\""],
    });

    useStore.setState({
      batchRename: {
        dir: "C:\\Users\\test",
        items: [
          { name: "a.txt", isDir: false, modified: 1_700_000_000 },
          { name: "b.txt", isDir: false, modified: 1_700_000_000 },
        ],
        siblings: ["a.txt", "b.txt", "existing.txt"],
      },
    });
    assertUiRender("BatchRename/multi-items", () => createElement(BatchRename), {
      mustContain: ["a.txt", "b.txt"],
    });
  });

  it("renders Setup, PerfPresetsPanel, UiPresetsPanel, UpdatesPanel and MobileApp across screens & mobile looks", () => {
    assertUiRender("Setup/desktop-laptop", () => createElement(Setup), { repeats: 2, maxMs: 90 });
    assertUiRender("PerfPresets/roomy-desktop", () => createElement(PerfPresetsPanel, { roomy: true }));
    assertUiRender("UiPresets/compact-desktop", () => createElement(UiPresetsPanel, { compact: true }));
    assertUiRender("UpdatesPanel/desktop", () => createElement(UpdatesPanel));

    for (const lookId of ["google", "samsung", "apple"] as const) {
      setupUiTestEnv("android");
      const preset = UI_PRESETS.find((p) => p.id === lookId)!;
      const s = structuredClone(useStore.getState().settings!);
      applyUiPreset(s, preset, true);
      useStore.setState({ settings: s });

      for (const loc of ["fast://home", "fast://drives", "/home/test", "fast://search?q=doc"]) {
        assertUiRender(
          `MobileApp/${lookId}-${loc.replace(/[^a-z0-9]/gi, "_")}`,
          () => createElement(MobileApp, { location: loc, overlays: null }),
          { repeats: 2, maxMs: 120 },
        );
      }
    }
    setupUiTestEnv("android");
    assertUiRender("UpdatesPanel/mobile", () => createElement(UpdatesPanel));
  });
});
