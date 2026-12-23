import { describe, expect, it } from "vitest";
import { computeTileMoveMs } from "../../../src/util/tileMotion";

describe("tileMotion (smooth icon grid reflow on resize)", () => {
  it("keeps newly mounted tiles and stationary tiles instantaneous at 0ms", () => {
    expect(computeTileMoveMs(undefined, 120, 80, 108)).toBe(0);
    expect(computeTileMoveMs({ x: 120, y: 80 }, 120, 80, 108)).toBe(0);
  });

  it("scales duration proportionally for small drag shifts and larger row-wrap shifts", () => {
    // Small continuous same-row adjustment tracks pointer movement closely.
    const smallShift = computeTileMoveMs({ x: 120, y: 80 }, 136, 80, 108);
    expect(smallShift).toBeGreaterThanOrEqual(48);
    expect(smallShift).toBeLessThanOrEqual(115);

    // One-column lateral jump takes less time than wrapping diagonally across a full row.
    const oneColShift = computeTileMoveMs({ x: 116, y: 80 }, 224, 80, 108);
    const fullRowWrap = computeTileMoveMs({ x: 872, y: 80 }, 8, 200, 108);
    expect(oneColShift).toBeGreaterThanOrEqual(90);
    expect(fullRowWrap).toBeGreaterThan(oneColShift);
    expect(fullRowWrap).toBeLessThanOrEqual(300);
  });
});
