import { describe, expect, it } from "vitest";
import type { Settings } from "../../../src/api";
import { commandById, commandsForSequence, comboOf, hasSequencePrefix, KEYS_OFF, PICKER_KEYS } from "../../../src/settings/keys";

function makeSettings(overrides: Partial<Settings> = {}): Settings {
  return {
    general: {},
    performance: {},
    appearance: {},
    privacy: {},
    locks: { pins: {} },
    updates: {},
    keys: {},
    advanced: {},
    profiles: [],
    setupDone: true,
    ...overrides,
  } as unknown as Settings;
}

describe("keyboard shortcuts: numpad, aliases, and 2-step sequences", () => {
  it("exposes commandPalette and goTo with aliases", () => {
    expect(commandById("commandPalette")?.default).toBe("Ctrl+Shift+P");
    expect(commandById("commandPalette")?.aliases).toContain("palette");
    expect(commandById("goTo")?.default).toBe("Ctrl+G");
    expect(commandById("goTo")?.aliases).toContain("jump");
  });

  it("recognizes all numpad keys in comboOf and PICKER_KEYS", () => {
    expect(comboOf({ key: "0", code: "Numpad0", ctrlKey: false, metaKey: false, shiftKey: false, altKey: false })).toBe("Num0");
    expect(comboOf({ key: "9", code: "Numpad9", ctrlKey: true, metaKey: false, shiftKey: false, altKey: false })).toBe("Ctrl+Num9");
    expect(comboOf({ key: ".", code: "NumpadDecimal", ctrlKey: false, metaKey: false, shiftKey: false, altKey: false })).toBe("Num.");
    expect(comboOf({ key: "Enter", code: "NumpadEnter", ctrlKey: false, metaKey: false, shiftKey: false, altKey: false })).toBe("NumEnter");

    const numpadGroup = PICKER_KEYS.find((g) => g.group === "Number pad");
    expect(numpadGroup?.keys).toEqual(
      expect.arrayContaining(["Num0", "Num5", "Num9", "Num+", "Num-", "Num*", "Num/", "Num.", "NumEnter"]),
    );
  });

  it("matches 2-step key sequences and respects disabled shortcuts", () => {
    const settings = makeSettings({
      keys: { goTo: "G G", toggleDetails: "Ctrl+K Ctrl+D" },
    });

    expect(hasSequencePrefix(settings, "G")).toBe(true);
    expect(hasSequencePrefix(settings, "Ctrl+K")).toBe(true);
    expect(hasSequencePrefix(settings, "X")).toBe(false);

    expect(commandsForSequence(settings, "G", "G")).toContain("goTo");
    expect(commandsForSequence(settings, "Ctrl+K", "Ctrl+D")).toContain("toggleDetails");
    expect(commandsForSequence(settings, "G", "X")).toEqual([]);

    const disabled = makeSettings({
      keys: { goTo: "G G" },
      advanced: { [KEYS_OFF]: "goTo" },
    });
    expect(hasSequencePrefix(disabled, "G")).toBe(false);
    expect(commandsForSequence(disabled, "G", "G")).toEqual([]);
  });
});
