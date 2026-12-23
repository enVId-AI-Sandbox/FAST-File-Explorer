import { describe, expect, it } from "vitest";
import { ancestors, dedupeMillerCols, nextMillerPick } from "../../src/components/Panes";

describe("Miller columns", () => {
  it("lists the folders from the top down", () => {
    expect(ancestors("C:\\Users\\me\\Docs")).toEqual(["C:\\", "C:\\Users", "C:\\Users\\me", "C:\\Users\\me\\Docs"]);
    expect(ancestors("/home/me")).toEqual(["/", "/home", "/home/me"]);
    expect(ancestors("/")).toEqual(["/"]);
  });

  it("deduplicates base and deeper column paths cleanly", () => {
    expect(dedupeMillerCols(["/", "/a", "/a/b"], ["/a", "/a/b/c", "/a/b/c"])).toEqual([
      "/",
      "/a",
      "/a/b",
      "/a/b/c",
    ]);
  });

  it("slices ancestor column picks without duplicating base entries", () => {
    const base = ["/", "/a", "/a/b"];
    const cols = ["/", "/a", "/a/b", "/a/b/sub"];

    // Clicking the direct child already in `base` clears deeper without duplicating
    expect(nextMillerPick(cols, base, 1, { name: "b", isDir: true })).toEqual({
      nextPath: "/a/b",
      deeper: [],
    });

    // Clicking a sibling in an ancestor replaces deeper cleanly
    expect(nextMillerPick(cols, base, 1, { name: "other", isDir: true })).toEqual({
      nextPath: "/a/other",
      deeper: ["/a/other"],
    });

    // Clicking a file in deepest column keeps tail cleanly without appending
    expect(nextMillerPick(cols, base, 3, { name: "note.txt", isDir: false })).toEqual({
      nextPath: "/a/b/sub/note.txt",
      deeper: ["/a/b/sub"],
    });
  });
});
