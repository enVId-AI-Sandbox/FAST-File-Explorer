import { describe, expect, it } from "vitest";
import { THEMES } from "../../../src/util/themes";
import { auditTheme, contrast, over, parseColor, themeVars } from "../../../src/util/themeAudit";

// The css file is read from disk: importing it with ?raw gives an empty string under the test runner's CSS handling.
// (The module name is joined so the type checker, which has no Node types here, does not look for it.)
const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as { readFileSync: (p: URL, enc: string) => string };
const css = readFileSync(new URL("../../../src/styles/tokens.css", import.meta.url), "utf8");

describe("color maths", () => {
  it("reads the colors the themes use", () => {
    expect(parseColor("#fff")).toEqual([255, 255, 255, 1]);
    expect(parseColor("#1c1c1c")).toEqual([28, 28, 28, 1]);
    expect(parseColor("rgba(255, 255, 255, .06)")).toEqual([255, 255, 255, 0.06]);
    expect(parseColor("color-mix(in srgb, red 20%, transparent)")).toBeNull();
  });
  it("matches the published contrast ratios", () => {
    expect(contrast([0, 0, 0, 1], [255, 255, 255, 1])).toBeCloseTo(21, 0);
    expect(contrast([119, 119, 119, 1], [255, 255, 255, 1])).toBeCloseTo(4.48, 1);
  });
  it("lays a translucent color over the page", () => {
    expect(over([255, 255, 255, 0.5], [0, 0, 0, 1])).toEqual([127.5, 127.5, 127.5, 1]);
  });
});

describe("every built-in theme is readable", () => {
  for (const t of THEMES) {
    it(t.name, () => {
      expect(auditTheme(themeVars(css, t.id))).toEqual([]);
    });
  }

  it("keeps Windows XP and Windows 95 tab bars high-contrast without flooding inactive tabs in bright blue", () => {
    const shellCss = readFileSync(new URL("../../../src/styles/shell.css", import.meta.url), "utf8").replace(/\r\n/g, "\n");
    expect(shellCss).toContain(':root[data-chrome="winxp"] .tab {');
    expect(shellCss).toContain(':root[data-chrome="winxp"] .title-bar {\n  background: linear-gradient(180deg, color-mix(in srgb, var(--accent) 18%,');
    expect(shellCss).toContain(':root[data-chrome="win95"] .title-bar {\n  background: var(--bg);\n  color: var(--text);');
    expect(shellCss).toContain(':root[data-chrome="win95"] .tab {\n  color: var(--text);');
  });
});
