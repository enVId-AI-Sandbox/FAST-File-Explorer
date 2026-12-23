import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { CommandPalette, filterPaletteActions, type PaletteAction } from "../../../src/components/CommandPalette";
import { ContextMenu, GlobalContextMenu, MENU_CATALOG, clampMenuPos, closeGlobalContextMenu, openGlobalContextMenu } from "../../../src/components/ContextMenu";
import { GoToDialog, splitAutocompletePath } from "../../../src/components/GoToDialog";
import { DeleteGuardPanel, LocksPanel, SshLoginsPanel } from "../../../src/components/Locks";
import {
  computeUnixMode,
  mapAceLevelToOption,
  PermissionsDialog,
  WIN_ACL_LEVELS,
} from "../../../src/components/PermissionsDialog";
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

describe("Dialogs, ContextMenus, CommandPalette, GoTo, QuickSearch, Locks & Permissions", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => {
    closeGlobalContextMenu();
    teardownUiTestEnv();
  });

  it("validates ContextMenu positioning, catalog ids, submenus, checked/disabled/danger states & GlobalContextMenu", () => {
    expect(MENU_CATALOG.length).toBeGreaterThanOrEqual(8);
    const clamped = clampMenuPos(1200, 760, 220, 260, 1280, 800, 1, 980);
    expect(clamped.x).toBeLessThanOrEqual(1280 - 220 - 4);
    expect(clamped.y).toBeLessThanOrEqual(800 - 260 - 4);

    openGlobalContextMenu(64, 96, [
      { id: "open", label: "Open item", shortcut: "Enter", icon: "folderOpen", run: () => {} },
      { id: "hidden", label: "Show hidden files", checked: true, separatorBefore: true, run: () => {} },
      {
        id: "sendTo",
        label: "Send to",
        children: [{ id: "desk", label: "Desktop", run: () => {} }],
      },
      { id: "dis", label: "Unavailable", disabled: true, hint: "Locked", run: () => {} },
      { id: "del", label: "Delete permanently", danger: true, separatorBefore: true, run: () => {} },
    ]);

    assertUiRender("ContextMenu/Global-open", () => createElement(GlobalContextMenu), {
      repeats: 5,
      maxMs: 90,
      mustContain: ["Open item", "Send to", "Delete permanently", "role=\"menu\""],
    });

    assertUiRender(
      "ContextMenu/nested",
      () =>
        createElement(ContextMenu, {
          menu: {
            x: 100,
            y: 100,
            items: [{ id: "copy", label: "Copy", shortcut: "Ctrl+C", run: () => {} }],
          },
          onClose: () => {},
        }),
      { mustContain: ["Ctrl+C"] },
    );
  });

  it("validates GoToDialog tilde/path splitting and CommandPalette multi-term filtering", () => {
    const splitWin = splitAutocompletePath("~\\Docs\\rep", "C:\\Users\\test", "\\");
    expect(splitWin.parentDir).toBe("C:\\Users\\test\\Docs\\");
    expect(splitWin.prefix).toBe("rep");

    const actions: PaletteAction[] = [
      { id: "a1", label: "Analyze Storage Space", group: "Tools", aliases: ["treemap"], hotkey: "", run: () => {} },
      { id: "a2", label: "Open Terminal", group: "Tools", aliases: ["shell"], hotkey: "Ctrl+`", run: () => {} },
    ];
    expect(filterPaletteActions(actions, "tools treemap").map((a) => a.id)).toEqual(["a1"]);
    expect(filterPaletteActions(actions, "Ctrl+`").map((a) => a.id)).toEqual(["a2"]);

    assertUiRender("GoToDialog/render", () => createElement(GoToDialog, { onClose: () => {} }), {
      mustContain: ["Go to folder or path", "role=\"listbox\""],
    });
    assertUiRender(
      "CommandPalette/render",
      () => createElement(CommandPalette, { onClose: () => {}, onDispatchKeyCommand: () => {} }),
      { repeats: 4, maxMs: 90, mustContain: ["role=\"listbox\"", "Command palette"] },
    );
  });

  it("renders QuickSearchModal, PermissionsDialog, LocksPanel, DeleteGuardPanel and SshLoginsPanel", () => {
    assertUiRender(
      "QuickSearchModal/global",
      () => createElement(QuickSearchModal, { initialScope: null, initialMode: "global", onClose: () => {} }),
      { mustContain: ["Everywhere", "Folders", "Docs", "Images", "Code", "Media"] },
    );

    useStore.setState({ permissionsFor: "C:\\Users\\test\\script.sh" });
    assertUiRender("PermissionsDialog/open", () => createElement(PermissionsDialog), {
      mustContain: ["Permissions", "Reading permissions", "System view"],
    });

    assertUiRender("LocksPanel/full", () => createElement(LocksPanel), { mustContain: ["Loading"] });
    assertUiRender("DeleteGuardPanel/full", () => createElement(DeleteGuardPanel), { mustContain: ["Loading"] });
    assertUiRender("SshLoginsPanel/full", () => createElement(SshLoginsPanel), { mustContain: ["Save SSH key file location"] });
  });

  it("computes Unix chmod bitmasks and normalizes Windows ACL levels strictly", () => {
    expect(WIN_ACL_LEVELS.map((l) => l.value)).toEqual([
      "full",
      "modify",
      "read_execute",
      "read",
      "write",
    ]);
    expect(
      computeUnixMode({
        modeText: "-rwsr-sr-t",
        octal: "7755",
        uid: 1000,
        gid: 1000,
        setuid: true,
        setgid: true,
        sticky: true,
        ownerBits: { read: true, write: true, execute: true },
        groupBits: { read: true, write: false, execute: true },
        otherBits: { read: true, write: false, execute: true },
      }),
    ).toBe(0o7755);
    expect(
      computeUnixMode({
        modeText: "-rw-r--r--",
        octal: "0644",
        uid: 1000,
        gid: 1000,
        setuid: false,
        setgid: false,
        sticky: false,
        ownerBits: { read: true, write: true, execute: false },
        groupBits: { read: true, write: false, execute: false },
        otherBits: { read: true, write: false, execute: false },
      }),
    ).toBe(0o0644);
    expect(mapAceLevelToOption("Full control")).toBe("full");
    expect(mapAceLevelToOption("Modify")).toBe("modify");
    expect(mapAceLevelToOption("Read & execute")).toBe("read_execute");
    expect(mapAceLevelToOption("Write")).toBe("write");
    expect(mapAceLevelToOption("Read")).toBe("read");
  });
});
