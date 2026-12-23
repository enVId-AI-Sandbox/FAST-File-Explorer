import { describe, expect, it } from "vitest";
import type { BinItem } from "../../../src/api";
import {
  canPeekMedia,
  filterTrashItems,
  formatRelativeDeleted,
  originalFullPath,
  sortTrashItems,
  trashItemType,
  withoutTrashIds,
} from "../../../src/util/trash";

const mk = (overrides: Partial<BinItem> = {}): BinItem => ({
  id: overrides.id ?? "id-1",
  name: overrides.name ?? "id_ed25519.pub",
  originalParent: overrides.originalParent ?? "C:\\Users\\etran\\.ssh",
  deleted: overrides.deleted ?? 1_795_721_640,
  size: "size" in overrides ? overrides.size! : 108,
  entries: overrides.entries ?? null,
  isDir: overrides.isDir ?? false,
  path: overrides.path ?? "C:\\$Recycle.Bin\\S-1-5-21-1\\$R123.pub",
});

describe("trash helpers", () => {
  it("labels item types cleanly for files, folders, and extensionless items", () => {
    expect(trashItemType({ name: "id_ed25519.pub", isDir: false })).toBe("PUB");
    expect(trashItemType({ name: "archive.tar.gz", isDir: false })).toBe("GZ");
    expect(trashItemType({ name: "LICENSE", isDir: false })).toBe("File");
    expect(trashItemType({ name: ".gitignore", isDir: false })).toBe("File");
    expect(trashItemType({ name: "Old Backups", isDir: true })).toBe("Folder");
  });

  it("filters by query across name, original parent, and extension plus type chips", () => {
    const items = [
      mk({ id: "1", name: "id_ed25519.pub", originalParent: "C:\\Users\\me\\.ssh" }),
      mk({ id: "2", name: "Vacation Photos", originalParent: "D:\\Pictures", isDir: true, size: null, entries: 42 }),
      mk({ id: "3", name: "budget.xlsx", originalParent: "C:\\Users\\me\\Documents", size: 2048 }),
    ];

    expect(filterTrashItems(items, "", "all").map((x) => x.id)).toEqual(["1", "2", "3"]);
    expect(filterTrashItems(items, "", "files").map((x) => x.id)).toEqual(["1", "3"]);
    expect(filterTrashItems(items, "", "folders").map((x) => x.id)).toEqual(["2"]);
    expect(filterTrashItems(items, "ssh", "all").map((x) => x.id)).toEqual(["1"]);
    expect(filterTrashItems(items, "XLSX", "files").map((x) => x.id)).toEqual(["3"]);
    expect(filterTrashItems(items, "vacation", "files")).toEqual([]);
    expect(filterTrashItems(items, "   ", "folders").map((x) => x.id)).toEqual(["2"]);
  });

  it("sorts deterministically across every column", () => {
    const items = [
      mk({ id: "b", name: "b.txt", originalParent: "C:\\Z", deleted: 200, size: 50 }),
      mk({ id: "a", name: "a.pdf", originalParent: "C:\\A", deleted: 100, size: 500 }),
      mk({ id: "d", name: "dir", originalParent: "C:\\M", deleted: 300, size: null, isDir: true }),
    ];

    expect(sortTrashItems(items, "deleted", false).map((x) => x.id)).toEqual(["d", "b", "a"]);
    expect(sortTrashItems(items, "name", true).map((x) => x.id)).toEqual(["a", "b", "d"]);
    expect(sortTrashItems(items, "from", true).map((x) => x.id)).toEqual(["a", "d", "b"]);
    expect(sortTrashItems(items, "size", false).map((x) => x.id)).toEqual(["a", "b", "d"]);
    expect(sortTrashItems(items, "type", true).map((x) => x.id)).toEqual(["d", "a", "b"]);
  });

  it("builds original full paths using platform separator without double slashes", () => {
    expect(originalFullPath({ name: "a.txt", originalParent: "C:\\Users\\me\\" })).toBe("C:\\Users\\me\\a.txt");
    expect(originalFullPath({ name: "a.txt", originalParent: "C:\\Users\\me" })).toBe("C:\\Users\\me\\a.txt");
    expect(originalFullPath({ name: "a.txt", originalParent: "/home/me" })).toBe("/home/me/a.txt");
    expect(originalFullPath({ name: "a.txt", originalParent: null })).toBe("a.txt");
  });

  it("formats relative deletion ages safely including clock skew and null values", () => {
    const now = 1_800_000_000_000;
    const sec = now / 1000;
    expect(formatRelativeDeleted(null, now)).toBe("");
    expect(formatRelativeDeleted(0, now)).toBe("");
    expect(formatRelativeDeleted(sec + 120, now)).toBe("Just now");
    expect(formatRelativeDeleted(sec - 30, now)).toBe("Just now");
    expect(formatRelativeDeleted(sec - 5 * 60, now)).toBe("5m ago");
    expect(formatRelativeDeleted(sec - 3 * 3600, now)).toBe("3h ago");
    expect(formatRelativeDeleted(sec - 6 * 86400, now)).toBe("6d ago");
    expect(formatRelativeDeleted(sec - 70 * 86400, now)).toBe("2mo ago");
    expect(formatRelativeDeleted(sec - 400 * 86400, now)).toBe("1y ago");
  });

  it("gates inline media peek safely by kind and size limits", () => {
    expect(canPeekMedia("photo.png", 1024)).toBe(true);
    expect(canPeekMedia("photo.png", 0)).toBe(false);
    expect(canPeekMedia("huge.png", 100 << 20)).toBe(false);
    expect(canPeekMedia("notes.txt", 1024)).toBe(false);
    expect(canPeekMedia("report.pdf", 4 << 20)).toBe(true);
  });

  it("optimistically removes deleted IDs without mutating the source array", () => {
    const items = [mk({ id: "1" }), mk({ id: "2" }), mk({ id: "3" })];
    const next = withoutTrashIds(items, new Set(["2"]));
    expect(next.map((x) => x.id)).toEqual(["1", "3"]);
    expect(items.map((x) => x.id)).toEqual(["1", "2", "3"]);
  });
});
