import { describe, expect, it } from "vitest";
import type { Hit } from "../../../src/api";
import { mergeHits, rankHits } from "../../../src/util/searchHits";

const hit = (path: string, name: string, score: number): Hit => ({
  path,
  name,
  score,
  isDir: false,
  size: 128,
  modified: 1_700_000_000,
});

describe("searchHits ranking & merging", () => {
  it("ranks highest score first, then shorter name, then alphabetical, then path", () => {
    const a = hit("C:\\a\\long_name.txt", "long_name.txt", 10);
    const b = hit("C:\\b\\a.txt", "a.txt", 10);
    const c = hit("C:\\c\\top.txt", "top.txt", 25);
    const sorted = [a, b, c].sort(rankHits);
    expect(sorted.map((x) => x.name)).toEqual(["top.txt", "a.txt", "long_name.txt"]);
  });

  it("deduplicates incoming streamed hits by path and enforces the limit", () => {
    const current = [hit("C:\\1.txt", "1.txt", 10), hit("C:\\2.txt", "2.txt", 20)];
    const incoming = [hit("C:\\1.txt", "1.txt", 99), hit("C:\\3.txt", "3.txt", 30), hit("C:\\4.txt", "4.txt", 5)];
    const merged = mergeHits(current, incoming, 3);
    expect(merged.map((x) => x.path)).toEqual(["C:\\3.txt", "C:\\2.txt", "C:\\1.txt"]);
    expect(mergeHits(current, [], 3)).toBe(current);
  });
});
