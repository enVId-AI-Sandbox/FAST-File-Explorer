import { describe, expect, it } from "vitest";
import { ScrollVelocityTracker, adaptiveScrollPlan } from "../../../src/util/scrollVelocity";

describe("ScrollVelocityTracker and adaptiveScrollPlan", () => {
  it("tracks smooth velocity during scrolling and decays back to zero when idle", () => {
    const tracker = new ScrollVelocityTracker();
    expect(tracker.push(0, 100)).toBe(0);
    const v1 = tracker.push(100, 150); // 2000 px/s
    expect(v1).toBeGreaterThan(1000);
    expect(tracker.velocity(160)).toBeGreaterThan(500);
    // Past idle cutoff (>120ms after last sample at 150ms) -> 0
    expect(tracker.velocity(280)).toBe(0);
  });

  it("keeps resting overscan tight, boosts moderately on normal scroll, and caps/pauses thumbs during fast flings", () => {
    const rest = adaptiveScrollPlan(0, 10, 60, true);
    expect(rest).toEqual({ overscan: 10, thumbSettleMs: 60, detailDelayMs: 60, pauseThumbs: false });

    const moderate = adaptiveScrollPlan(900, 10, 60, true);
    expect(moderate.overscan).toBeGreaterThan(10);
    expect(moderate.pauseThumbs).toBe(false);

    const fling = adaptiveScrollPlan(2400, 10, 60, true);
    expect(fling.pauseThumbs).toBe(true);
    expect(fling.overscan).toBeLessThanOrEqual(20);
    expect(fling.detailDelayMs).toBeGreaterThan(moderate.detailDelayMs);
  });
});
