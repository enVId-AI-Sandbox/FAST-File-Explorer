import { describe, expect, it } from "vitest";
import viewerSrc from "../../../src/components/Viewer.tsx?raw";
import inspectorPeekSrc from "../../../src/components/InspectorPeek.tsx?raw";
import chromeSrc from "../../../src/components/Chrome.tsx?raw";
import paneTabsSrc from "../../../src/components/PaneTabs.tsx?raw";
import selectionBandSrc from "../../../src/components/useSelectionBand.ts?raw";
import appSrc from "../../../src/App.tsx?raw";

const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as {
  readFileSync: (p: URL, enc: string) => string;
};

const tauriConf = JSON.parse(
  readFileSync(new URL("../../../src-tauri/tauri.conf.json", import.meta.url), "utf8"),
) as { app: { security: { csp: string } } };

const shellCss = readFileSync(new URL("../../../src/styles/shell.css", import.meta.url), "utf8");
const appCss = readFileSync(new URL("../../../src/styles/app.css", import.meta.url), "utf8");
const fileViewSrc = readFileSync(new URL("../../../src/components/FileView.tsx", import.meta.url), "utf8");
const settingsPanelsSrc = readFileSync(new URL("../../../src/components/SettingsPanels.tsx", import.meta.url), "utf8");

describe("Inspector, Viewer, TabBar, Selection Band & Shell regression guards", () => {
  it("keeps CSP blob: and data: sources open for PDF, media, image, frame & object previews", () => {
    const csp = tauriConf.app.security.csp;
    for (const dir of ["img-src", "media-src", "frame-src", "child-src", "object-src"]) {
      expect(csp).toContain(`${dir} 'self' blob: data:`);
    }
  });

  it("keys Viewer media & iframes by path and cleans up blobs/playback on switch or close", () => {
    expect(viewerSrc).toContain("URL.revokeObjectURL");
    expect(viewerSrc).toContain("<video key={media.url}");
    expect(viewerSrc).toContain("<audio key={media.url}");
    expect(viewerSrc).toContain("<iframe key={media.url}");
    expect(viewerSrc).toContain("<iframe key={real}");
    expect(inspectorPeekSrc).toContain("URL.revokeObjectURL");
  });

  it("wires GPU FLIP layout transitions unconditionally in Chrome and PaneTabs without teleporting", () => {
    expect(chromeSrc).toContain("useLayoutFlip");
    expect(chromeSrc).toContain("tab-drop-shadow");
    expect(chromeSrc).toContain("tab-group-popover");
    expect(chromeSrc).toContain("tab-group-count");

    const paneFlipPos = paneTabsSrc.indexOf("useLayoutFlip(");
    const paneReturnPos = paneTabsSrc.indexOf("if (!pane) return null;");
    expect(paneFlipPos).toBeGreaterThan(0);
    expect(paneFlipPos).toBeLessThan(paneReturnPos);

    for (const cls of [".tab-drop-shadow", ".tab-group-popover", ".tab-group-swatch", ".tab-group-count"]) {
      expect(`${appCss}\n${shellCss}`).toContain(cls);
    }
  });

  it("avoids per-frame Set spread allocations in marquee drag and cleans up closing timer", () => {
    expect(selectionBandSrc).toContain("for (const k of next)");
    expect(selectionBandSrc).not.toContain("[...next].some");
    expect(selectionBandSrc).toContain("clearTimeout(closeTimer.current)");
  });

  it("keeps window chrome mounted during background unload and snaps finite entrance animations to visible", () => {
    expect(appSrc).toContain('id === "tabs" || id === "address" || id === "commands" || id === "sidebar"');
    expect(appSrc).toContain('document.documentElement.removeAttribute("data-background")');
    expect(shellCss).toContain("animation-duration: 0.001ms !important;");
    expect(shellCss).not.toContain(
      ":root[data-background] *, :root[data-background] *::before, :root[data-background] *::after { animation-play-state: paused !important;",
    );
  });

  it("flattens icon tiles across rows for smooth resize reflow, wraps notice text, and keeps crash log actions in-app", () => {
    expect(fileViewSrc).toContain("tileLayoutItems");
    expect(fileViewSrc).toContain("computeTileMoveMs");
    expect(shellCss).toContain("--tile-move-ms");

    expect(appCss).toContain(".notice .grow > div { overflow-wrap: anywhere;");
    expect(shellCss).toContain("grid-template-columns: minmax(0, 1fr)");

    expect(settingsPanelsSrc).toContain("openCrashFolderInApp");
    expect(settingsPanelsSrc).toContain("InAppSaveCrashModal");
    expect(settingsPanelsSrc).toContain("crashLogDelete");
    expect(settingsPanelsSrc).not.toContain("api.crashOpenFolder()");
  });
});
