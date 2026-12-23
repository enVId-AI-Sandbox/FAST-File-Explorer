import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useDragView } from "../../../src/dnd";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { useMerge } from "../../../src/util/mergeWindows";
import { BatchRename } from "../../../src/components/BatchRename";
import { CommandPalette } from "../../../src/components/CommandPalette";
import { ConnectServer } from "../../../src/components/ConnectServer";
import { ContextMenu, GlobalContextMenu } from "../../../src/components/ContextMenu";
import { GoToDialog } from "../../../src/components/GoToDialog";
import { MacAccessHelp, MacAccessNote, MacAccessPanel, MacAccessPrompt } from "../../../src/components/MacAccess";
import { MergeOffer } from "../../../src/components/MergeOffer";
import { NetworkSignIn } from "../../../src/components/NetworkSignIn";
import { Notices } from "../../../src/components/Notices";
import {
  Dialog,
  DragOverlay,
  isLocalPropertiesTarget,
  OpenWithDialog,
  parseDetailsArchiveFlag,
  PropertiesDialog,
  Toast,
} from "../../../src/components/Overlays";
import { PermissionsDialog } from "../../../src/components/PermissionsDialog";
import { QuickSearchModal } from "../../../src/components/QuickSearchModal";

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

describe("UI Dialogs, Overlays, Context Menus & Notices", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => {
    useDragView.setState({ view: null });
    useMerge.setState({ hover: false, offer: null });
    teardownUiTestEnv();
  });

  it("renders Overlays (Dialog, Toast, PropertiesDialog, DragOverlay, OpenWithDialog) closed and open", () => {
    assertUiRender("Overlays/Dialog-closed", () => createElement(Dialog), { allowEmpty: true });
    assertUiRender("Overlays/Toast-closed", () => createElement(Toast), { allowEmpty: true });
    assertUiRender("Overlays/Properties-closed", () => createElement(PropertiesDialog), { allowEmpty: true });
    assertUiRender("Overlays/Drag-closed", () => createElement(DragOverlay), { allowEmpty: true });
    assertUiRender("Overlays/OpenWith-closed", () => createElement(OpenWithDialog), { allowEmpty: true });

    useStore.setState({
      dialog: {
        title: "Create folder",
        message: "Enter folder name",
        input: "New Folder",
        buttons: [{ id: "ok", label: "Create", primary: true }, { id: "cancel", label: "Cancel" }],
        resolve: () => {},
      },
      toast: "Copied 3 items",
      properties: ["C:\\Users\\test\\report.pdf"],
      openWith: { path: "C:\\Users\\test\\archive.zip", reason: "No handler assigned" },
    });
    useDragView.setState({ view: { x: 100, y: 120, label: "report.pdf", count: 3, ok: true, text: "Copy" } });

    assertUiRender("Overlays/Dialog-open", () => createElement(Dialog), { mustContain: ["Create folder", "Enter folder name"] });
    assertUiRender("Overlays/Toast-open", () => createElement(Toast), { mustContain: ["Copied 3 items"] });
    assertUiRender("Overlays/Properties-open", () => createElement(PropertiesDialog), {
      mustContain: ["Properties", "Read-only", "Hidden", "Archive", "Permissions", "Open OS Properties"],
    });
    expect(isLocalPropertiesTarget(["C:\\Users\\test\\report.pdf"])).toBe("C:\\Users\\test\\report.pdf");
    expect(isLocalPropertiesTarget(["/home/user/notes.txt"])).toBe("/home/user/notes.txt");
    expect(isLocalPropertiesTarget(["C:\\a", "C:\\b"])).toBeNull();
    expect(isLocalPropertiesTarget(["ssh://server/var/log"])).toBeNull();
    expect(isLocalPropertiesTarget(["archive:C:\\demo.zip!/"])).toBeNull();
    expect(parseDetailsArchiveFlag(["Hidden", "Archive"])).toBe(true);
    expect(parseDetailsArchiveFlag(["Read-only"])).toBe(false);
    assertUiRender("Overlays/Drag-open", () => createElement(DragOverlay), { mustContain: ["report.pdf"] });
    assertUiRender("Overlays/OpenWith-open", () => createElement(OpenWithDialog), { mustContain: ["archive.zip"] });
  });

  it("renders ContextMenu and GlobalContextMenu with submenus and separators", () => {
    assertUiRender("ContextMenu/Global-closed", () => createElement(GlobalContextMenu), { allowEmpty: true });
    assertUiRender(
      "ContextMenu/menu",
      () =>
        createElement(ContextMenu, {
          menu: {
            x: 100,
            y: 120,
            items: [
              { id: "open", label: "Open", icon: "folderOpen", run: () => {} },
              { id: "delete", label: "Delete", icon: "trash", danger: true, separatorBefore: true, run: () => {} },
            ],
          },
          onClose: () => {},
        }),
      { repeats: 6, maxMs: 90, mustContain: ["Open", "Delete"] },
    );
  });

  it("renders GoToDialog, CommandPalette, and QuickSearchModal cleanly under heap budgets", () => {
    assertUiRender("GoToDialog/open", () => createElement(GoToDialog, { onClose: () => {} }), {
      repeats: 5,
      maxMs: 90,
      mustContain: ["Go to folder"],
    });
    assertUiRender(
      "CommandPalette/open",
      () => createElement(CommandPalette, { onClose: () => {}, onDispatchKeyCommand: () => {} }),
      { repeats: 5, maxMs: 90, mustContain: ["Command palette"] },
    );
    assertUiRender(
      "QuickSearchModal/open",
      () => createElement(QuickSearchModal, { initialScope: "C:\\Users\\test", initialMode: "tree", onClose: () => {} }),
      { repeats: 5, maxMs: 90, mustContain: ["Spotlight search"] },
    );
  });

  it("renders ConnectServer, NetworkSignIn, PermissionsDialog, BatchRename, and MergeOffer", () => {
    assertUiRender("ConnectServer/closed", () => createElement(ConnectServer), { allowEmpty: true });
    useStore.setState({ connect: { url: "sftp://demo.example.com:22/home" } });
    assertUiRender("ConnectServer/open", () => createElement(ConnectServer), {
      mustContain: ["Connect to server", "SFTP"],
    });

    assertUiRender("NetworkSignIn/closed", () => createElement(NetworkSignIn), { allowEmpty: true });
    useStore.setState({ signIn: { preselect: ["Z:\\"] } });
    assertUiRender("NetworkSignIn/open", () => createElement(NetworkSignIn), { mustContain: ["Sign in"] });

    assertUiRender("PermissionsDialog/closed", () => createElement(PermissionsDialog), { allowEmpty: true });
    useStore.setState({ permissionsFor: "C:\\Users\\test\\report.pdf" });
    assertUiRender("PermissionsDialog/open", () => createElement(PermissionsDialog), {
      mustContain: ["Permissions", "System view"],
    });

    assertUiRender("BatchRename/closed", () => createElement(BatchRename), { allowEmpty: true });
    useStore.setState({
      batchRename: {
        dir: "C:\\Users\\test",
        items: [{ name: "a.txt", isDir: false, modified: 1700000000 }],
        siblings: ["a.txt", "b.txt"],
      },
    });
    assertUiRender("BatchRename/open", () => createElement(BatchRename), { mustContain: ["Rename", "{name}"] });

    assertUiRender("MergeOffer/closed", () => createElement(MergeOffer), { allowEmpty: true });
    useMerge.setState({
      hover: false,
      offer: { source: "Other Window", tabs: [{ id: "m-1", location: "C:\\Users\\test" }] },
    });
    assertUiRender("MergeOffer/open", () => createElement(MergeOffer), { mustContain: ["Take tabs from the other window"] });
  });

  it("renders MacAccess components across macOS and non-macOS hosts cleanly", () => {
    setupUiTestEnv("macos");
    assertUiRender("MacAccess/Prompt", () => createElement(MacAccessPrompt), { allowEmpty: true });
    assertUiRender("MacAccess/Panel", () => createElement(MacAccessPanel), { allowEmpty: true });
    assertUiRender("MacAccess/Note", () => createElement(MacAccessNote), { allowEmpty: true });
    assertUiRender(
      "MacAccess/Help",
      () => createElement(MacAccessHelp, { error: "Operation not permitted (os error 1)" }),
      { allowEmpty: true },
    );
  });

  it("renders Notices panel with badge toggle and popup notices", () => {
    useStore.setState({
      noticesOpen: true,
      unreadNotices: 2,
      notices: [
        { id: 1, kind: "info", title: "Scan ready", detail: "Indexed 1,200 files", at: Date.now(), popup: true },
        { id: 2, kind: "error", title: "Transfer failed", detail: "Permission denied", at: Date.now(), popup: true },
      ],
    });
    assertUiRender("Notices/open-badge", () => createElement(Notices), {
      repeats: 5,
      maxMs: 90,
      mustContain: ["Scan ready", "Transfer failed"],
    });
  });
});
