import { describe, expect, it } from "vitest";
import { classifyClientSignals, pickBestPlatformAsset, pickStrictPlatformAsset } from "../../../../website/src/lib/deviceDetect";
import {
  classifyAsset,
  missingDesktopTargets,
  resolvePlatformReleaseFallback,
  type NormalizedRelease,
  type ReleaseAsset,
} from "../../../../website/src/lib/releases-shared";

function makeAsset(name: string, id = 1): ReleaseAsset {
  const c = classifyAsset(name);
  return {
    id,
    name,
    size: 10_000_000,
    sizeFormatted: "10.0 MB",
    downloadCount: 0,
    contentType: "application/octet-stream",
    sha256: null,
    browserDownloadUrl: `https://example.com/${name}`,
    directDownloadPath: `/api/download/${name}`,
    ...c,
  };
}

describe("macOS Apple Silicon vs Intel detection", () => {
  it("detects Apple Silicon via Chromium Client Hints", () => {
    const res = classifyClientSignals({
      userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36",
      platform: "macOS",
      architectureHint: "arm",
    });
    expect(res).toEqual({ platform: "macos", arch: "arm64", macArchConfidence: "detected" });
  });

  it("detects Intel Mac via Chromium Client Hints", () => {
    const res = classifyClientSignals({
      userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36",
      platform: "macOS",
      architectureHint: "x86",
    });
    expect(res).toEqual({ platform: "macos", arch: "x64", macArchConfidence: "detected" });
  });

  it("detects Apple Silicon via WebGL renderer in Firefox/Chrome", () => {
    const res = classifyClientSignals({
      userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:133.0) Gecko/20100101 Firefox/133.0",
      platform: "MacIntel",
      webglRenderer: "ANGLE (Apple, ANGLE Metal Renderer: Apple M3 Pro, Unspecified Version)",
    });
    expect(res).toEqual({ platform: "macos", arch: "arm64", macArchConfidence: "detected" });
  });

  it("detects Intel Mac via Intel/AMD GPU renderer in WebGL", () => {
    const res = classifyClientSignals({
      userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:133.0) Gecko/20100101 Firefox/133.0",
      platform: "MacIntel",
      webglRenderer: "AMD Radeon Pro 5500M OpenGL Engine",
    });
    expect(res).toEqual({ platform: "macos", arch: "x64", macArchConfidence: "detected" });
  });

  it("infers Apple Silicon with low confidence when Safari masks WebGL renderer to Apple GPU", () => {
    const res = classifyClientSignals({
      userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15",
      platform: "MacIntel",
      webglRenderer: "Apple GPU",
    });
    expect(res).toEqual({ platform: "macos", arch: "arm64", macArchConfidence: "inferred" });
  });
});

describe("macOS DMG asset classification and selection", () => {
  it("classifies Apple Silicon, Intel, and legacy Universal DMGs cleanly", () => {
    expect(classifyAsset("FAST.File.Explorer_42.3.0_aarch64.dmg")).toMatchObject({
      platform: "macos",
      arch: "arm64",
      packageType: "Apple Silicon (.dmg)",
      isPrimaryForPlatform: true,
    });
    expect(classifyAsset("FAST.File.Explorer_42.3.0_x64.dmg")).toMatchObject({
      platform: "macos",
      arch: "x64",
      packageType: "Intel Mac (.dmg)",
      isPrimaryForPlatform: false,
    });
    expect(classifyAsset("FAST.File.Explorer_42.2.0_universal.dmg")).toMatchObject({
      platform: "macos",
      arch: "universal",
      packageType: "Universal DMG (.dmg)",
      isPrimaryForPlatform: true,
    });
  });

  it("picks the matching macOS DMG and falls back to universal DMG for older releases", () => {
    const splitAssets = [
      makeAsset("FAST.File.Explorer_42.3.0_aarch64.dmg", 1),
      makeAsset("FAST.File.Explorer_42.3.0_x64.dmg", 2),
    ];
    expect(pickBestPlatformAsset(splitAssets, "macos", "arm64")?.name).toBe(
      "FAST.File.Explorer_42.3.0_aarch64.dmg"
    );
    expect(pickBestPlatformAsset(splitAssets, "macos", "x64")?.name).toBe(
      "FAST.File.Explorer_42.3.0_x64.dmg"
    );

    const legacyAssets = [makeAsset("FAST.File.Explorer_42.2.0_universal.dmg", 3)];
    expect(pickBestPlatformAsset(legacyAssets, "macos", "x64")?.name).toBe(
      "FAST.File.Explorer_42.2.0_universal.dmg"
    );
  });
});

function makeRelease(id: number, tagName: string, assetNames: string[]): NormalizedRelease {
  return {
    id,
    tagName,
    version: tagName.replace(/^v/, ""),
    name: `FAST File Explorer ${tagName}`,
    publishedAt: "2026-12-07T00:00:00Z",
    publishedRelative: "1h ago",
    prerelease: false,
    body: "",
    htmlUrl: `https://example.com/releases/${tagName}`,
    assets: assetNames.map((n, idx) => makeAsset(n, id * 100 + idx)),
    totalDownloads: 0,
  };
}

describe("partial CI release fallback & missing build indicators", () => {
  it("falls back to the next previously available release when a platform failed on latest", () => {
    const rNew = makeRelease(2, "v44.5", [
      "FAST.File.Explorer_44.5.0_amd64.AppImage",
      "FAST.File.Explorer_44.5.0_aarch64.dmg",
    ]);
    const rPrev = makeRelease(1, "v44.4", [
      "FAST.File.Explorer_44.4.0_x64-setup.exe",
      "FAST.File.Explorer_44.4.0_aarch64.dmg",
      "FAST.File.Explorer_44.4.0_x64.dmg",
      "FAST.File.Explorer_44.4.0_amd64.AppImage",
    ]);
    const releases = [rNew, rPrev];

    expect(pickStrictPlatformAsset(rNew.assets, "windows", "x64")).toBeNull();

    const winRes = resolvePlatformReleaseFallback(releases, rNew, "windows", "x64");
    expect(winRes.isFallback).toBe(true);
    expect(winRes.isLatest).toBe(false);
    expect(winRes.release?.tagName).toBe("v44.4");
    expect(winRes.assets.map((a) => a.name)).toEqual(["FAST.File.Explorer_44.4.0_x64-setup.exe"]);

    const macIntelRes = resolvePlatformReleaseFallback(releases, rNew, "macos", "x64");
    expect(macIntelRes.isFallback).toBe(true);
    expect(macIntelRes.release?.tagName).toBe("v44.4");

    const macArmRes = resolvePlatformReleaseFallback(releases, rNew, "macos", "arm64");
    expect(macArmRes.isFallback).toBe(false);
    expect(macArmRes.isLatest).toBe(true);
    expect(macArmRes.release?.tagName).toBe("v44.5");

    expect(missingDesktopTargets(rNew)).toEqual(["Windows x64", "macOS Intel"]);
    expect(missingDesktopTargets(rPrev)).toEqual([]);
  });
});
