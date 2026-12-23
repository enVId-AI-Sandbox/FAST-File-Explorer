import { describe, expect, it } from "vitest";
import { extractTargetsFor } from "../../../src/components/Chrome";

describe("extractTargetsFor", () => {
  it("targets the selected archive file in a normal folder", () => {
    expect(extractTargetsFor("C:\\Downloads", ["C:\\Downloads\\photos.zip"])).toEqual(["C:\\Downloads\\photos.zip"]);
    expect(extractTargetsFor("C:\\Downloads", ["C:\\Downloads\\BACKUP.ZIP"])).toEqual(["C:\\Downloads\\BACKUP.ZIP"]);
    expect(extractTargetsFor("C:\\Downloads", ["C:\\Downloads\\data.tar.gz"])).toEqual(["C:\\Downloads\\data.tar.gz"]);
  });

  it("targets all selected archives when multiple items are selected", () => {
    expect(
      extractTargetsFor("C:\\Downloads", [
        "C:\\Downloads\\one.zip",
        "C:\\Downloads\\notes.txt",
        "C:\\Downloads\\two.7z",
      ]),
    ).toEqual(["C:\\Downloads\\one.zip", "C:\\Downloads\\two.7z"]);
  });

  it("targets the currently opened archive even when browsing inside a subfolder of it", () => {
    expect(
      extractTargetsFor("archive://C:\\Downloads\\world.zip!/region/data", [
        "archive://C:\\Downloads\\world.zip!/region/data/a.dat",
      ]),
    ).toEqual(["C:\\Downloads\\world.zip"]);
    expect(extractTargetsFor("archive://C:\\Downloads\\world.zip!/", [])).toEqual(["C:\\Downloads\\world.zip"]);
  });

  it("returns empty for regular files or empty selection", () => {
    expect(extractTargetsFor("C:\\Downloads", [])).toEqual([]);
    expect(extractTargetsFor("C:\\Downloads", ["C:\\Downloads\\report.pdf"])).toEqual([]);
  });
});
