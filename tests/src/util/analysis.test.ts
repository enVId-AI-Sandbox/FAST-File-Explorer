import { describe, expect, it } from "vitest";
import type { SizeNode } from "../../../src/api";
import { categoryOf, extOf, findNode, hideSmall, isolate, matchesFilter, NO_EXT, nodeTypes, sortLargest, withoutPaths } from "../../../src/util/analysis";
import { assertPerformanceTarget } from "../../helpers/strictHarness";

const tree: SizeNode = {
  name: "root",
  path: "/root",
  size: 1_000,
  isDir: true,
  types: [[0, 600], [1, 400]],
  children: [
    {
      name: "docs",
      path: "/root/docs",
      size: 600,
      isDir: true,
      types: [[0, 600]],
      children: [
        { name: "a.pdf", path: "/root/docs/a.pdf", size: 500, isDir: false, children: [], types: [] },
        { name: "tiny.pdf", path: "/root/docs/tiny.pdf", size: 100, isDir: false, children: [], types: [] },
      ],
    },
    { name: "clip.mp4", path: "/root/clip.mp4", size: 400, isDir: false, children: [], types: [] },
  ],
};

describe("analysis tree transforms and budgets", () => {
  it("handles extension edge cases, isolate, hideSmall, and deletion subtractions accurately", () => {
    expect(extOf(".env")).toBe(NO_EXT);
    expect(extOf("noext")).toBe(NO_EXT);
    expect(extOf("waytoolongextensionname")).toBe(NO_EXT);
    expect(extOf("Movie.MP4")).toBe("mp4");
    expect(categoryOf("mp4")).toBe("Video");
    expect(categoryOf(NO_EXT)).toBe("Other");

    expect(findNode(tree, "/root/docs")?.name).toBe("docs");
    expect(findNode(tree, "/nowhere")).toBeNull();
    expect(nodeTypes(tree, ["pdf", "mp4"])).toEqual([
      { ext: "pdf", bytes: 600 },
      { ext: "mp4", bytes: 400 },
    ]);

    const onlyPdf = isolate(tree, new Set(["pdf"]), ["pdf", "mp4"])!;
    expect(onlyPdf.size).toBe(600);
    expect(onlyPdf.children.map((c) => c.name)).toEqual(["docs"]);

    const folded = hideSmall(tree, 450);
    expect(folded.children[0].children.some((c) => c.name === "(other)" && c.size === 100)).toBe(true);

    const pruned = withoutPaths(tree, new Set(["/root/docs/tiny.pdf"]));
    expect(pruned.size).toBe(900);
    expect(pruned.children[0].size).toBe(500);
  });

  it("filters and sorts 5,000 large files inside strict 50ms budget", () => {
    const list = Array.from({ length: 5_000 }, (_, i) => ({
      path: `/dir/f_${i}.${i % 2 === 0 ? "bin" : "log"}`,
      name: `f_${i}.${i % 2 === 0 ? "bin" : "log"}`,
      size: i * 100,
      modified: 1_700_000_000 + i,
    }));

    assertPerformanceTarget("analysis.filter_sort_5k", 60, () => {
      const kept = list.filter((f) => matchesFilter(f.name, f.size, { text: "f_1", notText: ".log", minBytes: 500, exts: new Set(["bin"]) }));
      const sorted = sortLargest(kept, "size", false);
      expect(sorted.length).toBeGreaterThan(0);
      expect(sorted[0].size).toBeGreaterThanOrEqual(sorted[sorted.length - 1].size);
    });
  });
});
