import { describe, expect, it } from "vitest";

describe("setup wizard layout and language dropdown styling guards", () => {
  it("prevents interface card grid shrinking/overlap and styles the custom Select trigger", async () => {
    const nodeFs = "node:fs";
    const fs = await import(/* @vite-ignore */ nodeFs);
    const css = fs.readFileSync(new URL("../../../src/styles/shell.css", import.meta.url), "utf8") as string;

    expect(css).toMatch(/\.setup-stage\[data-fill\]\s*\{[^}]*flex:\s*1\s+0\s+auto/);
    expect(css).toMatch(/\.os-grid\s*\{[^}]*flex:\s*none/);
    expect(css).toMatch(/\.os-grid\s+\.os-preview\s*\{[^}]*flex:\s*none/);
    expect(css).toMatch(/\.setup-modes\s*\{[^}]*flex:\s*1\s+0\s+auto/);
    expect(css).toMatch(/\.os-col\s*>\s*button\s*\{[^}]*flex:\s*1\s+0\s+auto/);
    expect(css).toMatch(/\.setup-lang\s+\.cs-trigger\s*\{[^}]*height:\s*42px/);
    expect(css).toMatch(/\.setup-lang\s+\.cs-trigger\s*\{[^}]*border-radius:\s*10px/);
  });
});
