import { describe, expect, it } from "vitest";
import { filterPaletteActions, type PaletteAction } from "../../../src/components/CommandPalette";
import { splitAutocompletePath } from "../../../src/components/GoToDialog";

describe("GoToDialog splitAutocompletePath", () => {
  it("expands tilde to user home and splits parent directory and prefix", () => {
    expect(splitAutocompletePath("~/Doc", "C:\\Users\\alice", "\\")).toEqual({
      expanded: "C:\\Users\\alice\\Doc",
      parentDir: "C:\\Users\\alice\\",
      prefix: "doc",
    });

    expect(splitAutocompletePath("~/Downloads/", "/home/alice", "/")).toEqual({
      expanded: "/home/alice/Downloads/",
      parentDir: "/home/alice/Downloads/",
      prefix: "",
    });
  });

  it("handles root slash and relative search text safely", () => {
    expect(splitAutocompletePath("C:\\Windows\\Sys", undefined, "\\")).toEqual({
      expanded: "C:\\Windows\\Sys",
      parentDir: "C:\\Windows\\",
      prefix: "sys",
    });

    expect(splitAutocompletePath("/var/log", undefined, "/")).toEqual({
      expanded: "/var/log",
      parentDir: "/var/",
      prefix: "log",
    });

    expect(splitAutocompletePath("downloads", undefined, "\\")).toEqual({
      expanded: "downloads",
      parentDir: null,
      prefix: "downloads",
    });
  });
});

describe("CommandPalette filterPaletteActions", () => {
  const sample: PaletteAction[] = [
    {
      id: "toggleDetails",
      label: "Show or hide the Inspector (details pane)",
      group: "View and panels",
      aliases: ["inspector", "peek", "preview"],
      hotkey: "Alt+P",
      run: () => {},
    },
    {
      id: "rename",
      label: "Rename",
      group: "Files and folders",
      aliases: ["batch rename", "edit name"],
      hotkey: "F2",
      run: () => {},
    },
  ];

  it("matches by label, aliases, group, or hotkey", () => {
    expect(filterPaletteActions(sample, "peek").map((a) => a.id)).toEqual(["toggleDetails"]);
    expect(filterPaletteActions(sample, "batch rename").map((a) => a.id)).toEqual(["rename"]);
    expect(filterPaletteActions(sample, "f2").map((a) => a.id)).toEqual(["rename"]);
    expect(filterPaletteActions(sample, "").length).toBe(2);
  });
});
