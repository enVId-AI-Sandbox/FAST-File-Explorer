import { describe, expect, it } from "vitest";
import type { SizeNode } from "../../../src/api";
import { colorFor, layoutNested, layoutTree, squarify, typeColor } from "../../../src/util/treemap";

const file = (name: string, size: number): SizeNode => ({
  name,
  path: `C:\\${name}`,
  size,
  isDir: false,
  children: [],
  types: [],
});

describe("treemap layout & colors", () => {
  it("subdivides rectangles proportionally inside bounds and handles zero/empty inputs cleanly", () => {
    expect(squarify([], { x: 0, y: 0, w: 100, h: 100 })).toEqual([]);
    expect(squarify([0, 0], { x: 0, y: 0, w: 100, h: 100 }).every((r) => r.w === 0 && r.h === 0)).toBe(true);

    const rects = squarify([60, 30, 10], { x: 10, y: 20, w: 200, h: 100 });
    expect(rects).toHaveLength(3);
    const totalArea = rects.reduce((s, r) => s + r.w * r.h, 0);
    expect(Math.round(totalArea)).toBe(20_000);
    for (const r of rects) {
      expect(r.x).toBeGreaterThanOrEqual(9.99);
      expect(r.y).toBeGreaterThanOrEqual(19.99);
      expect(r.w).toBeGreaterThan(0);
      expect(r.h).toBeGreaterThan(0);
    }
  });

  it("produces leaf tiles in layoutTree and framed nested hierarchy in layoutNested", () => {
    const root: SizeNode = {
      name: "root",
      path: "C:\\root",
      size: 1_000,
      isDir: true,
      types: [],
      children: [
        {
          name: "sub",
          path: "C:\\root\\sub",
          size: 700,
          isDir: true,
          types: [],
          children: [file("a.mp4", 500), file("b.jpg", 200)],
        },
        file("c.txt", 300),
      ],
    };

    const flat = layoutTree(root, { x: 0, y: 0, w: 400, h: 300 });
    expect(flat.length).toBeGreaterThanOrEqual(3);

    const nested = layoutNested(root, { x: 0, y: 0, w: 400, h: 300 });
    expect(nested.some((t) => t.frame === true)).toBe(true);
    expect(nested.some((t) => t.node.name === "a.mp4")).toBe(true);
  });

  it("computes deterministic colors per extension and folder flag", () => {
    expect(typeColor("rs")).toBe(colorFor("main.rs", false));
    expect(colorFor("(other)", false)).toBe("hsl(0 0% 38%)");
    expect(colorFor("folder", true)).toContain("42%)");
  });
});
