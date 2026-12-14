import { describe, expect, it } from "vitest";
import { sameShell, toMenu } from "./shellMenu";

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
