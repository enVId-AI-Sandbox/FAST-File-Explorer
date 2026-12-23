import { describe, expect, it } from "vitest";
import { nextPulse } from "../../../src/util/pulse";

describe("nextPulse", () => {
  it("alternates cleanly between pulse A and pulse B for back-to-back refreshes", () => {
    expect(nextPulse(undefined)).toBe("a");
    expect(nextPulse("a")).toBe("b");
    expect(nextPulse("b")).toBe("a");
  });
});
