import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { createElement } from "react";
import { Select, computeMenuRect, nextOptionIndex, type SelectOption } from "../../../src/components/CustomSelect";

describe("CustomSelect placement & keyboard helpers", () => {
  it("clamps horizontal overflow and flips upward near the bottom viewport edge", () => {
    const down = computeMenuRect(
      { left: 20, top: 80, bottom: 112, width: 150 },
      { width: 800, height: 600 },
      5,
    );
    expect(down.placedAbove).toBe(false);
    expect(down.top).toBe(116);
    expect(down.left).toBe(20);
    expect(down.width).toBe(190);

    const flipped = computeMenuRect(
      { left: 740, top: 530, bottom: 562, width: 120 },
      { width: 800, height: 600 },
      8,
    );
    expect(flipped.placedAbove).toBe(true);
    expect(flipped.left).toBeLessThanOrEqual(800 - flipped.width - 8);
    expect(flipped.top).toBeLessThan(530);
  });

  it("navigates across enabled options and skips disabled rows", () => {
    const opts: SelectOption<string>[] = [
      { value: "a", label: "Alpha" },
      { value: "b", label: "Beta", disabled: true },
      { value: "c", label: "Gamma" },
    ];
    expect(nextOptionIndex(opts, 0, 1)).toBe(2);
    expect(nextOptionIndex(opts, 2, 1)).toBe(0);
    expect(nextOptionIndex(opts, 0, -1)).toBe(2);
    expect(nextOptionIndex(opts, 2, "first")).toBe(0);
    expect(nextOptionIndex(opts, 0, "last")).toBe(2);
    expect(nextOptionIndex([{ value: "x", label: "X", disabled: true }], 0, 1)).toBe(-1);
  });

  it("renders a custom combobox button instead of a native OS <select>", () => {
    const html = renderToStaticMarkup(
      createElement(Select, {
        ariaLabel: "Protocol",
        value: "sftp",
        options: [
          { value: "sftp", label: "SFTP (SSH)" },
          { value: "ftp", label: "FTP" },
        ],
        onChange: () => {},
      }),
    );
    expect(html).not.toContain("<select");
    expect(html).toContain('role="combobox"');
    expect(html).toContain("SFTP (SSH)");
    expect(html).toContain("cs-trigger");
  });
});
