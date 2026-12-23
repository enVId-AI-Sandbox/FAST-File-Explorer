import { describe, expect, it } from "vitest";
import {
  analyzeLocation,
  archiveUrl,
  baseName,
  clearLocation,
  crumbs,
  dirKey,
  HOME,
  isAppLocation,
  isArchiveLoc,
  isInside,
  isRemote,
  joinPath,
  parentPath,
  parseLocation,
  searchLocation,
  sepOf,
  splitArchive,
  THIS_PC,
  TRASH,
} from "../../../src/util/path";

describe("path utilities", () => {
  it("detects separators and joins Windows, POSIX, remote, and archive paths", () => {
    expect(sepOf("C:\\Users\\alice")).toBe("\\");
    expect(sepOf("/home/alice")).toBe("/");
    expect(joinPath("C:\\Users", "alice")).toBe("C:\\Users\\alice");
    expect(joinPath("C:\\", "Rust")).toBe("C:\\Rust");
    expect(joinPath("/home/alice", "docs")).toBe("/home/alice/docs");
    expect(joinPath("sftp://user@host/home", "file.txt")).toBe("sftp://user@host/home/file.txt");
    expect(joinPath(archiveUrl("/tmp/a.zip", "src"), "main.rs")).toBe("archive:///tmp/a.zip!/src/main.rs");
  });

  it("computes baseName, parentPath, and breadcrumb trails accurately", () => {
    expect(baseName("C:\\Users\\alice\\notes.txt")).toBe("notes.txt");
    expect(parentPath("C:\\Users\\alice")).toBe("C:\\Users");
    expect(parentPath("C:\\Users")).toBe("C:\\");
    expect(parentPath("C:\\")).toBeNull();
    expect(parentPath("/home/alice")).toBe("/home");
    expect(parentPath("/home")).toBe("/");
    expect(parentPath("/")).toBeNull();

    const arcParent = parentPath("archive:///tmp/a.zip!/src/lib.rs");
    expect(arcParent).toBe("archive:///tmp/a.zip!/src");
    expect(splitArchive("archive:///tmp/a.zip!/src/lib.rs")).toEqual({
      archive: "/tmp/a.zip",
      inner: "src/lib.rs",
    });

    const c = crumbs("C:\\Users\\alice");
    expect(c.map((x) => x.path)).toEqual(["C:\\", "C:\\Users", "C:\\Users\\alice"]);
  });

  it("parses internal fast:// locations and containment checks", () => {
    expect(isAppLocation(HOME)).toBe(true);
    expect(isAppLocation(THIS_PC)).toBe(true);
    expect(isAppLocation(TRASH)).toBe(true);
    expect(isRemote("smb://nas/share")).toBe(true);
    expect(isArchiveLoc("archive:///a.zip!/")).toBe(true);

    expect(parseLocation(HOME)).toEqual({ kind: "home" });
    expect(parseLocation(THIS_PC)).toEqual({ kind: "thispc" });
    expect(parseLocation(TRASH)).toEqual({ kind: "trash" });
    expect(parseLocation(searchLocation("*.rs", "A:\\Rust", "level"))).toEqual({
      kind: "search",
      query: "*.rs",
      scope: "A:\\Rust",
      mode: "level",
    });
    expect(parseLocation(analyzeLocation("C:\\Projects"))).toEqual({ kind: "analyze", path: "C:\\Projects" });
    expect(parseLocation(clearLocation("C:\\"))).toEqual({ kind: "clear", drive: "C:\\" });

    expect(dirKey("A:\\Rust\\")).toBe("a:/rust");
    expect(isInside("A:\\Rust\\fast-explorer\\src", "A:\\Rust")).toBe(true);
    expect(isInside("A:\\RustBox", "A:\\Rust")).toBe(false);
  });
});
