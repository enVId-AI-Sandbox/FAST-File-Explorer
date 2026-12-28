import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { buildBreadcrumbs } from "../../../src/components/AddressBreadcrumbs";
import { ADVANCED } from "../../../src/settings/advanced";
import { SETTINGS } from "../../../src/settings/schema";
import { useStore } from "../../../src/store";
import { presetsFor } from "../../../src/util/splitLayout";
import { clearAllTabScrolls, getTabScroll, rememberTabScroll } from "../../../src/util/scrollMemory";
import {
  activeTabOf,
  applyPreset,
  closeAllPanes,
  moveTab,
  moveTabToPreset,
  paneCount,
  splitTabs,
  useSplit,
} from "../../../src/split/state";
import { setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";

describe("split navBarMode setting & tab history preservation", () => {
  beforeEach(() => {
    setupUiTestEnv("windows");
    closeAllPanes();
    clearAllTabScrolls();
  });

  afterEach(() => {
    closeAllPanes();
    clearAllTabScrolls();
    teardownUiTestEnv();
  });

  it("exposes split.navBarMode in Appearance settings with shared and perPane options", () => {
    const advDef = ADVANCED.find((d) => d.key === "split.navBarMode");
    expect(advDef).toBeDefined();
    expect(advDef?.default).toBe("shared");
    expect(advDef?.control.type).toBe("select");
    if (advDef?.control.type === "select") {
      expect(advDef.control.options.map((o) => o.value)).toEqual(["shared", "perPane"]);
    }

    const schemaDef = SETTINGS.find((d) => d.key === "advanced.split.navBarMode");
    expect(schemaDef).toBeDefined();
    expect(schemaDef?.section).toBe("Appearance");
    expect(schemaDef?.control.type).toBe("select");
    if (schemaDef?.control.type === "select") {
      expect(schemaDef.control.options.map((o) => o.value)).toEqual(["shared", "perPane"]);
    }
  });

  it("preserves back/forward folder history and scroll positions when splitting a main tab", () => {
    useStore.getState().newTab("C:\\Users\\test\\Docs", {
      history: ["fast://home", "C:\\Users\\test", "C:\\Users\\test\\Docs", "C:\\Users\\test\\Docs\\Sub", "sftp://srv/x"],
      historyIndex: 2,
    });
    const mainTab = useStore.getState().tabs.find((t) => t.id === useStore.getState().activeTab)!;
    expect(mainTab.location).toBe("C:\\Users\\test\\Docs");

    expect(moveTab({ slot: 0, tabId: mainTab.id }, { target: 0, side: "right" })).toBe(true);
    expect(paneCount()).toBe(2);
    const splitTab = activeTabOf(1)!;
    expect(splitTab.path).toBe("C:\\Users\\test\\Docs");
    // Non-folder entries (fast://home, sftp://...) are stripped so split panes never try to list them.
    expect(splitTab.back).toEqual(["C:\\Users\\test"]);
    expect(splitTab.fwd).toEqual(["C:\\Users\\test\\Docs\\Sub"]);
  });

  it("preserves exact history and scroll offsets across split -> split and split -> main merges", () => {
    useStore.getState().newTab("C:\\Alpha\\B", {
      history: ["C:\\Alpha", "C:\\Alpha\\B", "C:\\Alpha\\B\\C"],
      historyIndex: 1,
    });
    const mainId = useStore.getState().activeTab!;
    rememberTabScroll(mainId, 1, 420);
    rememberTabScroll(mainId, 0, 120);

    // Split via chooser/preset path (moveTabToPreset).
    const twoPane = presetsFor(2)[0];
    expect(moveTabToPreset({ slot: 0, tabId: mainId }, twoPane.id)).toBe(true);
    const slot1Tab = activeTabOf(1)!;
    expect(slot1Tab.back).toEqual(["C:\\Alpha"]);
    expect(slot1Tab.fwd).toEqual(["C:\\Alpha\\B\\C"]);
    expect(getTabScroll(`pane:1:${slot1Tab.id}`, 1)).toBe(420);
    expect(getTabScroll(`pane:1:${slot1Tab.id}`, 0)).toBe(120);

    // Merge back to slot 0 and verify full history + scroll restoration.
    expect(moveTab({ slot: 1, tabId: slot1Tab.id }, { target: 0, side: "merge" })).toBe(true);
    const restored = useStore.getState().tabs.find((t) => t.id === useStore.getState().activeTab)!;
    expect(restored.history).toEqual(["C:\\Alpha", "C:\\Alpha\\B", "C:\\Alpha\\B\\C"]);
    expect(restored.historyIndex).toBe(1);
    expect(restored.location).toBe("C:\\Alpha\\B");
    expect(getTabScroll(restored.id, 1)).toBe(420);
    expect(getTabScroll(restored.id, 0)).toBe(120);
  });

  it("preserves history when entering split view via applyPreset and splitTabs", () => {
    useStore.getState().newTab("C:\\Projects\\App", {
      history: ["C:\\Projects", "C:\\Projects\\App", "C:\\Projects\\App\\src"],
      historyIndex: 1,
    });
    applyPreset(presetsFor(2)[0]);
    expect(activeTabOf(1)?.back).toEqual(["C:\\Projects"]);
    expect(activeTabOf(1)?.fwd).toEqual(["C:\\Projects\\App\\src"]);

    closeAllPanes();
    useStore.getState().newTab("C:\\Media\\Raw", {
      history: ["C:\\Media", "C:\\Media\\Raw"],
      historyIndex: 1,
    });
    const mediaId = useStore.getState().activeTab!;
    expect(splitTabs([{ slot: 0, tabId: mediaId }])).toBe(1);
    expect(activeTabOf(1)?.back).toEqual(["C:\\Media"]);
    expect(activeTabOf(1)?.path).toBe("C:\\Media\\Raw");
  });

  it("clamps historyIndex cleanly in store.newTab when out of bounds", () => {
    useStore.getState().newTab("C:\\Fallback", {
      history: ["C:\\One", "C:\\Two"],
      historyIndex: 99,
    });
    const tab = useStore.getState().tabs.find((t) => t.id === useStore.getState().activeTab)!;
    expect(tab.historyIndex).toBe(1);
    expect(tab.location).toBe("C:\\Two");
    expect(useSplit.getState().tree).toBe(0);
  });

  it("wires shared vs perPane navigation bars across Toolbar, SplitPane, SplitArea and App", async () => {
    const nodeFs = "node:fs";
    const fs = await import(/* @vite-ignore */ nodeFs);
    const chrome = fs.readFileSync(new URL("../../../src/components/Chrome.tsx", import.meta.url), "utf8") as string;
    const panes = fs.readFileSync(new URL("../../../src/components/Panes.tsx", import.meta.url), "utf8") as string;
    const app = fs.readFileSync(new URL("../../../src/App.tsx", import.meta.url), "utf8") as string;
    const split = fs.readFileSync(new URL("../../../src/components/Split.tsx", import.meta.url), "utf8") as string;

    expect(chrome).toContain("trackingSplit = splitAllowed && splitCount > 1 && focusedSlot > 0 && !!splitTab");
    expect(panes).toContain("export function PaneNavBar");
    expect(panes).toContain('navBarMode === "perPane" && (');
    expect(split).toContain("mainNavBar?: React.ReactNode");
    expect(app).toContain('const hideAddress = splitCount > 1 && splitNavMode === "perPane"');
    expect(app).toContain('if (hideAddress) return null;');
    expect(app).toContain('!(id === "address" && hideAddress)');
  });

  it("builds clickable ancestor breadcrumbs for split pane paths and wires editing shortcut focus", async () => {
    const trail = buildBreadcrumbs({
      location: "U:\\Erick Tran\\Games\\Roblox - Topic\\Tower Battles\\old vids",
      drives: [
        {
          mount: "U:\\",
          name: "media",
          fs: "NTFS",
          total: 1000,
          free: 500,
          kind: "fixed",
          removable: false,
        } as never,
      ],
      appearance: { hideNetworkAddress: true } as never,
      thisPcLabel: "This PC",
      titleFor: (loc) => loc,
    });
    expect(trail.map((c) => c.path)).toEqual([
      "fast://thispc",
      "fast://thispc",
      "U:\\",
      "U:\\Erick Tran",
      "U:\\Erick Tran\\Games",
      "U:\\Erick Tran\\Games\\Roblox - Topic",
      "U:\\Erick Tran\\Games\\Roblox - Topic\\Tower Battles",
      "U:\\Erick Tran\\Games\\Roblox - Topic\\Tower Battles\\old vids",
    ]);

    const nodeFs = "node:fs";
    const fs = await import(/* @vite-ignore */ nodeFs);
    const panes = fs.readFileSync(new URL("../../../src/components/Panes.tsx", import.meta.url), "utf8") as string;
    const splitState = fs.readFileSync(new URL("../../../src/split/state.ts", import.meta.url), "utf8") as string;
    const app = fs.readFileSync(new URL("../../../src/App.tsx", import.meta.url), "utf8") as string;
    expect(panes).toContain("<AddressBreadcrumbs");
    expect(panes).toContain("fast:focus-pane-address");
    expect(splitState).toContain("fast:focus-pane-address");
    expect(app).toContain("fast:focus-pane-address");
  });
});
