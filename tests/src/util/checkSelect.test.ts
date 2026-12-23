import { describe, expect, it } from "vitest";
import { flipRange, toggled } from "../../../src/util/checkSelect";
import { assertPerformanceTarget } from "../../helpers/strictHarness";

describe("checkSelect checkbox toggling & Shift+range selection", () => {
  it("toggles individual items and Shift-flips contiguous ranges without mutating input sets", () => {
    const initial = new Set(["a.txt", "c.txt"]);
    const afterToggle = toggled(initial, "b.txt");
    expect(initial.has("b.txt")).toBe(false);
    expect([...afterToggle]).toEqual(["a.txt", "c.txt", "b.txt"]);
    expect(toggled(afterToggle, "a.txt").has("a.txt")).toBe(false);

    const names = ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"];
    const base = new Set(["a.txt", "c.txt"]);
    // Anchor 0 kept as in base, range [1..3] flips b(on), c(off), d(on)
    const ranged = flipRange(names, base, 0, 3);
    expect(ranged.has("a.txt")).toBe(true);
    expect(ranged.has("b.txt")).toBe(true);
    expect(ranged.has("c.txt")).toBe(false);
    expect(ranged.has("d.txt")).toBe(true);
    expect(ranged.has("e.txt")).toBe(false);

    // Out-of-bounds indices remain safe
    expect(flipRange(names, base, -5, 100).size).toBeGreaterThan(0);
  });

  it("handles 20,000 range flips within 25ms perf budget", () => {
    const names = Array.from({ length: 20_000 }, (_, i) => `item_${i}`);
    const base = new Set<string>(["item_0"]);
    assertPerformanceTarget("checkSelect.20k_flipRange", 25, () => {
      const out = flipRange(names, base, 0, 19_999);
      expect(out.size).toBe(20_000);
    });
  });
});
