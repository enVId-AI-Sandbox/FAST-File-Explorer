import { describe, expect, it } from "vitest";
import type { FileEntry } from "../../../src/api";
import { emptyGroup, groupMatches, nameTest, parseSize } from "../../../src/util/selectGroup";
import { assertPerformanceTarget } from "../../helpers/strictHarness";

function makeEntry(name: string, size = 1024, isDir = false, modified = 1_700_000_000_000): FileEntry {
  return { name, isDir, isSymlink: false, isHidden: false, size, modified, created: modified };
}

describe("selectGroup wildcard, regex, size parser & matching budgets", () => {
  it("parses size expressions across decimal, comma and IEC units safely", () => {
    expect(parseSize("512")).toBe(512);
    expect(parseSize("10 KB")).toBe(10 * 1024);
    expect(parseSize("1,5 mb")).toBe(Math.round(1.5 * 1024 * 1024));
    expect(parseSize("2 GiB")).toBe(2 * 1024 ** 3);
    expect(parseSize("not-a-size")).toBeNull();
    expect(parseSize("")).toBeNull();
  });

  it("handles wildcard inclusions/exclusions and rejects broken regex safely", () => {
    const t = nameTest("*.jpg; *.png | thumb*; *_bak.*", false, false)!;
    expect(t("photo.PNG")).toBe(true);
    expect(t("thumb_01.jpg")).toBe(false);
    expect(t("avatar_bak.png")).toBe(false);
    expect(t("notes.txt")).toBe(false);

    expect(nameTest("[unclosed(group", true, false)).toBeNull();
    expect(groupMatches([makeEntry("a.txt")], { ...emptyGroup, regex: true, pattern: "[broken" })).toBeNull();
  });

  it("filters 20,000 entries within 80ms strict performance target", () => {
    const entries: FileEntry[] = Array.from({ length: 20_000 }, (_, i) =>
      makeEntry(i % 4 === 0 ? `thumb_${i}.png` : `shot_${i}.png`, (i % 50) * 1024, i % 10 === 0),
    );
    assertPerformanceTarget("selectGroup.match_20k", 80, () => {
      const hits = groupMatches(entries, {
        ...emptyGroup,
        pattern: "*.png | thumb*",
        minSize: 8 * 1024,
        maxSize: 40 * 1024,
      });
      expect(hits).not.toBeNull();
      expect(hits!.length).toBeGreaterThan(5_000);
    });
  });
});
