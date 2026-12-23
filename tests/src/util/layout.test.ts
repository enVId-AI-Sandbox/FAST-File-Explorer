import { describe, expect, it } from "vitest";
import {
  DEFAULT_LAYOUT,
  moveTo,
  nudge,
  PANELS,
  panelsAt,
  RESIZABLE,
  resolveLayout,
  syncDetailsPane,
  zoneAt,
} from "../../../src/util/layout";
import { layoutNested, layoutTree, squarify } from "../../../src/util/treemap";

describe("window layout model and panel resizing", () => {
  it("resolves partial or corrupted layouts safely against defaults", () => {
    const clean = resolveLayout(null);
    expect(clean.sidebar.dock).toBe("left");
    expect(clean.details.dock).toBe("right");
    expect(RESIZABLE).toEqual(["details", "terminal"]);

    const patched = resolveLayout({
      details: { dock: "bottom", size: 99999 },
      sidebar: { dock: "invalid-dock", order: 99 },
    });
    expect(patched.details.dock).toBe("bottom");
    expect(patched.details.size).toBeLessThanOrEqual(700);
    expect(patched.sidebar.dock).toBe(DEFAULT_LAYOUT.sidebar.dock);
  });

  it("moves, reorders panels within docks, and keeps details dock in sync", () => {
    const moved = moveTo(DEFAULT_LAYOUT, "details", "left");
    expect(moved.details.dock).toBe("left");
    expect(panelsAt(moved, "left")).toEqual(["sidebar", "details"]);

    const nudged = nudge(moved, "details", -1);
    expect(panelsAt(nudged, "left")).toEqual(["details", "sidebar"]);
    expect(zoneAt(50, 5, 100, 100)).toBe("top");
    expect(zoneAt(5, 50, 100, 100)).toBe("left");
    expect(zoneAt(50, 50, 100, 100)).toBe("float");
    expect(PANELS.length).toBe(6);

    const before = { appearance: { layout: DEFAULT_LAYOUT, showDetailsPane: true } };
    const hidden = syncDetailsPane(before, {
      appearance: { layout: { ...DEFAULT_LAYOUT, details: { ...DEFAULT_LAYOUT.details, dock: "hidden" } }, showDetailsPane: true },
    });
    expect(hidden.appearance.showDetailsPane).toBe(false);
  });
});

describe("treemap layout geometry", () => {
  it("packs squarify rectangles inside bounds summing closely to container area", () => {
    const rects = squarify([60, 30, 10], { x: 0, y: 0, w: 200, h: 100 });
    expect(rects).toHaveLength(3);
    const totalArea = rects.reduce((s, r) => s + r.w * r.h, 0);
    expect(Math.round(totalArea)).toBe(200 * 100);

    const tree = {
      name: "root",
      path: "root",
      size: 100,
      isDir: true,
      types: [] as [number, number][],
      children: [
        { name: "a", path: "root/a", size: 70, isDir: false, types: [] as [number, number][], children: [] },
        { name: "b", path: "root/b", size: 30, isDir: false, types: [] as [number, number][], children: [] },
      ],
    };
    expect(layoutTree(tree, { x: 0, y: 0, w: 200, h: 100 }).length).toBe(2);
    expect(layoutNested(tree, { x: 0, y: 0, w: 200, h: 100 }).length).toBeGreaterThanOrEqual(2);
  });
});
