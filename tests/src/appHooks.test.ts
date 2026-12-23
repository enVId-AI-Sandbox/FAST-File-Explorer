import { describe, expect, it } from "vitest";

const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
  readFileSync: (p: URL, enc: string) => string;
};
const src = readFileSync(new URL("../../src/App.tsx", import.meta.url), "utf8");

describe("App.tsx hook ordering and root boundary", () => {
  it("calls no React or store hooks after an early return in AppInner", () => {
    const start = src.indexOf("function AppInner()");
    const end = src.indexOf("\nconst DETACHED_KEY");
    expect(start).toBeGreaterThan(-1);
    expect(end).toBeGreaterThan(start);
    const body = src.slice(start, end).split(/\r?\n/);

    const hookRe =
      /^  (?:const|let|var)?\s*(?:\[[^\]]+\]|\{[^}]+\}|\w+)?\s*=?\s*use(?:State|Effect|LayoutEffect|Memo|Callback|Ref|Context|Reducer|SyncExternalStore|Store|Split|Terminal|Live|Appearance|Layout|Chrome|Mobile|Merge|T)\s*\(/;

    let firstEarlyReturn = -1;
    for (let i = 0; i < body.length; i++) {
      const line = body[i];
      if (/^  if\s*\(.*\)\s*return\b/.test(line) && firstEarlyReturn < 0) {
        firstEarlyReturn = i;
      }
      if (firstEarlyReturn >= 0 && hookRe.test(line)) {
        throw new Error(`Hook called after early return (line +${i + 1}): ${line.trim()}`);
      }
    }
    expect(firstEarlyReturn).toBeGreaterThan(0);
  });

  it("wraps AppInner in RootErrorBoundary so render errors never leave a blank gray window", () => {
    expect(src).toContain("class RootErrorBoundary extends Component");
    expect(src).toContain("<RootErrorBoundary>");
  });
});
