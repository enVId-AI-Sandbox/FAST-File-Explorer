import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DOC_PAGES, searchDocs } from "../../../src/docs/pages";
import { Markdown, slug } from "../../../src/docs/markdown";
import { useStore } from "../../../src/store";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { About } from "../../../src/components/About";
import { BugReportModal } from "../../../src/components/BugReportModal";
import { Docs } from "../../../src/components/Docs";
import { FeatureRequestBox } from "../../../src/components/FeatureRequestBox";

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

describe("Docs, Markdown Engine, About & Opt-in/Opt-out Feedback Telemetry UI", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders EVERY bundled documentation page cleanly through Markdown within memory/latency limits", () => {
    expect(DOC_PAGES.length).toBeGreaterThanOrEqual(4);
    for (const page of DOC_PAGES) {
      assertUiRender(
        `Docs/page-${page.id}`,
        () => createElement(Markdown, { text: page.text, open: () => {} }),
        { repeats: 2, maxMs: 120, maxHeapMb: 18 },
      );
    }
    expect(slug("Heading With Spaces & Caps")).toBe("heading-with-spaces-caps");
    expect(searchDocs("transfer").length).toBeGreaterThan(0);
    assertUiRender("Docs/shell", () => createElement(Docs), { mustContain: ["Search the documentation"] });
  });

  it("renders About diagnostics summary cleanly across desktop and Android hosts", () => {
    for (const os of ["windows", "macos", "linux", "android"] as const) {
      setupUiTestEnv(os);
      assertUiRender(`About/${os}`, () => createElement(About), {
        repeats: 3,
        maxMs: 90,
        mustContain: ["44.10"],
      });
    }
  });

  it("renders BugReportModal (metrics opt-out toggle) and FeatureRequestBox (metrics opt-in toggle)", () => {
    const s = structuredClone(useStore.getState().settings!);
    useStore.setState({
      settings: {
        ...s,
        advanced: {
          ...s.advanced,
          "feedback.bugIncludeMetrics": false,
          "feedback.featureIncludeMetrics": true,
        },
      },
    });
    assertUiRender(
      "BugReportModal/opt-out",
      () => createElement(BugReportModal, { name: "crash-1.log", onClose: () => {} }),
      { mustContain: ["Review bug report before sending", "Preparing redacted preview"] },
    );
    assertUiRender("FeatureRequestBox/opt-in", () => createElement(FeatureRequestBox), {
      mustContain: ["telemetry", "Send"],
    });
  });
});
