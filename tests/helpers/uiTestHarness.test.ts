import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Select, computeMenuRect, nextOptionIndex } from "../../src/components/CustomSelect";
import { FileIcon, Icon, iconNames } from "../../src/components/Icons";
import { PerfSlider } from "../../src/components/PerfSlider";
import { Tooltips } from "../../src/components/Tooltip";
import { MOBILE_PERF_PRESETS, PERF_PRESETS } from "../../src/settings/presets";
import { recordStrictError } from "./strictConsole";
import { assertUiRender, setupUiTestEnv, teardownUiTestEnv } from "./uiTestHarness";

vi.mock("react-dom", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-dom")>()),
  createPortal: (node: ReactNode) => node,
}));

describe("UI test harness & primitive smoke checks", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("renders Select strictly across desktop, disabled and empty states", () => {
    const html = assertUiRender(
      "Select/default",
      () =>
        createElement(Select, {
          value: "details",
          options: [
            { value: "details", label: "Details", hint: "Full columns" },
            { value: "icons", label: "Icons" },
            { value: "tiles", label: "Tiles", disabled: true },
          ],
          onChange: () => {},
          ariaLabel: "View mode",
        }),
      { mustContain: ["Details", "aria-label=\"View mode\""] },
    );
    expect(html).toContain("role=\"combobox\"");

    const rect = computeMenuRect(
      { left: 100, top: 700, bottom: 728, width: 120 },
      { width: 1280, height: 740 },
      6,
    );
    if (!rect.placedAbove) {
      recordStrictError("CustomSelect", `Menu near bottom viewport edge did not flip above trigger: ${JSON.stringify(rect)}`);
      expect(rect.placedAbove).toBe(true);
    }
    expect(nextOptionIndex([{ value: "a", label: "A", disabled: true }, { value: "b", label: "B" }], -1, 1)).toBe(1);
  });

  it("renders Icon & FileIcon cleanly for all iconNames and file kinds under tight memory/latency caps", () => {
    const html = assertUiRender(
      "Icons/all",
      () =>
        createElement(
          "div",
          null,
          ...iconNames().map((name) => createElement(Icon, { key: name, name, size: 16 })),
          createElement(FileIcon, { kind: "folder", name: "Downloads", size: 32, full: true }),
          createElement(FileIcon, { kind: "folder", name: "Custom", size: 16, full: false }),
          createElement(FileIcon, { kind: "file", name: "photo.png", size: 32 }),
          createElement(FileIcon, { kind: "file", name: "video.mp4", size: 16 }),
        ),
      { repeats: 8, maxMs: 120, maxHeapMb: 12, mustContain: ["data-icon-slot=\"place:downloads\""] },
    );
    expect(html.length).toBeGreaterThan(500);
  });

  it("renders PerfSlider for desktop and mobile presets cleanly", () => {
    assertUiRender(
      "PerfSlider/desktop",
      () =>
        createElement(PerfSlider, {
          presets: PERF_PRESETS,
          index: 2,
          recIndex: 4,
          usedIndex: 1,
          mobile: false,
          onPick: () => {},
        }),
      { mustContain: [PERF_PRESETS[2].name, "Step 3 of"] },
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

  it("renders Tooltips cleanly without mounting errors", () => {
    assertUiRender("Tooltips/initial", () => createElement(Tooltips), { allowEmpty: true });
  });
});
