import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Select, computeMenuRect, nextOptionIndex } from "../../../src/components/CustomSelect";
import { FLUENT } from "../../../src/components/fluentIcons";
import { FileIcon, Icon, iconNames } from "../../../src/components/Icons";
import { PerfSlider } from "../../../src/components/PerfSlider";
import { PickBar } from "../../../src/components/PickBar";
import { ScanActivity } from "../../../src/components/ScanActivity";
import { Thumb } from "../../../src/components/Thumb";
import { Tooltips } from "../../../src/components/Tooltip";
import { MOBILE_PERF_PRESETS, PERF_PRESETS } from "../../../src/settings/presets";
import { useStore } from "../../../src/store";
import { recordStrictError } from "../../helpers/strictConsole";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";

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

describe("UI Primitives & Shared Controls", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders Icons & FileIcon across outline and fluent styles with fluent coverage", () => {
    const fluentNames = iconNames().filter((name) => typeof FLUENT[name]?.d?.length === "number");
    expect(fluentNames.length).toBeGreaterThan(20);

    assertUiRender(
      "Icons/outline",
      () =>
        createElement(
          "div",
          null,
          ...iconNames().map((name) => createElement(Icon, { key: name, name, size: 16 })),
          createElement(FileIcon, { kind: "folder", name: "Downloads", size: 32, full: true }),
          createElement(FileIcon, { kind: "folder", name: "Documents", size: 16, full: false }),
          createElement(FileIcon, { kind: "file", name: "report.pdf", size: 32 }),
          createElement(FileIcon, { kind: "file", name: "clip.mp4", size: 16 }),
        ),
      { repeats: 10, maxMs: 120, maxHeapMb: 12, mustContain: ["data-icon-slot=\"place:downloads\""] },
    );

    const cur = useStore.getState().settings!;
    useStore.setState({
      settings: {
        ...cur,
        appearance: { ...cur.appearance, style: { ...cur.appearance.style, icons: "fluent" } },
      },
    });
    const fluentName = fluentNames[0] ?? "back";
    assertUiRender(
      "Icons/fluent",
      () => createElement(Icon, { name: fluentName, size: 20 }),
      { mustContain: ["data-set=\"fluent\""] },
    );
  });

  it("renders CustomSelect with empty, disabled and multi-group states", () => {
    assertUiRender(
      "Select/grouped",
      () =>
        createElement(Select, {
          value: "details",
          options: [
            { value: "details", label: "Details", group: "Layout" },
            { value: "grid", label: "Grid", group: "Layout" },
            { value: "miller", label: "Miller", group: "Layout", disabled: true },
          ],
          onChange: () => {},
          ariaLabel: "Layout view",
        }),
      { mustContain: ["role=\"combobox\"", "Details"] },
    );

    const rect = computeMenuRect(
      { left: 20, top: 720, bottom: 748, width: 140 },
      { width: 1024, height: 760 },
      8,
    );
    if (!rect.placedAbove) {
      recordStrictError("Select/flip", `Expected menu to flip above trigger at bottom edge: ${JSON.stringify(rect)}`);
      expect(rect.placedAbove).toBe(true);
    }
    expect(nextOptionIndex([{ value: "a", label: "A", disabled: true }, { value: "b", label: "B" }], 0, 1)).toBe(1);
  });

  it("renders PerfSlider cleanly on desktop and mobile", () => {
    assertUiRender(
      "PerfSlider/desktop",
      () =>
        createElement(PerfSlider, {
          presets: PERF_PRESETS,
          index: 3,
          recIndex: 4,
          usedIndex: 3,
          mobile: false,
          onPick: () => {},
        }),
      { mustContain: [PERF_PRESETS[3].name, "In use"] },
    );

    assertUiRender(
      "PerfSlider/mobile",
      () =>
        createElement(PerfSlider, {
          presets: MOBILE_PERF_PRESETS,
          index: 1,
          recIndex: 1,
          mobile: true,
          onPick: () => {},
        }),
      { mustContain: ["Recommended for this device"] },
    );
  });

  it("renders PickBar in inactive, file-pick and folder-pick states", () => {
    assertUiRender("PickBar/closed", () => createElement(PickBar), { allowEmpty: true });

    useStore.setState({
      picker: { kind: "file", title: "Choose background image", done: () => {} },
      selection: ["C:\\Users\\test\\wall.png"],
    });
    assertUiRender("PickBar/file", () => createElement(PickBar), {
      mustContain: ["Choose background image", "role=\"region\""],
    });

    useStore.setState({
      picker: { kind: "folder", title: "Choose target folder", done: () => {} },
      selection: [],
    });
    assertUiRender("PickBar/folder", () => createElement(PickBar), {
      mustContain: ["Choose target folder", "Choose"],
    });
  });

  it("renders ScanActivity with inactive and live drive telemetry", () => {
    assertUiRender(
      "ScanActivity/no-activity",
      () =>
        createElement(ScanActivity, {
          path: "C:\\",
          progress: {
            path: "C:\\",
            entries: 1200,
            files: 1000,
            bytes: 128_000_000,
            elapsedSecs: 2,
          },
        }),
      { allowEmpty: true },
    );

    assertUiRender(
      "ScanActivity/live",
      () =>
        createElement(ScanActivity, {
          path: "C:\\",
          progress: {
            path: "C:\\",
            entries: 15_000,
            files: 12_000,
            bytes: 2_500_000_000,
            elapsedSecs: 4,
            expectedTotal: 60_000,
            estimateSource: "snapshot",
            activity: { readBps: 45_000_000, writeBps: 2_000_000 },
          },
        }),
      { mustContain: ["drive busy", "about 60,000 items in all"] },
    );
  });

  it("renders Thumb across folders, images and unknown documents under tight perf bounds", () => {
    assertUiRender(
      "Thumb/batch",
      () =>
        createElement(
          "div",
          null,
          createElement(Thumb, { path: "C:\\Users\\test\\Docs", name: "Docs", isDir: true, modified: 1700000000, size: 0, view: "large" }),
          createElement(Thumb, { path: "C:\\Users\\test\\pic.png", name: "pic.png", isDir: false, modified: 1700000000, size: 4096, iconSize: 48, view: "medium" }),
          createElement(Thumb, { path: "C:\\Users\\test\\readme.txt", name: "readme.txt", isDir: false, modified: null, size: 128, view: "details" }),
        ),
      { repeats: 6, maxMs: 90, maxHeapMb: 12, mustContain: ["file-icon"] },
    );
  });

  it("renders Tooltips safely", () => {
    assertUiRender("Tooltips/idle", () => createElement(Tooltips), { allowEmpty: true });
  });
});
