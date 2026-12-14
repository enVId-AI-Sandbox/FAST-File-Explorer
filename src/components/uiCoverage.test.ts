import { describe, expect, it } from "vitest";
import { recordStrictError } from "../test/strictConsole";

const ALL_UI_FILES = Object.keys(
  import.meta.glob(["../App.tsx", "../docs/*.tsx", "./*.tsx"]),
);

const UI_TEST_SOURCES = import.meta.glob(
  [
    "./uiPrimitives.test.ts",
    "./uiShell.test.ts",
    "./uiViews.test.ts",
    "./uiDialogs.test.ts",
    "./uiToolsAndPanels.test.ts",
    "./uiSettingsAndDocs.test.ts",
  ],
  { query: "?raw", import: "default", eager: true },
) as Record<string, string>;

describe("Exhaustive UI Component Coverage Guard", () => {
  it("covers every .tsx file across src/App.tsx, src/docs/*.tsx and src/components/*.tsx", () => {
    const combinedTests = Object.values(UI_TEST_SOURCES).join("\n");
    expect(ALL_UI_FILES.length).toBeGreaterThanOrEqual(60);

    const uncovered: string[] = [];
    for (const relPath of ALL_UI_FILES) {
      const baseNoExt = relPath.replace(/^.*\//, "").replace(/\.tsx$/, "");
      const importPattern =
        relPath === "../App.tsx"
          ? "../App"
          : relPath.startsWith("../docs/")
            ? `../docs/${baseNoExt}`
            : `./${baseNoExt}`;

      if (!combinedTests.includes(importPattern)) {
        uncovered.push(relPath);
        recordStrictError("uiCoverage", `Uncovered UI module: ${relPath} (expected import "${importPattern}")`);
      }
    }

    expect(uncovered, `Uncovered UI modules: ${uncovered.join(", ")}`).toEqual([]);
  });
});
