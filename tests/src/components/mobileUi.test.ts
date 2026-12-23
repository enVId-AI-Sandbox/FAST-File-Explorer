import { describe, expect, it } from "vitest";
import { DEFAULT_PORT, fieldsFromUrl, isValidServerPort, PROTOCOLS } from "../../../src/components/ConnectServer";
import { mobileRowMetrics } from "../../../src/components/FileView";
import { mobileSectionGroupsFor } from "../../../src/components/SettingsView";
import { isVersionNewer, mobileUpdateDownloadUrl, pickMobileReleaseUpdate } from "../../../src/components/UpdatesPanel";
import { SETTINGS } from "../../../src/settings/schema";
import { MOBILE_PERF_PRESETS, UI_PRESETS } from "../../../src/settings/presets";
import { openExternalUrl } from "../../../src/util/native";
import type { UpdateInfo } from "../../../src/api";

describe("mobile row density metrics", () => {
  it("supports expanded Samsung-like rows, compact rows, and ultra-compact rows", () => {
    const exp = mobileRowMetrics("comfortable", 0, 1);
    const cmp = mobileRowMetrics("compact", 0, 1);
    const ult = mobileRowMetrics("ultraCompact", 0, 1);
    expect(exp.rowHeight).toBeGreaterThan(cmp.rowHeight);
    expect(cmp.rowHeight).toBeGreaterThan(ult.rowHeight);
    expect(exp.thumbPx).toBeGreaterThan(ult.thumbPx);
    expect(exp.rowHeight).toBe(74);
    expect(cmp.rowHeight).toBe(58);
    expect(ult.rowHeight).toBe(46);
  });

  it("respects custom row height floor and zoom multiplier", () => {
    expect(mobileRowMetrics("comfortable", 10, 1).rowHeight).toBe(42);
    expect(mobileRowMetrics("compact", 0, 1.5).rowHeight).toBe(87);
  });
});

describe("mobile settings taxonomy", () => {
  it("organizes all applicable settings into intuitive groups without desktop dock panels", () => {
    const androidAvailable = SETTINGS.filter((d) => !d.os || d.os.includes("android"));
    const groups = mobileSectionGroupsFor(androidAvailable, "android");
    const ids = groups.flatMap((g) => g.items.map((i) => i.id));
    expect(ids).toContain("Appearance");
    expect(ids).toContain("Thumbnails");
    expect(ids).toContain("Performance");
    expect(ids).toContain("Updates");
    expect(ids).toContain("About");
    expect(ids).toContain("Folder views");
    expect(ids).not.toContain("Layout");
    expect(ids).not.toContain("Navigation pane");
    expect(ids).not.toContain("macOS permissions");
  });

  it("fast mobile presets enable thumbnail previews with short settle delays", () => {
    for (const p of MOBILE_PERF_PRESETS) {
      if (p.id !== "m-essential") {
        expect(p.patch["advanced.thumbs.inSmall"]).toBe(true);
      }
      expect(Number(p.patch["advanced.perf.thumbDelayMs"])).toBeLessThanOrEqual(120);
    }
    expect(UI_PRESETS.filter((p) => p.mobile).map((p) => p.id)).toEqual(["google", "samsung", "apple"]);
  });
});

describe("ConnectServer protocol & URL helpers", () => {
  it("parses sftp/ssh/ftp/webdav URLs accurately", () => {
    expect(fieldsFromUrl("sftp://alice@files.example.org:2222/srv/media")).toEqual({
      protocol: "sftp",
      tls: false,
      user: "alice",
      host: "files.example.org",
      port: "2222",
      path: "/srv/media",
    });
    expect(fieldsFromUrl("dav://nas.local/webdav")).toMatchObject({
      protocol: "dav",
      tls: false,
      host: "nas.local",
      path: "/webdav",
    });
    expect(fieldsFromUrl("smb://nas.local/media")).toMatchObject({
      protocol: "smb",
      host: "nas.local",
      path: "media",
    });
    expect(fieldsFromUrl("\\\\nas.local\\media\\photos")).toMatchObject({
      protocol: "smb",
      host: "nas.local",
      path: "media/photos",
    });
  });

  it("provides standard ports and rejects invalid ports", () => {
    expect(PROTOCOLS.map((p) => p.id)).toEqual(["sftp", "ssh", "ftp", "dav", "smb"]);
    expect(DEFAULT_PORT("sftp", false)).toBe(22);
    expect(DEFAULT_PORT("ftp", false)).toBe(21);
    expect(DEFAULT_PORT("smb", false)).toBe(445);
    expect(DEFAULT_PORT("dav", true)).toBe(443);
    expect(DEFAULT_PORT("dav", false)).toBe(80);
    expect(isValidServerPort(22)).toBe(true);
    expect(isValidServerPort(0)).toBe(false);
    expect(isValidServerPort(70000)).toBe(false);
  });
});

describe("mobile release detection & download URL routing", () => {
  it("detects semver upgrades accurately", () => {
    expect(isVersionNewer("42.0.0", "41.7.0")).toBe(true);
    expect(isVersionNewer("v42.1.0", "42.0.9")).toBe(true);
    expect(isVersionNewer("41.7.0", "41.7.0")).toBe(false);
    expect(isVersionNewer("40.9.0", "41.7.0")).toBe(false);
  });

  it("picks the newest Android APK or iOS IPA asset from GitHub Releases", () => {
    const releases = [
      { draft: true, tag_name: "v43.0.0", published_at: "2026-12-08T00:00:00Z", assets: [{ name: "app.apk", browser_download_url: "https://draft/app.apk" }] },
      {
        tag_name: "v42.0.0",
        published_at: "2026-12-06T00:00:00Z",
        html_url: "https://github.com/enVIdPluginSuite/file-explorer/releases/tag/v42.0.0",
        assets: [
          { id: 1, name: "FAST-File-Explorer-android.apk", size: 22_000_000, browser_download_url: "https://github.com/enVIdPluginSuite/file-explorer/releases/download/v42.0.0/FAST.apk" },
          { id: 2, name: "FAST-File-Explorer-ios.ipa", size: 19_000_000, browser_download_url: "https://github.com/enVIdPluginSuite/file-explorer/releases/download/v42.0.0/FAST.ipa" },
        ],
      },
    ];
    expect(pickMobileReleaseUpdate(releases, "android")?.downloadUrl).toContain("FAST.apk");
    expect(pickMobileReleaseUpdate(releases, "ios")?.downloadUrl).toContain("FAST.ipa");
  });

  it("falls back to the repository releases page when no direct download URL exists", () => {
    const baseInfo: UpdateInfo = {
      status: "available",
      version: "41.7.0",
      sha: null,
      latest: null,
      ready: null,
      message: "",
      tokenSet: false,
      lastCheck: 0,
    };
    expect(mobileUpdateDownloadUrl(baseInfo, "enVIdPluginSuite/file-explorer")).toBe(
      "https://github.com/enVIdPluginSuite/file-explorer/releases/latest",
    );
    expect(
      mobileUpdateDownloadUrl({
        ...baseInfo,
        latest: {
          source: "release",
          version: "42.0.0",
          runId: 0,
          artifactId: 1,
          sha: "",
          branch: "main",
          createdAt: "",
          size: 10,
          downloadUrl: "https://example.com/FAST.apk",
        },
      }),
    ).toBe("https://example.com/FAST.apk");
  });

  it("rejects non-HTTP URLs in external browser opener", () => {
    expect(openExternalUrl("javascript:alert(1)")).toBe(false);
    expect(openExternalUrl("file:///etc/passwd")).toBe(false);
  });
});

describe("UI consistency & CSS layering guards", () => {
  it("uses custom <Select> across components with zero raw <select> elements", () => {
    const modules = import.meta.glob("../../../src/components/*.tsx", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
    const entries = Object.entries(modules).filter(([p]) => !p.endsWith("CustomSelect.tsx"));
    expect(entries.length).toBeGreaterThan(10);
    for (const [file, src] of entries) {
      expect(src, `${file} should not contain native <select>`).not.toMatch(/<select[\s>]/);
    }
  });

  it("maintains monotonic z-index stacking across overlays, menus, custom selects, and toasts", async () => {
    const nodeFs = "node:fs";
    const fs = await import(/* @vite-ignore */ nodeFs);
    const appCss = fs.readFileSync(new URL("../../../src/styles/app.css", import.meta.url), "utf8") as string;
    const shellCss = fs.readFileSync(new URL("../../../src/styles/shell.css", import.meta.url), "utf8") as string;
    expect(appCss).toBeTruthy();
    expect(shellCss).toBeTruthy();
    const zOf = (css: string, selector: string): number => {
      const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      const m = new RegExp(`${escaped}\\s*\\{[^}]*?z-index:\\s*(\\d+)`, "s").exec(css);
      expect(m, `missing z-index for ${selector}`).toBeTruthy();
      return Number(m![1]);
    };
    const modal = zOf(appCss, ".modal-backdrop");
    const setup = zOf(shellCss, ".setup-backdrop");
    const bugReport = zOf(shellCss, ".bug-report-backdrop");
    const menu = zOf(appCss, ".context-menu");
    const selectMenu = zOf(appCss, ".cs-backdrop");
    const toast = zOf(appCss, ".toast");
    expect(modal).toBeLessThan(setup);
    expect(setup).toBeLessThan(bugReport);
    expect(bugReport).toBeLessThan(menu);
    expect(menu).toBeLessThan(selectMenu);
    expect(selectMenu).toBeLessThan(toast);
  });

  it("keeps ConnectServer hooks unconditional, portals ContextMenu with mobile attributes, and mounts BugReportModal on mobile", async () => {
    const nodeFs = "node:fs";
    const fs = await import(/* @vite-ignore */ nodeFs);
    const connectSrc = fs.readFileSync(new URL("../../../src/components/ConnectServer.tsx", import.meta.url), "utf8") as string;
    const earlyIdx = connectSrc.indexOf("if (!request || picking) return null;");
    expect(earlyIdx).toBeGreaterThan(0);
    expect(connectSrc.slice(earlyIdx)).not.toMatch(/\buse(Store|State|Effect|Ref|Memo|Callback|Terminal)\s*\(/);

    const menuSrc = fs.readFileSync(new URL("../../../src/components/ContextMenu.tsx", import.meta.url), "utf8") as string;
    expect(menuSrc).toContain("data-mobile={mobile || undefined}");
    expect(menuSrc).toContain("data-phone={mobile ? phoneChrome : undefined}");

    const appSrc = fs.readFileSync(new URL("../../../src/App.tsx", import.meta.url), "utf8") as string;
    expect((appSrc.match(/<BugReportModal\b/g) ?? []).length).toBeGreaterThanOrEqual(2);

    const mobileCss = fs.readFileSync(new URL("../../../src/styles/mobile.css", import.meta.url), "utf8") as string;
    expect(mobileCss).toContain(".m-app .font-area");
    expect(mobileCss).toContain(".m-app .icons-bar");
    expect(mobileCss).toContain(".menu-backdrop[data-mobile]");
    expect(mobileCss).not.toContain(".m-app { max-width: 100vw;");
    expect(mobileCss).toContain(".m-app { width: 100%; max-width: 100%;");

    const appCss = fs.readFileSync(new URL("../../../src/styles/app.css", import.meta.url), "utf8") as string;
    expect(appCss).toContain("--vw: calc(100vw / var(--app-zoom, 1))");
    expect(appCss).toContain("--dvh: calc(100dvh / var(--app-zoom, 1))");
    expect(appCss).toContain(".dialog-buttons, .button-row, .row-buttons");

    const settingsSrc = fs.readFileSync(new URL("../../../src/components/SettingsView.tsx", import.meta.url), "utf8") as string;
    expect(settingsSrc).toContain("{!mobile && <SaveBar />}");

    const updatesSrc = fs.readFileSync(new URL("../../../src/components/UpdatesPanel.tsx", import.meta.url), "utf8") as string;
    expect(updatesSrc).toContain("api.updateCheck");
    expect(updatesSrc).toContain("isUpdateBlockedOnNetwork");
    expect(updatesSrc).toContain("shouldWarnAboutMobileData");
    expect(updatesSrc).not.toContain("fetch(`https://api.github.com");
  });
});
