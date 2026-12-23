import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../../src/api";
import { prefetchShell, resetShellMenuCircuitForTests, sameShell, toMenu } from "../../../src/components/shellMenu";

describe("shellMenu.toMenu", () => {
  it("omits unchecked checkbox indicator on shell items without checked state", () => {
    const items = toMenu(
      [
        {
          id: 1,
          label: "Open with Code",
          disabled: false,
          checked: false,
          iconUrl: null,
          children: [
            { id: 2, label: "Submenu entry", disabled: false, checked: false, iconUrl: null, children: [] },
            { id: 3, label: "Active flag", disabled: false, checked: true, iconUrl: null, children: [] },
          ],
        },
        {
          id: 4,
          label: "File Pilot here",
          disabled: false,
          checked: false,
          iconUrl: "data:image/png;base64,abc",
          children: [],
        },
      ],
      ["A:\\test"],
      false,
    );

    expect(items[0].checked).toBeUndefined();
    expect(items[0].children?.[0].checked).toBeUndefined();
    expect(items[0].children?.[1].checked).toBe(true);
    expect(items[1].checked).toBeUndefined();
    expect(items[1].iconUrl).toBe("data:image/png;base64,abc");
    expect(sameShell(items, [...items])).toBe(true);
  });
});

describe("shellMenu prefetch single-flight and timeout circuit breaker", () => {
  beforeEach(() => {
    resetShellMenuCircuitForTests();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("drops overlapping background prefetches while a previous call is active or timed out", async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => {
      release = r;
    });
    const spy = vi.spyOn(api, "shellMenu").mockImplementation(async () => {
      await gate;
      throw new Error("the system menu took too long");
    });

    prefetchShell(["A:\\DirA"], true);
    prefetchShell(["A:\\DirB"], true);
    prefetchShell(["A:\\DirC"], false);
    expect(spy).toHaveBeenCalledTimes(1);

    release();
    await new Promise((r) => setTimeout(r, 15));

    // Cooldown is now active after "took too long"; prefetches must skip IPC immediately.
    prefetchShell(["A:\\DirD"], true);
    expect(spy).toHaveBeenCalledTimes(1);
  });
});
