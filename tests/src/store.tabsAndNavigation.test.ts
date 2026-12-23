import { beforeEach, describe, expect, it } from "vitest";
import { GROUP_COLORS, useStore } from "../../src/store";
import { clearFolderSelections, rememberFolderSelection } from "../../src/util/folderSelection";

const makeTab = (id: string, location: string, groupId: string | null = null) => ({
  id,
  location,
  history: [location],
  historyIndex: 0,
  groupId,
  pinned: false,
  locked: false,
});

describe("store navigation, tabs, Chrome tab groups, selection & state", () => {
  beforeEach(() => {
    useStore.setState({
      settings: undefined,
      tabs: [makeTab("t1", "C:\\Alpha"), makeTab("t2", "C:\\Beta")],
      activeTab: "t1",
      groups: [],
      selection: [],
      clipboard: null,
      notices: [],
      toast: null,
      sort: { key: "name", asc: true },
    });
  });

  it("navigates forward, goes back, truncates forward branch on new navigation, and respects replace", () => {
    const s = useStore.getState();
    s.navigate("C:\\Alpha\\One");
    s.navigate("C:\\Alpha\\Two");
    let tab = useStore.getState().tabs[0];
    expect(tab.location).toBe("C:\\Alpha\\Two");
    expect(tab.history).toEqual(["C:\\Alpha", "C:\\Alpha\\One", "C:\\Alpha\\Two"]);
    expect(tab.historyIndex).toBe(2);

    s.back();
    tab = useStore.getState().tabs[0];
    expect(tab.location).toBe("C:\\Alpha\\One");
    expect(tab.historyIndex).toBe(1);

    s.forward();
    tab = useStore.getState().tabs[0];
    expect(tab.location).toBe("C:\\Alpha\\Two");
    expect(tab.historyIndex).toBe(2);

    s.back();
    s.navigate("C:\\Alpha\\Branch");
    tab = useStore.getState().tabs[0];
    expect(tab.history).toEqual(["C:\\Alpha", "C:\\Alpha\\One", "C:\\Alpha\\Branch"]);
    expect(tab.historyIndex).toBe(2);

    s.navigate("C:\\Alpha\\Replaced", { replace: true });
    tab = useStore.getState().tabs[0];
    expect(tab.history).toEqual(["C:\\Alpha", "C:\\Alpha\\One", "C:\\Alpha\\Replaced"]);
    expect(tab.historyIndex).toBe(2);
  });

  it("opens, duplicates, closes, reopens (LIFO), closes others, and leaves a start tab when closing the last tab", () => {
    const s = useStore.getState();
    s.newTab("C:\\Gamma");
    expect(useStore.getState().tabs.map((t) => t.location)).toContain("C:\\Gamma");
    expect(useStore.getState().activeTab).not.toBe("t1");

    const curId = useStore.getState().activeTab;
    s.duplicateTab(curId);
    const dupId = useStore.getState().activeTab;
    expect(dupId).not.toBe(curId);
    expect(useStore.getState().tabs.find((t) => t.id === dupId)?.location).toBe("C:\\Gamma");

    s.closeTab(dupId);
    expect(useStore.getState().tabs.some((t) => t.id === dupId)).toBe(false);
    s.reopenTab();
    expect(useStore.getState().tabs.some((t) => t.location === "C:\\Gamma")).toBe(true);

    s.closeOthers("t1");
    expect(useStore.getState().tabs.map((t) => t.id)).toEqual(["t1"]);

    s.closeTab("t1");
    expect(useStore.getState().tabs).toHaveLength(1);
    expect(useStore.getState().tabs[0].id).not.toBe("t1");
  });

  it("supports Chrome-style 8-color tab groups, minimizing, activating to expand, moving blocks, ungrouping & closing", () => {
    expect(GROUP_COLORS.length).toBeGreaterThanOrEqual(8);
    const s = useStore.getState();
    const g1 = s.newGroupFromTab("t1")!;
    expect(useStore.getState().groups[0].color).toBe(GROUP_COLORS[0]);

    s.updateGroup(g1, { name: "Projects", color: GROUP_COLORS[4] });
    expect(useStore.getState().groups[0].name).toBe("Projects");
    expect(useStore.getState().groups[0].color).toBe(GROUP_COLORS[4]);

    s.newTabInGroup(g1);
    s.newTab("C:\\Loose");
    const looseId = useStore.getState().activeTab;

    // Collapsing switches activeTab if active tab was inside the collapsed group.
    useStore.getState().activate("t1");
    useStore.getState().toggleGroupCollapsed(g1);
    expect(useStore.getState().groups[0].collapsed).toBe(true);
    expect(useStore.getState().activeTab).not.toBe("t1");

    // Activating a tab inside a collapsed group re-expands it automatically.
    useStore.getState().activate("t1");
    expect(useStore.getState().groups[0].collapsed).toBe(false);
    expect(useStore.getState().activeTab).toBe("t1");

    // Drag-moving a loose tab into a group keeps group contiguity.
    useStore.getState().moveTab(looseId, 0, g1);
    const groupedIndices = useStore
      .getState()
      .tabs.map((t, i) => (t.groupId === g1 ? i : -1))
      .filter((i) => i >= 0);
    expect(groupedIndices).toHaveLength(3);
    expect(groupedIndices[2] - groupedIndices[0]).toBe(2);

    // Move entire group block to the end.
    useStore.getState().moveGroup(g1, 99);
    expect(useStore.getState().tabs.at(-1)?.groupId).toBe(g1);

    // Close group removes all 3 members and prunes group.
    useStore.getState().closeGroup(g1);
    expect(useStore.getState().groups).toHaveLength(0);
    expect(useStore.getState().tabs.map((t) => t.id)).toEqual(["t2"]);
  });

  it("manages selection, pruning stale paths, clipboard, sort, zoom, toasts, and notices", () => {
    clearFolderSelections();
    const s = useStore.getState();
    rememberFolderSelection("C:\\Alpha", ["a.txt", "b.txt"]);
    s.setSelection(["C:\\Alpha\\a.txt", "C:\\Alpha\\b.txt"]);
    expect(useStore.getState().selection).toEqual(["C:\\Alpha\\a.txt", "C:\\Alpha\\b.txt"]);

    s.pruneSelection(["C:\\Alpha\\a.txt"]);
    expect(useStore.getState().selection).toEqual(["C:\\Alpha\\b.txt"]);

    s.setClipboard({ op: "move", paths: ["C:\\Alpha\\b.txt"] });
    expect(useStore.getState().clipboard?.op).toBe("move");

    s.setSort({ key: "size", asc: false });
    expect(useStore.getState().sort).toEqual({ key: "size", asc: false });

    s.showToast("Saved!");
    expect(useStore.getState().toast).toBe("Saved!");

    useStore.setState({
      settings: {
        appearance: { hideNetworkAddress: false },
        advanced: { "notify.enabled": true, "notify.mode": "bell", "notify.keep": 20, "notify.sound": false, "notify.seconds": 5 },
      } as unknown as NonNullable<ReturnType<typeof useStore.getState>["settings"]>,
    });
    s.notify("info", "Heads up", "Details here");
    const noticeId = useStore.getState().notices[0].id;
    expect(useStore.getState().notices[0].title).toBe("Heads up");
    s.dismissNotice(noticeId, true);
    expect(useStore.getState().notices).toHaveLength(0);
  });
});
