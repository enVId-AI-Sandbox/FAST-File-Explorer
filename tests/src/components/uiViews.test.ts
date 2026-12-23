import { createElement, type ComponentType, type ReactNode } from "react";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import type { FileEntry } from "../../../src/api";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { ChooseDetails } from "../../../src/components/ChooseDetails";
import { ColumnFilter } from "../../../src/components/ColumnFilter";
import { DetailsPane } from "../../../src/components/DetailsPane";
import { FileView } from "../../../src/components/FileView";
import { MobileApp } from "../../../src/components/Mobile";
import { SelectGroup } from "../../../src/components/SelectGroup";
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

const SAMPLE_ENTRIES: FileEntry[] = [
  { name: "Projects", isDir: true, isSymlink: false, isHidden: false, size: 0, modified: 1_700_000_000, created: 1_699_000_000 },
  { name: "report.pdf", isDir: false, isSymlink: false, isHidden: false, size: 128_400, modified: 1_700_100_000, created: 1_699_500_000 },
  { name: "photo.png", isDir: false, isSymlink: false, isHidden: false, size: 2_048_000, modified: 1_700_200_000, created: 1_699_600_000 },
];

describe("UI Views, File Browser, DetailsPane & MobileApp", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders FileView across Details, List and Large Icons modes", () => {
    const baseSettings = structuredClone(useStore.getState().settings!);
    for (const viewLevel of [0, 1, 2]) {
      useStore.setState({
        settings: {
          ...baseSettings,
          appearance: { ...baseSettings.appearance, viewLevel },
        },
        selection: ["C:\\Users\\test\\report.pdf"],
      });
      assertUiRender(
        `FileView/level-${viewLevel}`,
        () => createElement(FileView, { path: "C:\\Users\\test" }),
        { repeats: 4, maxMs: 90, maxHeapMb: 14 },
      );
    }
  });

  it("renders HomeView, DrivesView, and SearchView cleanly", () => {
    assertUiRender("Views/HomeView", () => createElement(HomeView), {
      repeats: 5,
      maxMs: 90,
      mustContain: ["Pinned", "Recent"],
    });
    assertUiRender("Views/DrivesView", () => createElement(DrivesView), {
      repeats: 5,
      maxMs: 90,
      mustContain: ["Local Disk", "NAS Media"],
    });
    assertUiRender(
      "Views/SearchView",
      () => createElement(SearchView, { query: "report", scope: "C:\\Users\\test", mode: "tree" }),
      { repeats: 4, maxMs: 90 },
    );
  });

  it("renders DetailsPane across single selection, multi-selection, and embedded folder modes", () => {
    const TypedDetailsPane = DetailsPane as ComponentType<{ paths?: string[]; embedded?: boolean }>;
    assertUiRender(
      "DetailsPane/folder",
      () => createElement(TypedDetailsPane, { paths: ["C:\\Users\\test"] }),
      { repeats: 4, maxMs: 90 },
    );
    assertUiRender(
      "DetailsPane/single-file",
      () => createElement(TypedDetailsPane, { paths: ["C:\\Users\\test\\report.pdf"] }),
      { mustContain: ["report.pdf"] },
    );
    assertUiRender(
      "DetailsPane/multi-select",
      () => createElement(TypedDetailsPane, { paths: ["C:\\Users\\test\\report.pdf", "C:\\Users\\test\\photo.png"], embedded: true }),
      { repeats: 5, maxMs: 90, mustContain: ["2"] },
    );
  });

  it("renders ChooseDetails, ColumnFilter, and SelectGroup cleanly", () => {
    assertUiRender("ChooseDetails/closed", () => createElement(ChooseDetails), { allowEmpty: true });
    useStore.setState({ chooseDetailsOpen: true });
    assertUiRender("ChooseDetails/open", () => createElement(ChooseDetails), {
      repeats: 4,
      maxMs: 90,
      mustContain: ["Choose details", "Name"],
    });

    assertUiRender(
      "ColumnFilter/facets",
      () =>
        createElement(ColumnFilter, {
          label: "Kind",
          x: 160,
          y: 120,
          facets: [
            ["Document", 12],
            ["Image", 4],
          ],
          selected: ["Document"],
          loading: false,
          onChange: () => {},
          onClose: () => {},
        }),
      { mustContain: ["Document", "Image"] },
    );

    assertUiRender(
      "SelectGroup/select",
      () =>
        createElement(SelectGroup, {
          mode: "select",
          entries: SAMPLE_ENTRIES,
          folder: "C:\\Users\\test",
          onApply: () => {},
          onClose: () => {},
        }),
      { mustContain: ["Select group", "2 of 3 items in this folder match"] },
    );
  });

  it("renders MobileApp on Android cleanly within tight mobile memory ceilings", () => {
    setupUiTestEnv("android");
    assertUiRender(
      "Mobile/MobileApp",
      () =>
        createElement(MobileApp, {
          location: "/home/test",
          overlays: createElement("div", { "data-mobile-overlay": "1" }, "Overlay"),
        }),
      { repeats: 5, maxMs: 120, maxHeapMb: 18, mustContain: ["data-mobile-overlay"] },
    );
  });
});
