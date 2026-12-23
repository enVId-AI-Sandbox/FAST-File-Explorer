import { describe, expect, it } from "vitest";
import { fileTypeOf, KNOWN_EXTENSIONS } from "../../../src/util/fileTypes";
import { assertPerformanceTarget } from "../../helpers/strictHarness";

describe("fileTypes resolution and sniffed ambiguity handling", () => {
  it("resolves extensions, special extensionless names, and sniffed look overrides", () => {
    expect(KNOWN_EXTENSIONS).toBeGreaterThan(100);
    expect(fileTypeOf("App.TSX", "code")?.label).toBe("TSX");
    expect(fileTypeOf("Makefile", "code")?.label).toBe("MAKE");
    expect(fileTypeOf("Dockerfile", "text")?.label).toBe("DOCK");
    expect(fileTypeOf("clip.ts", "code", "ts:video")).toMatchObject({ glyph: "video", label: "VID" });
    expect(fileTypeOf("strings.ts", "code", "ts:qt")).toMatchObject({ glyph: "data", label: "QT" });
    expect(fileTypeOf("track.mod", "file", "mod:music")?.glyph).toBe("audio");

    // Leading dotfiles without another extension do not match `dot > 0` extension table.
    expect(fileTypeOf(".gitignore", "file")).toBeUndefined();
    expect(fileTypeOf(".gitignore", "code")?.label).toBe("CODE");
    expect(fileTypeOf("", "file")).toBeUndefined();
  });

  it("resolves 20,000 file type lookups inside strict 30ms budget", () => {
    const names = ["video.ts", "README", "backup.tar.gz", "script.rs", "photo.JPG", ".env"];
    assertPerformanceTarget("fileTypes.20k_lookup", 30, () => {
      let hits = 0;
      for (let i = 0; i < 20_000; i++) {
        if (fileTypeOf(names[i % names.length], "file")) hits++;
      }
      expect(hits).toBeGreaterThan(10_000);
    });
  });
});
