import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useStore } from "../../src/store";
import { setupUiTestEnv, teardownUiTestEnv } from "../helpers/uiTestHarness";
import { assertPerformanceTarget } from "../helpers/strictHarness";

describe("store.ts tab groups, pins, settings undo/redo session, notices & perf budgets", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("manages tab lifecycle, tab groups, closing and reopening cleanly", () => {
    const s = useStore.getState();
    const initialCount = s.tabs.length;

    s.newTab("C:\\Projects");
    expect(useStore.getState().tabs.length).toBe(initialCount + 1);
    const createdId = useStore.getState().activeTab;

    const groupId = useStore.getState().newGroupFromTab(createdId);
    expect(groupId).not.toBeNull();
    useStore.getState().updateGroup(groupId!, { name: "Dev Group", color: "#3b82f6" });
    useStore.getState().toggleGroupCollapsed(groupId!);
    expect(useStore.getState().groups.find((g) => g.id === groupId)?.collapsed).toBe(true);

    useStore.getState().newTabInGroup(groupId!);
    expect(useStore.getState().tabs.filter((t) => t.groupId === groupId).length).toBe(2);

    const dupBefore = useStore.getState().tabs.length;
    useStore.getState().duplicateTab(createdId);
    expect(useStore.getState().tabs.length).toBe(dupBefore + 1);

    const doomed = useStore.getState().activeTab;
    useStore.getState().closeTab(doomed);
    expect(useStore.getState().closedTabs.length).toBeGreaterThanOrEqual(1);
    useStore.getState().reopenTab();
    expect(useStore.getState().tabs.some((t) => t.id === doomed)).toBe(true);

    useStore.getState().closeGroup(groupId!);
    expect(useStore.getState().groups.some((g) => g.id === groupId)).toBe(false);
  });

  it("manages pins (togglePin, pinAt, movePin) without duplicates", () => {
    const s = useStore.getState();
    s.togglePin("C:\\Work", false);
    s.togglePin("C:\\Docs", false);
    expect(useStore.getState().pins.some((p) => p.path === "C:\\Work")).toBe(true);

    s.pinAt("C:\\Media", 0, false);
    expect(useStore.getState().pins[0].path).toBe("C:\\Media");

    s.movePin(0, 2);
    expect(useStore.getState().pins[1].path).toBe("C:\\Media");

    s.togglePin("C:\\Media", false);
    expect(useStore.getState().pins.some((p) => p.path === "C:\\Media")).toBe(false);
  });

  it("supports settings undo, redo, undoAll and discard cleanly", () => {
    vi.useFakeTimers();
    try {
      const s = useStore.getState();
      s.beginSettingsSession();
      const startShowHidden = useStore.getState().settings!.general.showHidden;

      s.updateSettings((cfg) => {
        cfg.general.showHidden = !startShowHidden;
      });
      vi.advanceTimersByTime(1_100);
      s.updateSettings((cfg) => {
        cfg.appearance.density = "comfortable";
      });
      expect(useStore.getState().settingsUndoDepth).toBe(2);

      useStore.getState().undoSettings();
      expect(useStore.getState().settings!.appearance.density).toBe("compact");
      expect(useStore.getState().settingsRedoDepth).toBe(1);

      useStore.getState().redoSettings();
      expect(useStore.getState().settings!.appearance.density).toBe("comfortable");

      useStore.getState().undoAllSettings();
      expect(useStore.getState().settings!.general.showHidden).toBe(startShowHidden);
      useStore.getState().endSettingsSession();
    } finally {
      vi.useRealTimers();
    }
  });

  it("handles 200 store notifications & tab activations within 80ms perf budget", () => {
    assertPerformanceTarget("store.200_notify_tab_ops", 80, () => {
      for (let i = 0; i < 200; i++) {
        useStore.getState().notify("info", `Event ${i}`, `Detail ${i}`);
      }
      expect(useStore.getState().unreadNotices).toBe(200);
      useStore.getState().clearNotices();
      expect(useStore.getState().unreadNotices).toBe(0);
    });
  });
});
