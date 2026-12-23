import { describe, expect, it } from "vitest";
import { useLayoutFlip, useReflowFlip } from "../../../src/util/useReflowFlip";

describe("useReflowFlip & useLayoutFlip", () => {
  it("exports synchronous and passive GPU FLIP hooks", () => {
    expect(typeof useLayoutFlip).toBe("function");
    expect(typeof useReflowFlip).toBe("function");
  });
});
