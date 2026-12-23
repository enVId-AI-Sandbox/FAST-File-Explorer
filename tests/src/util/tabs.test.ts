import { beforeEach, describe, expect, it } from "vitest";
import { useStore } from "../../../src/store";
import { moveGroupBlock } from "../../../src/util/tabs";

const t = (id: string, groupId: string | null = null) => ({ id, groupId });
const ids = (v: { id: string }[]) => v.map((x) => x.id).join("");

describe("moveGroupBlock", () => {
  const tabs = [t("a"), t("b", "g"), t("c", "g"), t("d"), t("e")];
  it("moves the whole group to the end", () => expect(ids(moveGroupBlock(tabs, "g", 3))).toBe("adebc"));
  it("moves the whole group to the front", () => expect(ids(moveGroupBlock(tabs, "g", 0))).toBe("bcade"));
  it("keeps members in order and clamps the index", () => expect(ids(moveGroupBlock(tabs, "g", 99))).toBe("adebc"));
  it("moves between other tabs", () => expect(ids(moveGroupBlock(tabs, "g", 2))).toBe("adbce"));
  it("ignores an unknown group", () => expect(moveGroupBlock(tabs, "x", 1)).toBe(tabs));
});

describe("Chrome-style tab groups & minimize in store", () => {
  beforeEach(() => {
    const first = {
      id: "t1",
      location: "C:\\Docs",
      history: ["C:\\Docs"],
      historyIndex: 0,
      groupId: null,
      pinned: false,
      locked: false,
    };
    const second = {
      id: "t2",
      location: "C:\\Work",
      history: ["C:\\Work"],
      historyIndex: 0,
      groupId: null,
      pinned: false,
      locked: false,
    };
    useStore.setState({
      tabs: [first, second],
      activeTab: "t1",
      groups: [],
      selection: [],
    });
  });

  it("creates, names, collapses (switching active tab), and auto-expands tab groups", () => {
    const s = useStore.getState();
    const gid = s.newGroupFromTab("t1");
    expect(gid).toBeTruthy();
    expect(useStore.getState().groups).toHaveLength(1);
    expect(useStore.getState().tabs[0].groupId).toBe(gid);

    useStore.getState().updateGroup(gid!, { name: "Work Docs", color: "#4cc2ff" });
    expect(useStore.getState().groups[0].name).toBe("Work Docs");

    // Minimizing the active group moves focus to the nearest uncollapsed tab.
    useStore.getState().toggleGroupCollapsed(gid!);
    expect(useStore.getState().groups[0].collapsed).toBe(true);
    expect(useStore.getState().activeTab).toBe("t2");

    // Activating a tab inside a collapsed group expands it automatically.
    useStore.getState().activate("t1");
    expect(useStore.getState().groups[0].collapsed).toBe(false);
    expect(useStore.getState().activeTab).toBe("t1");
  });

  it("adds new tabs inside a group, keeps group contiguity on drag move, ungroups, and closes groups", () => {
    const gid = useStore.getState().newGroupFromTab("t1")!;
    useStore.getState().newTabInGroup(gid);
    let st = useStore.getState();
    const groupTabs = st.tabs.filter((tab) => tab.groupId === gid);
    expect(groupTabs).toHaveLength(2);
    expect(st.activeTab).toBe(groupTabs[1].id);

    // Dragging an ungrouped tab into the group makes it grouped and contiguous.
    useStore.getState().moveTab("t2", 0, gid);
    st = useStore.getState();
    expect(st.tabs.filter((tab) => tab.groupId === gid)).toHaveLength(3);
    expect(st.tabs.find((tab) => tab.id === "t2")?.groupId).toBe(gid);

    // Ungrouping releases all tabs and prunes the empty group.
    useStore.getState().ungroupAll(gid);
    st = useStore.getState();
    expect(st.groups).toHaveLength(0);
    expect(st.tabs.every((tab) => tab.groupId === null)).toBe(true);

    // Closing a group removes all its member tabs while preserving ungrouped ones.
    const gid2 = useStore.getState().newGroupFromTab("t1")!;
    useStore.getState().moveTab(groupTabs[1].id, 1, gid2);
    useStore.getState().closeGroup(gid2);
    st = useStore.getState();
    expect(st.groups).toHaveLength(0);
    expect(st.tabs.map((tab) => tab.id)).toEqual(["t2"]);
  });
});
