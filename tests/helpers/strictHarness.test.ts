import { describe, expect, it } from "vitest";
import { allowConsoleMessages } from "./strictConsole";
import { assertMemoryCeiling, assertPerformanceTarget, runStrict } from "./strictHarness";

describe("strict test harness invariants", () => {
  it("passes clean operations within strict performance and memory budgets", () => {
    const result = assertPerformanceTarget("harness.fast_sum", 50, () =>
      assertMemoryCeiling("harness.small_alloc", 8, () => {
        let sum = 0;
        for (let i = 0; i < 10_000; i++) sum += i;
        return sum;
      }),
    );
    expect(result).toBe(49_995_000);
  });

  it("logs and rethrows when an operation fails or exceeds budget", () => {
    expect(() =>
      assertPerformanceTarget("harness.too_slow", -1, () => 42),
    ).toThrow(/exceeded strict budget/);

    expect(() =>
      runStrict("harness.boom", () => {
        throw new Error("boom");
      }),
    ).toThrow("boom");

    allowConsoleMessages(1);
    console.warn("expected diagnostic test warning");
  });
});
