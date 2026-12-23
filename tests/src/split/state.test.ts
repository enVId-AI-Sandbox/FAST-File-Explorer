import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { presetsFor } from "../../../src/util/splitLayout";
import { setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { assertPerformanceTarget } from "../../helpers/strictHarness";
import {
  activeTabOf,
  applyPreset,
  closeAllPanes,
  closeOtherPaneTabs,
  closePane,
  closePaneTab,
  ensurePanes,
  evenOutPanes,
  focusedFolder,
  focusedPane,
  focusPane,
  paneCommand,
  navigatePane,
  openPaneTab,
  otherPane,
  paneCount,
  plainFolder,
  reorderPaneTab,
  stepPane,
  useSplit,
} from "../../../src/split/state";

describe("split/state multi-pane state transitions, sanitization & perf budgets", () => {
  beforeEach(() => {
    setupUiTestEnv("windows");
    closeAllPanes();
  });
  afterEach(() => {
    closeAllPanes();
    teardownUiTestEnv();
  });

  it("sanitizes remote, archive and app locations back to home folder", () => {
    expect(plainFolder("fast://home")).toBe("C:\\Users\\test");
    expect(plainFolder("sftp://host/path")).toBe("C:\\Users\\test");
    expect(plainFolder("archive://C:/arch.zip!/dir")).toBe("C:\\Users\\test");
    expect(plainFolder("C:\\Projects")).toBe("C:\\Projects");
  });

  it("applies presets up to multiple panes, manages pane tabs/history and cleans closed slots", () => {
    const twoPane = presetsFor(2)[0];
    applyPreset(twoPane);
    expect(paneCount()).toBe(2);
    expect(focusedPane()).toBe(1);

    const threePane = presetsFor(3)[0];
    applyPreset(threePane);
    expect(paneCount()).toBe(3);

    ensurePanes("C:\\Users\\test");
    navigatePane(1, "C:\\Users\\test\\Docs");
    navigatePane(1, "C:\\Users\\test\\Docs\\Sub");
    expect(activeTabOf(1)?.path).toBe("C:\\Users\\test\\Docs\\Sub");
    stepPane(1, -1);
    expect(activeTabOf(1)?.path).toBe("C:\\Users\\test\\Docs");
    stepPane(1, 1);
    expect(activeTabOf(1)?.path).toBe("C:\\Users\\test\\Docs\\Sub");

    openPaneTab(1, "C:\\Temp", 0);
    const tabs = useSplit.getState().panes[1].tabs;
    expect(tabs.length).toBe(2);
    reorderPaneTab(1, tabs[0].id, 1);
    closeOtherPaneTabs(1, tabs[0].id);
    expect(useSplit.getState().panes[1].tabs.length).toBe(1);

    focusPane(2);
    expect(otherPane(2, "C:\\Main").slot).toBe(1);

    evenOutPanes();
    closePaneTab(1, tabs[0].id);
    expect(paneCount()).toBe(2);
    closePane(2);
    expect(paneCount()).toBe(1);
  });

  it("executes 500 split navigation/tab operations within 90ms strict budget", () => {
    applyPreset(presetsFor(2)[0]);
    assertPerformanceTarget("split.500_nav_ops", 90, () => {
      for (let i = 0; i < 500; i++) {
        navigatePane(1, `C:\\Users\\test\\dir_${i}`);
        focusPane(i % 2);
      }
    });
  });

  it("routes paneCommand navigation, duplicate, and tab jumps to focused extra split pane", () => {
    applyPreset(presetsFor(2)[0]);
    navigatePane(1, "C:\\Users\\test\\Alpha");
    navigatePane(1, "C:\\Users\\test\\Alpha\\Sub");
    focusPane(1);
    expect(focusedFolder("C:\\Main")).toBe("C:\\Users\\test\\Alpha\\Sub");
    expect(paneCommand("back")).toBe(true);
    expect(activeTabOf(1)?.path).toBe("C:\\Users\\test\\Alpha");
    expect(paneCommand("forward")).toBe(true);
    expect(activeTabOf(1)?.path).toBe("C:\\Users\\test\\Alpha\\Sub");
    expect(paneCommand("goUp")).toBe(true);
    expect(activeTabOf(1)?.path).toBe("C:\\Users\\test\\Alpha");
    expect(paneCommand("duplicateTab")).toBe(true);
    expect(useSplit.getState().panes[1].tabs.length).toBe(2);
    expect(paneCommand("tab1")).toBe(true);
    expect(paneCommand("tabLast")).toBe(true);
    focusPane(0);
    expect(focusedFolder("C:\\Main")).toBe("C:\\Main");
    expect(paneCommand("back")).toBe(false);
  });
});
