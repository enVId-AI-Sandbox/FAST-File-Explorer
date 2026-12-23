import { describe, expect, it } from "vitest";
import { handleTerminalToggleKey, windowsScreen } from "../../../src/components/Terminal";
import { parseSaved } from "../../../src/terminal/state";

describe("the terminal screen on Windows", () => {
  it("is told a ConPTY is behind it, with the real build", () => {
    expect(windowsScreen({ os: "windows", windowsBuild: 22621 })).toEqual({ windowsPty: { backend: "conpty", buildNumber: 22621 } });
  });
  it("assumes a recent Windows 10 when the build is unknown", () => {
    expect(windowsScreen({ os: "windows" }).windowsPty?.buildNumber).toBe(19045);
  });
  it("is left alone on other systems", () => {
    expect(windowsScreen({ os: "linux" })).toEqual({});
    expect(windowsScreen(null)).toEqual({});
  });
  it("prevents default browser/WebView handling when toggling with the terminal shortcut", () => {
    let prevented = false;
    let stopped = false;
    let toggled = 0;
    const ok = handleTerminalToggleKey(
      {
        key: "`",
        code: "Backquote",
        ctrlKey: true,
        metaKey: false,
        shiftKey: false,
        altKey: false,
        preventDefault: () => (prevented = true),
        stopPropagation: () => (stopped = true),
      },
      null,
      () => {
        toggled++;
      },
    );
    expect(ok).toBe(true);
    expect(prevented).toBe(true);
    expect(stopped).toBe(true);
    expect(toggled).toBe(1);
  });

  it("drops corrupted or empty-pane saved terminal tabs safely", () => {
    const saved = parseSaved(
      JSON.stringify({
        open: true,
        active: "t1",
        tabs: [
          null,
          { id: "bad1", active: "p1", panes: [] },
          { id: "bad2", active: "p1" },
          { id: "good", active: "p1", panes: [{ id: "p1", sid: null, title: "pwsh", cwd: "/", elevated: false }] },
        ],
      }),
    );
    expect(saved.open).toBe(true);
    expect(saved.tabs).toHaveLength(1);
    expect(saved.tabs[0]?.id).toBe("good");
  });
});
