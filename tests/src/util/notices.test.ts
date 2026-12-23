import { describe, expect, it } from "vitest";
import { capPopupNotices, clampNoticeSeconds, itemFacts, noticeTimeoutMs, toastTimeoutMs, type Notice } from "../../../src/util/notices";

describe("itemFacts", () => {
  it("lists the count, the shared folder and the names", () => {
    const r = itemFacts("Copy", ["/home/a/x.txt", "/home/a/y.txt"], [["Status", "Ready"]]);
    expect(r.facts).toEqual([["Action", "Copy"], ["Items", "2"], ["Location", "/home/a"], ["Status", "Ready"]]);
    expect(r.names).toEqual(["x.txt", "y.txt"]);
  });
  it("says how many folders when items come from several", () => {
    expect(itemFacts("Delete", ["/a/x", "/b/y"]).facts[2]).toEqual(["Locations", "2 folders"]);
  });
});

describe("notice duration and popup stacking", () => {
  it("clamps notification duration and scales toast timeouts cleanly", () => {
    expect(clampNoticeSeconds(undefined)).toBe(3);
    expect(clampNoticeSeconds(0)).toBe(1);
    expect(clampNoticeSeconds(99)).toBe(30);
    expect(noticeTimeoutMs(4)).toBe(4000);
    expect(noticeTimeoutMs(4, 2)).toBe(2000);
    expect(toastTimeoutMs(2, false)).toBe(2000);
    expect(toastTimeoutMs(5, true)).toBe(7500);
  });

  it("demotes oldest floating popups once maxPopups is exceeded while keeping them in history", () => {
    const base: Notice[] = [1, 2, 3, 4].map((id) => ({
      id,
      kind: "copy",
      title: `Notice ${id}`,
      at: id * 1000,
      popup: true,
    }));
    const capped = capPopupNotices(base, 2);
    expect(capped.demotedIds).toEqual([2, 1]);
    expect(capped.notices.map((n) => n.popup)).toEqual([false, false, true, true]);
  });
});
