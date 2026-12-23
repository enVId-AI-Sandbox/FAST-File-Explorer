import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setupUiTestEnv, teardownUiTestEnv } from "../../helpers/uiTestHarness";
import { useStore } from "../../../src/store";
import { pathMenuItems } from "../../../src/components/pathMenu";
import { taskFromSelection } from "../../../src/components/tasksUtil";

describe("pathMenu & tasksUtil item/selection menu builders", () => {
  beforeEach(() => setupUiTestEnv("windows"));
  afterEach(() => teardownUiTestEnv());

  it("builds complete file and folder menus without duplicate multi-select artifacts on folders", () => {
    const folderItems = pathMenuItems(
      { path: "C:\\Users\\test\\Projects", isDir: true },
      [{ id: "ext-git", label: "Open Git GUI here", run: () => {} }],
      [{ id: "custom-top", label: "Inspect Folder", run: () => {} }],
    );
    const ids = folderItems.map((m) => m.id);
    expect(ids).toContain("open");
    expect(ids).toContain("openNewTab");
    expect(ids).toContain("openNewWindow");
    expect(ids).toContain("custom-top");
    expect(ids).toContain("ext-git");
    expect(ids).toContain("paste");
    expect(ids).not.toContain("openWith");

    const fileItems = pathMenuItems({ path: "C:\\Users\\test\\bundle.zip", isDir: false });
    const fileIds = fileItems.map((m) => m.id);
    expect(fileIds).toContain("openWith");
    expect(fileIds).toContain("reveal");
    expect(fileIds).toContain("archive-here");
    expect(fileIds).toContain("archive-to");
    expect(fileIds).not.toContain("paste");
    expect(fileIds).not.toContain("openNewTab");
  });

  it("toggles pin label dynamically when path is already pinned", () => {
    useStore.setState({ pins: [{ path: "C:\\Pinned", label: "Pinned", builtin: false, isFile: false }] });
    const pinnedMenu = pathMenuItems({ path: "C:\\Pinned", isDir: true });
    expect(pinnedMenu.find((m) => m.id === "pin")?.label).toBe("Unpin from sidebar");

    const unpinnedMenu = pathMenuItems({ path: "C:\\Other", isDir: true });
    expect(unpinnedMenu.find((m) => m.id === "pin")?.label).toBe("Pin to sidebar");
  });

  it("creates pre-filled automated backup tasks from single or multi-file selections", () => {
    const single = taskFromSelection(["C:\\Work\\report.pdf"], "C:\\Work");
    expect(single.name).toBe("Back up report.pdf");
    expect(single.actions[0].type).toBe("copy");
    if (single.actions[0].type === "copy") {
      expect(single.actions[0].from).toEqual(["C:\\Work\\report.pdf"]);
    }

    const multi = taskFromSelection(["C:\\Work\\a.txt", "C:\\Work\\b.txt"], "C:\\Work");
    expect(multi.name).toBe("Back up Work");
  });
});
