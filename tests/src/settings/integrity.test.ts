import { describe, expect, it } from "vitest";
import { adv, ADVANCED } from "../../../src/settings/advanced";
import { KEY_COMMANDS, KEY_GROUPS } from "../../../src/settings/keys";
import { PERF_PRESETS } from "../../../src/settings/presets";
import { SECTIONS, SETTINGS } from "../../../src/settings/schema";

describe("global settings and keyboard schema integrity", () => {
  it("contains unique keys across SETTINGS and ADVANCED, mapped to valid sections", () => {
    const settingKeys = SETTINGS.map((s) => s.key);
    expect(new Set(settingKeys).size).toBe(settingKeys.length);

    const advKeys = ADVANCED.map((a) => a.key);
    expect(new Set(advKeys).size).toBe(advKeys.length);

    const validSections = new Set<string>(SECTIONS);
    for (const def of SETTINGS) {
      expect(validSections.has(def.section), `${def.key} has unknown section ${def.section}`).toBe(true);
    }
    expect(adv<boolean>(null, "search.centeredModal")).toBe(false);
    expect(adv<boolean>(null, "ui.autoSave")).toBe(true);
    expect(adv<number>(null, "notify.seconds")).toBe(3);
    expect(adv<number>(null, "notify.maxPopups")).toBe(2);
    expect(adv<boolean>(null, "notify.showBadge")).toBe(true);
  });

  it("contains unique KEY_COMMANDS ids mapped to declared KEY_GROUPS", () => {
    const ids = KEY_COMMANDS.map((k) => k.id);
    expect(new Set(ids).size).toBe(ids.length);
    const groups = new Set<string>(KEY_GROUPS);
    for (const k of KEY_COMMANDS) {
      expect(groups.has(k.group), `${k.id} has unknown group ${k.group}`).toBe(true);
    }
  });

  it("exposes Data & speed limits controls and scales background read limits across performance tiers", () => {
    expect(SECTIONS).toContain("Data & speed limits");
    const limitKeys = SETTINGS.filter((s) => s.section === "Data & speed limits").map((s) => s.key);
    expect(limitKeys).toEqual(
      expect.arrayContaining([
        "transfer.dataLimitsStatus",
        "transfer.maxSpeedKb",
        "transfer.targetSpeedKb",
        "transfer.periodCapMb",
        "transfer.periodMinutes",
        "transfer.onPeriodLimit",
        "transfer.maxMinutes",
        "transfer.onTimeLimit",
        "advanced.perf.bgReadLimitKb",
      ]),
    );

    expect(PERF_PRESETS[0].patch["advanced.perf.bgReadLimitKb"]).toBe(2048);
    expect(PERF_PRESETS.at(-1)!.patch["advanced.perf.bgReadLimitKb"]).toBe(0);
    expect(adv<number>(null, "perf.bgReadLimitKb")).toBe(0);

    const sizeUnits = SETTINGS.find((s) => s.key === "advanced.files.sizeUnits");
    expect(sizeUnits?.section).toBe("General");
  });
});
