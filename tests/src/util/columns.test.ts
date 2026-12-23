import { describe, expect, it } from "vitest";
import {
  canFill,
  columnDef,
  DEFAULT_ORDER,
  hideColumn,
  moveColumn,
  moveColumnTo,
  normalizeSet,
  setFromLegacyWidths,
  showColumn,
  widthOf,
} from "../../../src/util/columns";
import { assertPerformanceTarget } from "../../helpers/strictHarness";

describe("columns catalog and normalization", () => {
  it("pins Name first, drops duplicates/unknown IDs, and clamps malformed widths", () => {
    const clean = normalizeSet({
      order: ["size", "name", "size", "unknown_col", "frameSize", 42],
      widths: {
        name: -50,
        size: Number.NaN,
        type: Number.POSITIVE_INFINITY,
        frameSize: 99999,
        fakeCol: 200,
      },
    });

    expect(clean.order).toEqual(["name", "size", "frameSize"]);
    expect(clean.widths.name).toBe(columnDef("name")!.min);
    expect(clean.widths.frameSize).toBe(1200);
    expect(clean.widths.size).toBeUndefined();
    expect(clean.widths.type).toBeUndefined();
    expect(clean.widths.fakeCol).toBeUndefined();
  });

  it("handles corrupted non-object inputs and legacy widths without crashing", () => {
    expect(normalizeSet(null).order).toEqual(DEFAULT_ORDER);
    expect(normalizeSet("broken").order).toEqual(DEFAULT_ORDER);
    const legacy = setFromLegacyWidths({ name: 500, size: 150, extra: "bad" });
    expect(legacy.order).toEqual(DEFAULT_ORDER);
    expect(widthOf(legacy, "name")).toBe(500);
    expect(widthOf(legacy, "size")).toBe(150);
  });

  it("protects Name position on hide/move and filters disk columns on remote paths", () => {
    let s = showColumn({ order: [...DEFAULT_ORDER], widths: {} }, "frameSize");
    expect(hideColumn(s, "name").order[0]).toBe("name");
    expect(moveColumn(s, "name", 1)).toBe(s);
    expect(moveColumn(s, "modified", -1)).toBe(s);

    s = moveColumnTo(s, "frameSize", 0); // must clamp to index >= 1, keeping Name at 0
    expect(s.order[0]).toBe("name");
    expect(s.order[1]).toBe("frameSize");

    expect(canFill(columnDef("name")!, { remote: true })).toBe(true);
    expect(canFill(columnDef("frameSize")!, { remote: true })).toBe(false);
    expect(canFill(columnDef("frameSize")!, { remote: false })).toBe(true);
  });

  it("normalizes 5,000 column sets inside strict 40ms budget", () => {
    assertPerformanceTarget("columns.normalize_5k", 40, () => {
      for (let i = 0; i < 5_000; i++) {
        normalizeSet({ order: ["name", "size", "frameSize", "audioCodec"], widths: { size: 120 + (i % 50) } });
      }
    });
  });
});
