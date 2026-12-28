import { beforeEach, describe, expect, it } from "vitest";
import {
  clearAllTabScrolls,
  forgetTabScrolls,
  getSplitScroll,
  getTabScroll,
  rememberSplitScroll,
  rememberTabScroll,
  shiftTabScrolls,
  truncateTabScrollsAfter,
} from "../../../src/util/scrollMemory";

describe("scrollMemory", () => {
  beforeEach(() => clearAllTabScrolls());

  it("keeps scroll positions isolated per tabId and historyIndex", () => {
    rememberTabScroll("tab-a", 0, 420);
    rememberTabScroll("tab-a", 1, 960);
    rememberTabScroll("tab-b", 0, 120);

    expect(getTabScroll("tab-a", 0)).toBe(420);
    expect(getTabScroll("tab-a", 1)).toBe(960);
    expect(getTabScroll("tab-b", 0)).toBe(120);
    // A brand-new tab ID starts at 0 even for the same folder.
    expect(getTabScroll("tab-new", 0)).toBe(0);
  });

  it("clamps negative/non-finite offsets and deletes zero entries", () => {
    rememberTabScroll("tab-a", 0, 300);
    rememberTabScroll("tab-a", 0, 0);
    expect(getTabScroll("tab-a", 0)).toBe(0);
    rememberTabScroll("tab-a", 1, -50);
    rememberTabScroll("tab-a", 2, Number.NaN);
    expect(getTabScroll("tab-a", 1)).toBe(0);
    expect(getTabScroll("tab-a", 2)).toBe(0);
  });

  it("truncates forward history on branch navigation", () => {
    rememberTabScroll("tab-a", 0, 100);
    rememberTabScroll("tab-a", 1, 200);
    rememberTabScroll("tab-a", 2, 300);
    truncateTabScrollsAfter("tab-a", 1);
    expect(getTabScroll("tab-a", 0)).toBe(100);
    expect(getTabScroll("tab-a", 1)).toBe(200);
    expect(getTabScroll("tab-a", 2)).toBe(0);
  });

  it("shifts indices when history is trimmed from the front", () => {
    rememberTabScroll("tab-a", 0, 100);
    rememberTabScroll("tab-a", 1, 250);
    rememberTabScroll("tab-a", 2, 400);
    shiftTabScrolls("tab-a", 1);
    expect(getTabScroll("tab-a", 0)).toBe(250);
    expect(getTabScroll("tab-a", 1)).toBe(400);
    expect(getTabScroll("tab-a", 2)).toBe(0);
  });

  it("forgets closed tabs only when explicitly evicted", () => {
    rememberTabScroll("tab-a", 0, 512);
    forgetTabScrolls("tab-a");
    expect(getTabScroll("tab-a", 0)).toBe(0);
  });

  it("tracks split-pane scroll offsets independently", () => {
    rememberSplitScroll("split:1:c:/docs", 700);
    expect(getSplitScroll("split:1:c:/docs")).toBe(700);
    expect(getSplitScroll("split:2:c:/docs")).toBe(0);
  });
});
