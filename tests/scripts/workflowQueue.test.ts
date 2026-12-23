import { describe, expect, it } from "vitest";

const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
  readFileSync: (p: URL, enc: string) => string;
};

describe("GitHub Actions concurrency", () => {
  it("queues subsequent workflow runs instead of cancelling running builds and deployments", () => {
    const buildYml = readFileSync(new URL("../../.github/workflows/build.yml", import.meta.url), "utf8");
    const pagesYml = readFileSync(new URL("../../.github/workflows/pages.yml", import.meta.url), "utf8");

    expect(buildYml).toContain("cancel-in-progress: false");
    expect(buildYml).not.toContain("cancel-in-progress: true");
    expect(pagesYml).toContain("cancel-in-progress: false");
    expect(pagesYml).not.toContain("cancel-in-progress: true");
  });
});
