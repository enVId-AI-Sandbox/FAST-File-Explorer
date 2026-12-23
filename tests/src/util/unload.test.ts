import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { autoLevel, planFor, unloadLevelOf, startUnloader, isSuspended, rememberScrolls, restoreScrolls } from "../../../src/util/unload";

const settings = (maxCacheMb: number, advanced: Record<string, unknown> = {}) => ({ performance: { maxCacheMb }, advanced }) as never;

describe("unload level", () => {
  it("follows the performance level when automatic: small caches unload aggressively, high tiers use minimal", () => {
    expect(autoLevel(settings(16))).toBe("aggressive");
    expect(autoLevel(settings(64))).toBe("aggressive");
    expect(autoLevel(settings(128))).toBe("balanced");
    expect(autoLevel(settings(512))).toBe("balanced");
    expect(autoLevel(settings(1024))).toBe("light");
    expect(autoLevel(settings(2048))).toBe("minimal");
    expect(autoLevel(settings(0))).toBe("minimal");
  });
  it("a phone uses at least 'light' and running on battery steps down to 'balanced' or 'aggressive'", () => {
    expect(autoLevel(settings(0), true)).toBe("light");
    expect(autoLevel(settings(256), true)).toBe("balanced");
    expect(autoLevel(settings(0), false, true)).toBe("balanced");
    expect(autoLevel(settings(256), false, true)).toBe("aggressive");
  });
  it("a level chosen in settings wins over the performance level", () => {
    expect(unloadLevelOf(settings(4096, { "perf.uiUnload": "aggressive" }))).toBe("aggressive");
    expect(unloadLevelOf(settings(16, { "perf.uiUnload": "off" }))).toBe("off");
    expect(unloadLevelOf(settings(16, { "perf.uiUnload": "minimal" }))).toBe("minimal");
    expect(unloadLevelOf(settings(16, { "perf.uiUnload": "auto" }))).toBe("aggressive");
    expect(unloadLevelOf(settings(16, { "perf.uiUnload": "nonsense" }))).toBe("aggressive");
  });
  it("scales timing and aggressiveness smoothly, and 'off' never unloads", () => {
    expect(planFor("off").afterMs).toBeNull();
    expect(planFor("minimal").unmountUi).toBe(false);
    expect(planFor("minimal").dropPictures).toBe(true);
    expect(planFor("light").afterMs!).toBeGreaterThan(planFor("balanced").afterMs!);
    expect(planFor("balanced").afterMs!).toBeGreaterThan(planFor("aggressive").afterMs!);
    expect(planFor("aggressive").afterMs).toBe(5_000);
    expect(planFor("aggressive").suspendWebview).toBe(true);
    expect(planFor("aggressive").trimBackendRam).toBe("aggressive");
  });
});

describe("the unloader", () => {
  let state: "visible" | "hidden";
  let handler: (() => void) | undefined;
  const doc = {
    get visibilityState() {
      return state;
    },
    addEventListener: (_: string, f: () => void) => void (handler = f),
    removeEventListener: () => void (handler = undefined),
    querySelectorAll: () => [],
    querySelector: () => null,
  } as unknown as Document;
  beforeEach(() => {
    vi.useFakeTimers();
    state = "visible";
  });
  afterEach(() => vi.useRealTimers());

  const go = (to: "visible" | "hidden") => {
    state = to;
    handler!();
  };

  it("takes the interface down after the wait, and puts it back when the window shows", () => {
    const calls: string[] = [];
    const stop = startUnloader(
      {
        settings: () => settings(16),
        mobile: () => false,
        before: () => calls.push("before"),
        after: () => calls.push("after"),
        dropPictures: () => calls.push("pictures"),
        onUnload: (p) => calls.push(`unload:${p.trimBackendRam}`),
        onRestore: () => calls.push("restore"),
      },
      doc,
    );
    go("hidden");
    vi.advanceTimersByTime(4_000);
    expect(isSuspended()).toBe(false);
    vi.advanceTimersByTime(2_000);
    expect(isSuspended()).toBe(true);
    expect(calls).toEqual(["before", "pictures", "unload:aggressive"]);
    go("visible");
    expect(isSuspended()).toBe(false);
    expect(calls.slice(-2)).toEqual(["after", "restore"]);
    stop();
  });

  it("trims caches on 'minimal' (high tiers) without unmounting UI so reopening stays immediate", () => {
    const calls: string[] = [];
    const stop = startUnloader(
      {
        settings: () => settings(0),
        mobile: () => false,
        before: () => calls.push("before"),
        after: () => calls.push("after"),
        dropPictures: () => calls.push("pictures"),
        onUnload: (p) => calls.push(`unload:${p.clearJsCaches}`),
        onRestore: () => calls.push("restore"),
      },
      doc,
    );
    go("hidden");
    vi.advanceTimersByTime(125_000);
    expect(isSuspended()).toBe(false);
    expect(calls).toEqual(["pictures", "unload:trim"]);
    go("visible");
    expect(calls).toEqual(["pictures", "unload:trim", "restore"]);
    stop();
  });

  it("coming back in time cancels it, and never unloads at 'off'", () => {
    const stop = startUnloader({ settings: () => settings(16), mobile: () => false }, doc);
    go("hidden");
    vi.advanceTimersByTime(2_000);
    go("visible");
    vi.advanceTimersByTime(60_000);
    expect(isSuspended()).toBe(false);
    stop();
    const stop2 = startUnloader({ settings: () => settings(16, { "perf.uiUnload": "off" }), mobile: () => false }, doc);
    go("hidden");
    vi.advanceTimersByTime(3_600_000);
    expect(isSuspended()).toBe(false);
    stop2();
  });

  it("wakes from suspended on window focus even before a visibilitychange event arrives", () => {
    const calls: string[] = [];
    let focusHandler: (() => void) | undefined;
    const win = {
      addEventListener: (_: string, fn: () => void) => void (focusHandler = fn),
      removeEventListener: () => void (focusHandler = undefined),
    };
    const docWithWin = {
      defaultView: win,
      get visibilityState() {
        return state;
      },
      addEventListener: (_: string, f: () => void) => void (handler = f),
      removeEventListener: () => void (handler = undefined),
      querySelectorAll: () => [],
      querySelector: () => null,
    } as unknown as Document;

    const stop = startUnloader(
      {
        settings: () => settings(16),
        mobile: () => false,
        before: () => calls.push("before"),
        after: () => calls.push("after"),
        onRestore: () => calls.push("restore"),
      },
      docWithWin,
    );
    go("hidden");
    vi.advanceTimersByTime(6_000);
    expect(isSuspended()).toBe(true);
    focusHandler?.();
    expect(isSuspended()).toBe(false);
    expect(calls).toEqual(["before", "after", "restore"]);
    stop();
  });

  it("scroll helpers do nothing without areas to keep", () => {
    expect(() => {
      rememberScrolls(doc);
      restoreScrolls(doc);
    }).not.toThrow();
  });
});

describe("keeping the selection", () => {
  it("hands back only the names inside the folder, and more than once", async () => {
    const { keepSelection, takeSelection } = await import("../../../src/util/unload");
    const parent = (p: string) => p.slice(0, p.lastIndexOf("/"));
    const name = (p: string) => p.slice(p.lastIndexOf("/") + 1);
    keepSelection(["/a/x.txt", "/a/y.txt", "/b/z.txt"]);
    expect(takeSelection("/a", parent, name)).toEqual(["x.txt", "y.txt"]);
    expect(takeSelection("/a", parent, name)).toEqual(["x.txt", "y.txt"]);
    expect(takeSelection("/c", parent, name)).toBeNull();
    keepSelection([]);
    expect(takeSelection("/a", parent, name)).toBeNull();
  });
});
