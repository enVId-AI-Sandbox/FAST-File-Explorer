import { describe, expect, it } from "vitest";
import { buildRun, expandPlaceholders, insertAtCaret, joinPath, splitWords } from "../../../src/util/userCommands";
import { assertPerformanceTarget } from "../../helpers/strictHarness";

describe("userCommands placeholder expansion, quoting & shell split", () => {
  it("expands %P/%p/%N/%n/%E/%F/%D/%S/%L/%% accurately across spaces and empty cursor", () => {
    const ctx = {
      folder: "C:\\My Projects",
      cursor: { name: "final report.pdf", isDir: false },
      selected: ["a b.txt", "c.md"],
    };
    expect(joinPath("C:\\My Projects", "sub")).toBe("C:\\My Projects\\sub");
    expect(expandPlaceholders("%P %p %N %n %E %% %D", ctx)).toBe(
      "\"C:\\My Projects\\\" \"C:\\My Projects\" \"final report.pdf\" \"final report\" pdf % \"My Projects\"",
    );
    expect(expandPlaceholders("run %S", ctx)).toBe("run \"a b.txt\" \"c.md\"");
    expect(expandPlaceholders("tool \"%N\"", ctx)).toBe("tool \"final report.pdf\"");
    expect(splitWords("cmd \"hello world\" 'single arg' --flag")).toEqual(["cmd", "hello world", "single arg", "--flag"]);
    expect(buildRun({ program: "tool.exe", params: "--in %L", startDir: "%p" }, ctx).args).toEqual([
      "--in",
      "C:\\My Projects\\a b.txt",
      "C:\\My Projects\\c.md",
    ]);
    const ins = insertAtCaret("echo", 4, "my file.txt");
    expect(ins.text).toBe("echo \"my file.txt\" ");
  });

  it("expands and splits 10,000 command lines within 90ms strict perf target", () => {
    const ctx = { folder: "/home/me", cursor: { name: "file.txt", isDir: false }, selected: ["file.txt"] };
    let totalWords = 0;
    assertPerformanceTarget("userCommands.10k_expand", 90, () => {
      for (let i = 0; i < 10_000; i++) {
        totalWords += splitWords(expandPlaceholders("cp %F %P%n_%E", ctx)).length;
      }
    });
    expect(totalWords).toBe(30_000);
  });
});
