import { describe, expect, it } from "vitest";
import type { Listing } from "../../../src/api";
import { dirKey } from "../../../src/util/path";
import { patchListingAdd, patchListingRemove, patchListingRename } from "../../../src/util/listingPatch";

const sampleListing = (path = "A:\\Work"): Listing => ({
  path,
  parent: "A:\\",
  cached: true,
  entries: [
    { name: "alpha", isDir: true, isSymlink: false, isHidden: false, size: 0, modified: 100, created: 90 },
    { name: "notes.txt", isDir: false, isSymlink: false, isHidden: false, size: 42, modified: 200, created: 90 },
  ],
});

describe("dirKey", () => {
  it("normalizes drive casing, slashes, and trailing separators for Windows paths", () => {
    expect(dirKey("A:\\Videos\\")).toBe("a:/videos");
    expect(dirKey("a:/Videos")).toBe("a:/videos");
    expect(dirKey("C:\\")).toBe("c:");
    expect(dirKey("c:")).toBe("c:");
  });

  it("preserves POSIX paths and trims trailing slashes cleanly", () => {
    expect(dirKey("/home/user/Docs/")).toBe("/home/user/Docs");
    expect(dirKey("/")).toBe("/");
    expect(dirKey("sftp://host/data/")).toBe("sftp://host/data");
  });
});

describe("listingPatch", () => {
  it("renames an entry silently across matching case/slash parent paths", () => {
    const prev = sampleListing("A:\\Work");
    const next = patchListingRename(prev, "a:/Work/notes.txt", "a:/Work/todo.md");
    expect(next.entries.map((e) => e.name)).toEqual(["alpha", "todo.md"]);
  });

  it("removes moved/deleted entries only when their parent matches (case-insensitive on Windows, exact on POSIX)", () => {
    const prev = sampleListing("A:\\Work");
    const next = patchListingRemove(prev, ["a:\\work\\ALPHA", "A:\\Other\\notes.txt"]);
    expect(next.entries.map((e) => e.name)).toEqual(["notes.txt"]);

    const posix = sampleListing("/home/user/Work");
    const posixNext = patchListingRemove(posix, ["/home/user/Work/ALPHA"]);
    expect(posixNext.entries.map((e) => e.name)).toEqual(["alpha", "notes.txt"]);
  });

  it("adds newly created entries if absent without duplicating existing names", () => {
    const prev = sampleListing("A:\\Work");
    const added = patchListingAdd(prev, "a:\\work\\NewFolder", true);
    expect(added.entries.map((e) => e.name)).toEqual(["alpha", "notes.txt", "NewFolder"]);
    expect(added.entries[2].isDir).toBe(true);

    const unchanged = patchListingAdd(added, "A:\\Work\\NewFolder", true);
    expect(unchanged).toBe(added);
  });
});
