import { describe, expect, it } from "vitest";
import type { FileEntry } from "../../../src/api";
import { cellValue, rawValue } from "../../../src/util/cellValue";
import { columnDef } from "../../../src/util/columns";
import { assertPerformanceTarget } from "../../helpers/strictHarness";

const mk = (overrides: Partial<FileEntry> = {}): FileEntry => ({
  name: "clip.mp4",
  isDir: false,
  isSymlink: false,
  isHidden: false,
  size: 2_048,
  modified: 1_700_000_000_000,
  created: 1_699_000_000_000,
  ...overrides,
});

describe("cellValue detail column formatting", () => {
  it("formats basic, derived, and disk-supplied detail columns accurately", () => {
    const entry = mk();
    const extra = { frameSize: "1920 × 1080", audioCodec: "aac", accessed: "1700000000000", sizeOnDisk: "4096" };

    expect(cellValue(columnDef("frameSize")!, entry, extra)).toBe("1920 × 1080");
    expect(cellValue(columnDef("audioCodec")!, entry, extra)).toBe("aac");
    expect(cellValue(columnDef("sizeOnDisk")!, entry, extra)).not.toBe("");
    expect(cellValue(columnDef("accessed")!, entry, extra)).not.toBe("");
    expect(cellValue(columnDef("baseName")!, entry, extra)).toBe("clip");
    expect(cellValue(columnDef("nameLength")!, entry, extra)).toBe("8");
    expect(cellValue(columnDef("empty")!, entry, extra)).toBe("");
    expect(cellValue(columnDef("empty")!, mk({ size: 0 }), extra)).toBe("Yes");
  });

  it("handles dotfiles, folders, missing dates, and non-numeric backend strings safely", () => {
    const dotfile = mk({ name: ".gitignore", size: 12 });
    expect(rawValue(columnDef("baseName")!, dotfile, undefined)).toBe(".gitignore");
    expect(cellValue(columnDef("extension")!, dotfile, undefined)).toBe("");

    const folder = mk({ name: "docs", isDir: true, modified: null, created: null });
    expect(cellValue(columnDef("size")!, folder, undefined)).toBe("");
    expect(cellValue(columnDef("sizeBytes")!, folder, undefined)).toBe("");
    expect(cellValue(columnDef("accessed")!, folder, { accessed: "not-a-timestamp" })).toBe("not-a-timestamp");
    expect(cellValue(columnDef("sizeOnDisk")!, folder, { sizeOnDisk: "unknown" })).toBe("unknown");
  });

  it("formats 10,000 detail cells within strict 80ms budget", () => {
    const entry = mk();
    const cols = [columnDef("baseName")!, columnDef("extension")!, columnDef("frameSize")!, columnDef("sizeBytes")!];
    const extra = { frameSize: "3840 × 2160" };

    assertPerformanceTarget("cellValue.10k_cells", 80, () => {
      let nonEmpty = 0;
      for (let i = 0; i < 2_500; i++) {
        for (const col of cols) {
          if (cellValue(col, entry, extra)) nonEmpty++;
        }
      }
      expect(nonEmpty).toBe(10_000);
    });
  });
});
