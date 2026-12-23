import { describe, expect, it } from "vitest";
import type { FileEntry, Listing } from "../../../src/api";
import { reconcileListing } from "../../../src/util/reconcileListing";

function entry(name: string, size = 100, modified: number | null = 1000, isDir = false): FileEntry {
  return { name, isDir, isSymlink: false, isHidden: false, size, modified, created: 500 };
}

function list(path: string, entries: FileEntry[], cached = false): Listing {
  return { path, parent: "A:\\", entries, cached };
}

describe("reconcileListing", () => {
  it("reuses identical listing reference when nothing changed", () => {
    const a = entry("clip1.mp4", 1024, 2000);
    const b = entry("clip2.mp4", 2048, 3000);
    const prev = list("A:\\Videos", [a, b]);
    const incoming = list("A:\\Videos", [{ ...a }, { ...b }]);

    const res = reconcileListing(prev, incoming);
    expect(res.listing).toBe(prev);
    expect(res.changedNames.size).toBe(0);
    expect(res.structural).toBe(false);
  });

  it("updates only changed files in-place while reusing untouched entry references", () => {
    const a = entry("Arabian.mp4", 378_000, 1000);
    const b = entry("Russian.mp4", 393_000, 2000);
    const prev = list("A:\\Videos", [a, b]);
    const next = list("A:\\Videos", [{ ...a }, entry("Russian.mp4", 512_000, 2500)]);

    const res = reconcileListing(prev, next);
    expect(res.structural).toBe(false);
    expect([...res.changedNames]).toEqual(["Russian.mp4"]);
    expect(res.listing.entries[0]).toBe(a);
    expect(res.listing.entries[1]).not.toBe(b);
    expect(res.listing.entries[1].size).toBe(512_000);
  });

  it("detects structural additions and removals cleanly", () => {
    const a = entry("a.mp4", 100, 1000);
    const b = entry("b.mp4", 200, 1000);
    const prev = list("A:\\Videos", [a, b]);
    const next = list("A:\\Videos", [{ ...a }, entry("c.mp4", 300, 1500)]);

    const res = reconcileListing(prev, next);
    expect(res.structural).toBe(true);
    expect(res.changedNames.has("c.mp4")).toBe(true);
    expect(res.changedNames.has("b.mp4")).toBe(true);
    expect(res.changedNames.has("a.mp4")).toBe(false);
    expect(res.listing.entries[0]).toBe(a);
  });

  it("reconciles deleted folders across Windows drive/slash casing differences", () => {
    const folder = { ...entry("OldFolder", 0, 1000, true) };
    const keep = entry("keep.txt", 100, 1000);
    const prev = list("A:\\Work", [folder, keep]);
    const next = list("a:/work/", [{ ...keep }]);

    const res = reconcileListing(prev, next);
    expect(res.structural).toBe(true);
    expect(res.changedNames.has("OldFolder")).toBe(true);
    expect(res.listing.entries).toEqual([keep]);
  });
});
