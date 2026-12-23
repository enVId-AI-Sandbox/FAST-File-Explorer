import { createElement, type ComponentType, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Drive } from "../../../src/api";
import { presetsFor } from "../../../src/util/splitLayout";
import { closeAllPanes, applyPreset, useSplit } from "../../../src/split/state";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { DetailsPane } from "../../../src/components/DetailsPane";
import { FileView } from "../../../src/components/FileView";
import { MillerColumns, SplitPane } from "../../../src/components/Panes";
import { Mini, SplitArea } from "../../../src/components/Split";
import { DrivesView, HomeView, SearchView } from "../../../src/components/Views";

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

const RICH_DRIVES: Drive[] = [
  { name: "System", mount: "C:\\", fs: "NTFS", total: 1000 * 1024 ** 3, available: 420 * 1024 ** 3, media: "ssd", removable: false, readOnly: false, online: true },
  { name: "Archive", mount: "D:\\", fs: "NTFS", total: 4000 * 1024 ** 3, available: 1200 * 1024 ** 3, media: "hdd", removable: false, readOnly: false, online: true },
  { name: "USB Drive", mount: "E:\\", fs: "exFAT", total: 128 * 1024 ** 3, available: 90 * 1024 ** 3, media: "removable", removable: true, readOnly: false, online: true },
  { name: "NAS Media", mount: "Z:\\", fs: "SMB", total: 8000 * 1024 ** 3, available: 3100 * 1024 ** 3, media: "network", removable: false, readOnly: false, online: true, remote: "\\\\nas\\media" },
  { name: "Offline NAS", mount: "Y:\\", fs: "SMB", total: 2000 * 1024 ** 3, available: 0, media: "network", removable: false, readOnly: true, online: false, remote: "\\\\nas\\backup" },
];

describe("Exhaustive UI FileView, DetailsPane, DrivesView, SearchView & Split/Miller Panes", () => {
  beforeEach(() => {
    setupUiTestEnv("windows");
    closeAllPanes();
  });
  afterEach(() => {
    closeAllPanes();
    teardownUiTestEnv();
  });

  it("renders FileView across all 6 view levels, extra detail columns, checkboxes, archives and remote paths", () => {
    const base = structuredClone(useStore.getState().settings!);
    useStore.setState({
      columnSet: {
        order: ["name", "modified", "type", "size", "frameSize", "duration", "author"],
        widths: { name: 280, modified: 160, type: 120, size: 100, frameSize: 110, duration: 90, author: 140 },
      },
    });

    for (let viewLevel = 0; viewLevel <= 5; viewLevel++) {
      useStore.setState({
        settings: {
          ...base,
          appearance: { ...base.appearance, viewLevel },
          advanced: { ...base.advanced, "files.checkboxes": viewLevel % 2 === 0 },
        },
        selection: viewLevel === 0 ? ["C:\\Users\\test\\report.pdf"] : [],
      });
      assertUiRender(`FileView/level-${viewLevel}`, () => createElement(FileView, { path: "C:\\Users\\test" }), {
        repeats: 3,
        maxMs: 90,
      });
    }

    assertUiRender("FileView/archive", () => createElement(FileView, { path: "archive://C:/backup.zip!/photos" }));
    assertUiRender("FileView/remote", () => createElement(FileView, { path: "sftp://demo@files.local:22/srv" }));
  });

  it("renders DetailsPane across empty, single media/doc, large multi-selection, and embedded Properties modes", () => {
    const TypedDetailsPane = DetailsPane as ComponentType<{ paths?: string[]; embedded?: boolean }>;
    assertUiRender("DetailsPane/empty-list", () => createElement(TypedDetailsPane, { paths: [] }));
    assertUiRender("DetailsPane/video", () => createElement(TypedDetailsPane, { paths: ["C:\\Videos\\clip.mp4"] }), {
      mustContain: ["clip.mp4"],
    });
    assertUiRender("DetailsPane/archive", () => createElement(TypedDetailsPane, { paths: ["C:\\Archives\\backup.zip"] }), {
      mustContain: ["backup.zip"],
    });

    const many = Array.from({ length: 40 }, (_, i) => `C:\\Users\\test\\item_${i}.dat`);
    assertUiRender(
      "DetailsPane/multi-40-items",
      () => createElement(TypedDetailsPane, { paths: many, embedded: true }),
      { repeats: 5, maxMs: 90, maxHeapMb: 14, mustContain: ["40"] },
    );
  });

  it("renders DrivesView with empty state, rich local/network/removable drives, devices, bar/ring charts, and HomeView tips", () => {
    useStore.setState({ drives: [], devices: [], pins: [], recent: [], frequent: [] });
    assertUiRender("DrivesView/empty", () => createElement(DrivesView), { mustContain: ["Connect to server"] });
    assertUiRender("HomeView/empty", () => createElement(HomeView), { mustContain: ["Nothing pinned yet"] });

    const base = structuredClone(useStore.getState().settings!);
    useStore.setState({
      drives: RICH_DRIVES,
      devices: [
        { id: "dev-phone", name: "Pixel 9", maker: "Google", kind: "phone", path: null, connectable: true, open: null, note: "MTP device" },
        { id: "dev-cam", name: "EOS R5", maker: "Canon", kind: "camera", path: "F:\\DCIM", connectable: false, open: "explorer", note: "" },
      ],
    });

    for (const [chart, metric, hideNet] of [
      ["bar", "used", true],
      ["donut", "free", false],
    ] as const) {
      useStore.setState({
        settings: {
          ...base,
          appearance: { ...base.appearance, driveChart: chart, driveMetric: metric, hideNetworkAddress: hideNet },
        },
      });
      assertUiRender(`DrivesView/${chart}-${metric}`, () => createElement(DrivesView), {
        repeats: 4,
        maxMs: 90,
        mustContain: ["System", "USB Drive", "NAS Media", "Pixel 9"],
      });
    }
  });

  it("renders SearchView across scanning vs ready index states and all 3 scopes", () => {
    const ready = useStore.getState().indexStatus!;
    for (const mode of ["level", "tree", "global"] as const) {
      useStore.setState({ indexStatus: { ...ready, state: mode === "global" ? "scanning" : "ready", entries: 120_000 } });
      assertUiRender(
        `SearchView/${mode}`,
        () => createElement(SearchView, { query: "invoice", scope: mode === "global" ? null : "C:\\Users\\test", mode }),
        { repeats: 3, maxMs: 90 },
      );
    }
  });

  it("renders SplitArea and Mini up to 8 panes with nested row/col trees, SplitPane and deep MillerColumns", () => {
    applyPreset(presetsFor(2)[0]);
    applyPreset(presetsFor(3)[0]);
    applyPreset(presetsFor(4)[0]);
    expect(Object.keys(useSplit.getState().panes).length).toBeGreaterThanOrEqual(3);

    assertUiRender(
      "SplitArea/4-panes",
      () => createElement(SplitArea, { main: createElement("div", null, "Main Pane"), folder: "C:\\Users\\test", allowed: true }),
      { repeats: 4, maxMs: 90, mustContain: ["Main Pane"] },
    );
    assertUiRender("SplitPane/slot-1", () => createElement(SplitPane, { slot: 1, leftFolder: "C:\\Users\\test" }));
    assertUiRender("SplitPane/slot-2", () => createElement(SplitPane, { slot: 2, leftFolder: "C:\\Users\\test" }));

    assertUiRender(
      "Mini/8-pane-nested",
      () =>
        createElement(Mini, {
          tree: {
            dir: "row",
            shares: [0.4, 0.6],
            kids: [
              { dir: "col", shares: [0.5, 0.5], kids: [0, 1] },
              {
                dir: "row",
                shares: [0.5, 0.5],
                kids: [
                  { dir: "col", kids: [2, 3] },
                  { dir: "col", kids: [4, { dir: "row", kids: [5, { dir: "col", kids: [6, 7] }] }] },
                ],
              },
            ],
          },
        }),
      { mustContain: ["mini-branch", "data-main"] },
    );

    assertUiRender("MillerColumns/4-deep", () => createElement(MillerColumns, { path: "C:\\Users\\test\\Projects\\App" }), {
      repeats: 4,
      maxMs: 90,
      mustContain: ["miller"],
    });
  });
});
