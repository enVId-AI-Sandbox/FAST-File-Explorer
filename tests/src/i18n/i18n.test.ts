import { describe, expect, it } from "vitest";
import { LANGUAGES, resolveLanguage, translate } from "../../../src/i18n/index";
import { KEYS } from "../../../src/i18n/keys";
import de from "../../../src/i18n/locales/de";
import es from "../../../src/i18n/locales/es";
import fr from "../../../src/i18n/locales/fr";
import itDict from "../../../src/i18n/locales/it";
import ja from "../../../src/i18n/locales/ja";
import ko from "../../../src/i18n/locales/ko";
import pt from "../../../src/i18n/locales/pt";
import ru from "../../../src/i18n/locales/ru";
import zh from "../../../src/i18n/locales/zh";
import { assertPerformanceTarget } from "../../helpers/strictHarness";
import { recordStrictError } from "../../helpers/strictConsole";

const LOCALE_MAPS: Record<string, Record<string, string>> = {
  de,
  es,
  fr,
  it: itDict,
  ja,
  ko,
  pt,
  ru,
  zh,
};

function placeholders(s: string): string[] {
  return [...s.matchAll(/\{([a-zA-Z0-9_]+)\}/g)].map((m) => m[1]).sort();
}

describe("i18n translation parity, placeholder integrity & speed", () => {
  it("preserves exact English placeholder names across all 9 locales without missing translations", () => {
    for (const lang of LANGUAGES.filter((l) => l.code !== "en")) {
      const dict = LOCALE_MAPS[lang.code];
      expect(dict, `Missing dict for ${lang.code}`).toBeDefined();
      for (const en of KEYS) {
        const translated = dict[en];
        if (!translated || !translated.trim()) {
          recordStrictError(`i18n.${lang.code}`, `Empty translation for "${en}"`);
        }
        expect(translated).toBeTruthy();
        expect(placeholders(translated), `${lang.code}: placeholder mismatch for "${en}"`).toEqual(placeholders(en));
      }
    }
  });

  it("resolves system language tags safely and hits 10k translate perf target", () => {
    expect(resolveLanguage("auto", ["fr-CA", "en-US"])).toBe("fr");
    expect(resolveLanguage("auto", ["xx-ZZ", "de-DE"])).toBe("de");
    expect(resolveLanguage("unknown", ["en-US"])).toBe("en");
    expect(resolveLanguage("ja", ["en-US"])).toBe("ja");

    let totalLen = 0;
    assertPerformanceTarget("i18n.10k_translate", 75, () => {
      for (let i = 0; i < 10_000; i++) {
        totalLen += translate("es", "Step {i} of {n}", { i: (i % 6) + 1, n: 6 }).length;
      }
    });
    expect(totalLen).toBeGreaterThan(50_000);
  });
});
