import { describe, expect, it } from "vitest";

const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as { readFileSync: (p: URL, enc: string) => string };
const appCss = readFileSync(new URL("../../../src/styles/app.css", import.meta.url), "utf8");
const shellCss = readFileSync(new URL("../../../src/styles/shell.css", import.meta.url), "utf8");
const mobileCss = readFileSync(new URL("../../../src/styles/mobile.css", import.meta.url), "utf8");

describe("app-wide checkbox CSS", () => {
  it("defines checkbox ticks in a single pseudo-element without dual ::before + ::after overlap", () => {
    expect(shellCss).not.toMatch(/input\[type="checkbox"\]:checked::before/);
    expect(appCss).toContain('input[type="checkbox"]::before { content: none; }');
    expect(appCss).toContain('input[type="checkbox"]:checked::after');
    expect(appCss).toContain('input[type="checkbox"]:indeterminate::after');
    expect(appCss).toMatch(/\.row-check-head\s*\{[^}]*top:\s*50%[^}]*translateY\(-50%\)/);
  });

  it("uses block layout on wide settings rows so CSS grid theme galleries never stretch vertically in Blink", () => {
    expect(appCss).toMatch(/\.setting\[data-wide\]\s*\{[^}]*display:\s*block/);
    expect(mobileCss).toMatch(/\.m-app\s+\.setting\[data-wide\]\s*\{[^}]*display:\s*block/);
    expect(mobileCss).toMatch(/\.m-app\s+\.setting\s*>\s*\.setting-text\s*\{[^}]*flex:\s*0\s+0\s+auto/);
  });
});
