import { describe, expect, it } from "vitest";
import { adv } from "../../../src/settings/advanced";
import { SECTIONS, SETTINGS } from "../../../src/settings/schema";
import { groupSettingsBySection, searchSettings, settingsForSection } from "../../../src/settings/search";

describe("settings cross-referencing and deduplicated search", () => {
  it("shows cross-referenced settings inside secondary sections when browsing", () => {
    const perfItems = settingsForSection(SETTINGS, "Performance").map((d) => d.key);
    expect(perfItems[0]).toBe("presets.performance");
    expect(perfItems[1]).toBe("presets.profiles");
    expect(perfItems).toContain("performance.thumbnails");
    expect(perfItems).toContain("general.liveRefresh");
    expect(perfItems).toContain("advanced.cache.tempMaxFolders");

    const presetItems = settingsForSection(SETTINGS, "Presets and profiles").map((d) => d.key);
    expect(presetItems).toContain("presets.performance");
    expect(presetItems).toContain("presets.profiles");
  });

  it("never returns duplicate keys when searching across cross-referenced settings", () => {
    for (const q of ["preset", "profile", "thumbnail", "cache", "battery", "hidden"]) {
      const hits = searchSettings(SETTINGS, q);
      const keys = hits.map((d) => d.key);
      expect(new Set(keys).size, `query "${q}" had duplicate keys`).toBe(keys.length);

      const grouped = groupSettingsBySection(SETTINGS, SECTIONS, "Performance", q);
      const groupedKeys = grouped.flatMap(([, items]) => items.map((i) => i.key));
      expect(new Set(groupedKeys).size, `grouped "${q}" had duplicate keys`).toBe(groupedKeys.length);
    }
  });

  it("defaults Notion-style centered search modal to false and shows it in General and Search", () => {
    expect(adv<boolean>(null, "search.centeredModal")).toBe(false);
    const generalKeys = settingsForSection(SETTINGS, "General").map((d) => d.key);
    const searchKeys = settingsForSection(SETTINGS, "Search").map((d) => d.key);
    expect(generalKeys).toContain("advanced.search.centeredModal");
    expect(searchKeys).toContain("advanced.search.centeredModal");
  });

  it("indexes notification duration, stacking cap, and badge toggle settings", () => {
    for (const q of ["duration", "stack", "badge", "unread"]) {
      const hits = searchSettings(SETTINGS, q);
      expect(hits.some((d) => d.section === "Notifications"), `query "${q}" missed Notifications`).toBe(true);
    }
  });
});
