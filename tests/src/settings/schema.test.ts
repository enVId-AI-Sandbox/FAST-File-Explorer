import { describe, expect, it } from "vitest";
import { ADVANCED, adv } from "../../../src/settings/advanced";
import { SECTIONS, SETTINGS, getSetting, setSetting } from "../../../src/settings/schema";
import { makeTestSettings } from "../../helpers/uiTestHarness";
import { assertPerformanceTarget, runStrict } from "../../helpers/strictHarness";
import { recordStrictError } from "../../helpers/strictConsole";

describe("Settings schema & advanced setting invariants", () => {
  it("keeps all setting keys unique and mapped to valid sections", () => {
    const validSections = new Set<string>(SECTIONS);
    const seenKeys = new Set<string>();
    for (const def of SETTINGS) {
      if (seenKeys.has(def.key)) {
        recordStrictError("schema.unique_keys", `Duplicate key in SETTINGS: ${def.key}`);
      }
      seenKeys.add(def.key);
      expect(validSections.has(def.section), `${def.key} has unknown section ${def.section}`).toBe(true);
      for (const extra of def.alsoIn ?? []) {
        expect(validSections.has(extra), `${def.key} has unknown alsoIn section ${extra}`).toBe(true);
      }
      expect(def.label.trim().length).toBeGreaterThan(0);
    }

    const advSeen = new Set<string>();
    for (const a of ADVANCED) {
      expect(advSeen.has(a.key), `Duplicate ADVANCED key: ${a.key}`).toBe(false);
      advSeen.add(a.key);
      expect(seenKeys.has(`advanced.${a.key}`), `ADVANCED.${a.key} missing from SETTINGS`).toBe(true);
    }
  });

  it("roundtrips primitive, viewLevel string/number coercion and advanced settings cleanly", () => {
    const s = makeTestSettings();
    setSetting(s, "general.showHidden", true);
    expect(getSetting(s, "general.showHidden")).toBe(true);

    setSetting(s, "appearance.viewLevel", "3");
    expect(s.appearance.viewLevel).toBe(3);
    expect(getSetting(s, "appearance.viewLevel")).toBe("3");

    setSetting(s, "advanced.notify.seconds", 9);
    expect(getSetting(s, "advanced.notify.seconds")).toBe(9);
    expect(adv(s, "notify.seconds")).toBe(9);

    setSetting(s, "advanced.notify.showBadge", false);
    expect(adv(s, "notify.showBadge")).toBe(false);
  });

  it("reads 10,000 settings within 60ms strict performance target", () => {
    const s = makeTestSettings();
    let ok = 0;
    runStrict("schema.bulk_read", () => {
      assertPerformanceTarget("schema.10k_getSetting", 60, () => {
        for (let i = 0; i < 10_000; i++) {
          if (getSetting(s, "advanced.notify.seconds") === 5 && getSetting(s, "general.showExtensions") === true) ok++;
        }
      });
    });
    expect(ok).toBe(10_000);
  });
});
