import { describe, expect, it } from "vitest";
import { chooseMenuColumns, clampMenuPos, splitMenuColumns, type MenuItem } from "../../../src/components/ContextMenu";

const item = (id: string, separatorBefore = false): MenuItem => ({ id, label: id, separatorBefore });

describe("clampMenuPos", () => {
  it("keeps menu inside the viewport when near bottom or right edge", () => {
    expect(clampMenuPos(120, 80, 240, 300, 1280, 720)).toEqual({ x: 120, y: 80 });
    expect(clampMenuPos(1200, 650, 240, 300, 1280, 720)).toEqual({ x: 1036, y: 416 });
    expect(clampMenuPos(-20, -10, 240, 300, 1280, 720)).toEqual({ x: 4, y: 4 });
    // With explicit 10px margin bottom clearance never hugs the taskbar or screen edge.
    expect(clampMenuPos(500, 680, 240, 200, 1280, 720, 0, undefined, 10)).toEqual({ x: 500, y: 510 });
  });

  it("flips nested submenus onto the left of the parent anchor when right space runs out", () => {
    expect(clampMenuPos(1150, 100, 220, 180, 1280, 720, 1, 920)).toEqual({ x: 702, y: 100 });
  });

  it("expands tall root menus into multiple columns on desktop viewports instead of forcing scrolling", () => {
    expect(chooseMenuColumns(10, 1280, 720, 0)).toBe(1);
    expect(chooseMenuColumns(28, 1280, 720, 0)).toBe(2);
    expect(chooseMenuColumns(48, 1280, 620, 0)).toBe(3);
    // Submenus stay single-column and ultra-narrow windows cap columns cleanly.
    expect(chooseMenuColumns(28, 1280, 720, 1)).toBe(1);
    expect(chooseMenuColumns(28, 360, 720, 0)).toBe(1);

    const items: MenuItem[] = Array.from({ length: 24 }, (_, i) => item(`m${i}`, i === 11));
    const cols = splitMenuColumns(items, 2);
    expect(cols).toHaveLength(2);
    expect(cols.flat().map((m) => m.id)).toEqual(items.map((m) => m.id));
    expect(cols[1][0].id).toBe("m11");
  });
});
