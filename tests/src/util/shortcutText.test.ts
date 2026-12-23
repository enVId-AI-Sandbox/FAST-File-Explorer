import { beforeEach, describe, expect, it } from "vitest";
import { useStore } from "../../../src/store";
import { sk, skShift } from "../../../src/util/shortcutText";

describe("shortcutText", () => {
  beforeEach(() => {
    useStore.setState({ settings: undefined });
  });

  it("formats arrow glyphs and appends Shift+ cleanly", () => {
    expect(sk("back")).toContain("←");
    expect(sk("forward")).toContain("→");
    expect(sk("goUp")).toContain("↑");
    expect(skShift("delete")).toBe("Shift+Delete");
    expect(skShift("selectAll")).toContain("Shift+");
  });
});
