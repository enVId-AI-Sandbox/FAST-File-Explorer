import { describe, expect, it } from "vitest";
import { sizeDiffLabel } from "../../../src/util/format";

describe("sizeDiffLabel", () => {
  it("returns null for identical or invalid sizes", () => {
    expect(sizeDiffLabel(100, 100)).toBeNull();
    expect(sizeDiffLabel(0, 0)).toBeNull();
    expect(sizeDiffLabel(Number.NaN, 100)).toBeNull();
  });

  it("reports percentage smaller and larger clearly", () => {
    expect(sizeDiffLabel(75, 100)).toEqual({ kind: "smaller", label: "25% smaller" });
    expect(sizeDiffLabel(140, 100)).toEqual({ kind: "larger", label: "40% larger" });
    expect(sizeDiffLabel(300, 100)).toEqual({ kind: "larger", label: "200% larger" });
    expect(sizeDiffLabel(0, 500)).toEqual({ kind: "smaller", label: "100% smaller" });
  });

  it("handles zero existing size and tiny fractional differences cleanly", () => {
    expect(sizeDiffLabel(500, 0)).toEqual({ kind: "larger", label: "larger" });
    expect(sizeDiffLabel(999, 1000)).toEqual({ kind: "smaller", label: "<1% smaller" });
    expect(sizeDiffLabel(1001, 1000)).toEqual({ kind: "larger", label: "<1% larger" });
    expect(sizeDiffLabel(1, 1000)).toEqual({ kind: "smaller", label: "99% smaller" });
  });
});
