import { describe, expect, it } from "vitest";
import type { Settings } from "../../../src/api";
import { adv } from "../../../src/settings/advanced";
import { applyPatch, applyUiPreset, PERF_PRESETS, UI_PRESETS } from "../../../src/settings/presets";
import { SETTINGS } from "../../../src/settings/schema";
import { resolveAnimationConfig, resolveAnimationTier } from "../../../src/util/animations";
import detailsPaneSrc from "../../../src/components/DetailsPane.tsx?raw";
import contextMenuSrc from "../../../src/components/ContextMenu.tsx?raw";
import chromeSrc from "../../../src/components/Chrome.tsx?raw";
import appSrc from "../../../src/App.tsx?raw";
import paneTabsSrc from "../../../src/components/PaneTabs.tsx?raw";
import fileViewSrc from "../../../src/components/FileView.tsx?raw";
import { useLayoutFlip } from "../../../src/util/useReflowFlip";

const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
  readFileSync: (p: URL, enc: string) => string;
};
const shellCss = readFileSync(new URL("../../../src/styles/shell.css", import.meta.url), "utf8");
const appCss = readFileSync(new URL("../../../src/styles/app.css", import.meta.url), "utf8");

const emptySettings = () => ({
  general: {},
  performance: {},
  appearance: {
    theme: "dark",
    accent: "#4cc2ff",
    density: "comfortable",
    viewLevel: 0,
    customCss: "",
    layout: {},
    style: {},
    showDetailsPane: false,
  },
  privacy: {},
  locks: { pins: {} },
  updates: {},
  keys: {},
  advanced: {},
  profiles: [],
  setupDone: true,
}) as unknown as Settings;

describe("resolveAnimationTier", () => {
  it("maps performance intensity ranges to rough, balanced, smooth, and expressive", () => {
    expect(resolveAnimationTier("auto", 0)).toBe("rough");
    expect(resolveAnimationTier("auto", 20)).toBe("rough");
    expect(resolveAnimationTier("auto", 21)).toBe("balanced");
    expect(resolveAnimationTier("auto", 45)).toBe("balanced");
    expect(resolveAnimationTier("auto", 46)).toBe("smooth");
    expect(resolveAnimationTier("auto", 80)).toBe("smooth");
    expect(resolveAnimationTier("auto", 81)).toBe("expressive");
    expect(resolveAnimationTier("auto", 100)).toBe("expressive");
  });

  it("honors explicit animation level overrides", () => {
    expect(resolveAnimationTier("rough", 100)).toBe("rough");
    expect(resolveAnimationTier("expressive", 5)).toBe("expressive");
  });
});

describe("resolveAnimationConfig", () => {
  it("uses lightweight stepped easing for rough tier and spring easing for expressive tier", () => {
    const rough = resolveAnimationConfig(true, "auto", 10);
    expect(rough.motion).toBe("on");
    expect(rough.tier).toBe("rough");
    expect(rough.vars["--anim-ease"]).toBe("steps(2, end)");
    expect(rough.vars["--anim-fast"]).toBe("55ms");

    const god = resolveAnimationConfig(true, "auto", 100);
    expect(god.motion).toBe("on");
    expect(god.tier).toBe("expressive");
    expect(god.vars["--anim-ease"]).toBe("cubic-bezier(0.4, 0, 0.18, 1)");
    expect(god.vars["--anim-spring"]).toContain("cubic-bezier");
    expect(parseInt(god.vars["--anim-fast"], 10)).toBeLessThanOrEqual(115);
    expect(parseInt(god.vars["--anim-mid"], 10)).toBeLessThanOrEqual(160);
    expect(parseInt(god.vars["--anim-select"], 10)).toBeLessThanOrEqual(65);

    const balanced = resolveAnimationConfig(true, "balanced", 50);
    expect(balanced.vars["--anim-ease"]).toBe("cubic-bezier(0.4, 0, 0.2, 1)");
    expect(parseInt(balanced.vars["--anim-fast"], 10)).toBeLessThanOrEqual(90);
  });

  it("zeroes durations when animations are turned off", () => {
    const off = resolveAnimationConfig(false, "auto", 100);
    expect(off.motion).toBe("off");
    expect(off.vars["--anim-fast"]).toBe("0ms");
    expect(off.vars["--anim-mid"]).toBe("0ms");
    expect(off.vars["--anim-slow"]).toBe("0ms");

    const onBat = resolveAnimationConfig(true, "auto", 95, true, false);
    expect(onBat.motion).toBe("on");
    expect(onBat.tier).toBe("rough");

    const lowBat = resolveAnimationConfig(true, "auto", 95, true, true);
    expect(lowBat.motion).toBe("off");
    expect(lowBat.vars["--anim-fast"]).toBe("0ms");
  });
});

describe("animation settings & OS presets", () => {
  it("exposes UI animation controls in both Appearance and Themes", () => {
    for (const key of ["advanced.ui.animations", "advanced.ui.animationLevel", "advanced.ui.customAnimations"]) {
      const def = SETTINGS.find((s) => s.key === key);
      expect(def, key).toBeDefined();
      expect(def!.section).toBe("Appearance");
      expect(def!.alsoIn).toContain("Themes");
    }
  });

  it("enables lightweight UI animations by default across desktop presets", () => {
    for (const id of ["windows", "windows10", "winxp", "win95", "mac-glass", "macos", "mac-classic", "linux", "kde", "xfce"]) {
      const s = emptySettings();
      const preset = UI_PRESETS.find((p) => p.id === id)!;
      applyUiPreset(s, preset, true);
      expect(adv<boolean>(s, "ui.animations"), id).toBe(true);
    }
  });

  it("keeps OS animation preference enabled across performance tiers", () => {
    const barebones = PERF_PRESETS.find((p) => p.id === "barebones")!;
    const godlike = PERF_PRESETS.find((p) => p.id === "godlike")!;

    const mac = emptySettings();
    applyUiPreset(mac, UI_PRESETS.find((p) => p.id === "macos")!, true);
    applyPatch(mac, barebones.patch);
    expect(adv<boolean>(mac, "ui.animations")).toBe(true);

    const win = emptySettings();
    applyUiPreset(win, UI_PRESETS.find((p) => p.id === "windows")!, true);
    applyPatch(win, godlike.patch);
    expect(adv<boolean>(win, "ui.animations")).toBe(true);
  });
});

describe("ease-in-out appear, selection, menu switch, resize & live measuring contracts", () => {
  it("defines directional ease-in-out keyframes, marquee closing fade, and resize animation guards", () => {
    for (const token of [
      "@keyframes fe-from-left",
      "@keyframes fe-from-right",
      "@keyframes fe-from-top",
      "@keyframes fe-from-bottom",
      "@keyframes fe-submenu-in",
      "@keyframes fe-submenu-flip-in",
      "@keyframes fe-band-in",
      "@keyframes fe-band-out",
      ".select-band[data-closing]",
      ".context-menu[data-submenu=\"1\"]",
      ".context-menu[data-submenu=\"1\"][data-flip=\"left\"]",
      ":not([data-resizing]) .sidebar-wrap",
      ".measuring-live-pill",
      ".tile-positioned",
      "transition: translate",
    ]) {
      expect(shellCss).toContain(token);
    }
  });

  it("keys submenus for transition replay, shows periodic partial stats, and seeds multi-selection synchronously", () => {
    expect(contextMenuSrc).toContain("<Panel key={open.id}");
    expect(detailsPaneSrc).toContain("Still reading folder");
    expect(detailsPaneSrc).toContain("displayStats");
    expect(detailsPaneSrc).toContain("seedMultiSummary");
    expect(detailsPaneSrc).toContain("seedFolderStatsFromListing");
    expect(detailsPaneSrc).toContain("multi-stats-updated");
  });

  it("animates tab reordering via useLayoutFlip (no teleporting), Chrome tab group popovers, and popouts", () => {
    expect(typeof useLayoutFlip).toBe("function");
    expect(chromeSrc).toContain("useLayoutFlip");
    expect(chromeSrc).toContain("tab-drop-shadow");
    expect(chromeSrc).toContain("tab-group-popover");
    expect(paneTabsSrc).toContain("useLayoutFlip");
    expect(fileViewSrc).toContain("startTransition");
    expect(appCss).toContain(".tab-group-count");
    for (const token of [
      ".tab-drop-shadow",
      ".tab-group-popover",
      ".pane-tab",
      ".popout-panel",
      ".filter-panel",
      ".details-row",
      ".drive-card",
      ".pin-card",
    ]) {
      expect(shellCss).toContain(token);
    }
  });

  it("never freezes entrance animations at opacity 0 in background, keeps chrome mounted, and preserves hook order in DetailsPane", () => {
    expect(shellCss).not.toContain(":root[data-background] *, :root[data-background] *::before, :root[data-background] *::after { animation-play-state: paused !important;");
    expect(shellCss).toContain("animation-duration: 0.001ms !important;");
    expect(appSrc).toContain('removeAttribute("data-background")');
    expect(appSrc).toContain('id === "tabs" || id === "address" || id === "commands" || id === "sidebar"');
    const hookPos = detailsPaneSrc.indexOf("const seededPartial = useMemo");
    const earlyRetPos = detailsPaneSrc.indexOf("if (selection.length > 1)");
    expect(hookPos).toBeGreaterThan(0);
    expect(hookPos).toBeLessThan(earlyRetPos);
    expect(detailsPaneSrc).toContain("statsInFlightFor.current === targetKey");
  });

  it("prevents infinite progress/sweep bars from strobing at 0.001ms under background or prefers-reduced-motion", () => {
    expect(shellCss).toContain("animation-iteration-count: 1 !important;");
    expect(shellCss).toContain(":root[data-background] .pack-progress-bar[data-indeterminate]");
    expect(shellCss).toContain(":root[data-background] .measuring-dot");
    expect(shellCss).toContain(".loading-bar[data-indeterminate] > i");
    expect(shellCss).toContain("animation: none !important;");
  });
});

describe("details pane multi-select animation stability", () => {
  it("fades in .multi-summary once, disables per-row fade replay on .type-row, and animates .meter-fill width", () => {
    expect(shellCss).toMatch(/:root\[data-motion="on"\]\s+\.multi-summary\s*\{[^}]*animation:\s*fe-from-bottom/);
    expect(shellCss).toMatch(/:root\[data-motion="on"\]\s+\.details-pane\s+\.type-row\s*\{[^}]*animation:\s*none/);
    expect(shellCss).toMatch(/:root\[data-motion="on"\]\s+\.meter-fill\s*\{[^}]*transition:\s*width\b/);
    const rowAnimBlock = /:root\[data-motion="on"\]\s+\.live-file-row[\s\S]*?\}/m.exec(shellCss)?.[0] ?? "";
    expect(rowAnimBlock).not.toContain(".type-row");
  });
});
