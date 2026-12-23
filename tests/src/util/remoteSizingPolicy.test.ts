import { describe, expect, it } from "vitest";
import type { ConnectionState, Drive, Settings } from "../../../src/api";
import { MOBILE_PERF_PRESETS, PERF_PRESETS } from "../../../src/settings/presets";
import { setSetting } from "../../../src/settings/schema";
import { makeTestSettings } from "../../helpers/uiTestHarness";
import {
  canAutoCalculateRemoteFolderSizes,
  isLowerPerformancePreset,
  isServerNetworkOrMobilePath,
  shouldAutoMeasurePath,
} from "../../../src/util/remoteSizingPolicy";

const wifiClean: ConnectionState = { link: "wireless", kind: "wifi", onWifi: true, onMobileData: false, metered: false, hotspot: false };
const wifiMetered: ConnectionState = { link: "wireless", kind: "wifi", onWifi: true, onMobileData: false, metered: true, hotspot: false };
const wifiHotspot: ConnectionState = { link: "wireless", kind: "wifi", onWifi: true, onMobileData: false, metered: false, hotspot: true };
const cellular: ConnectionState = { link: "wireless", kind: "cellular", onWifi: false, onMobileData: true, metered: true, hotspot: false };

const drives: Drive[] = [
  { name: "Local Disk", mount: "C:\\", fs: "NTFS", total: 1e12, available: 5e11, media: "ssd", removable: false, readOnly: false, online: true },
  { name: "NAS Share", mount: "Z:\\", fs: "SMB", total: 4e12, available: 2e12, media: "network", removable: false, readOnly: false, online: true },
];

function withPreset(id: string, mobile = false): Settings {
  const pool = mobile ? MOBILE_PERF_PRESETS : PERF_PRESETS;
  const preset = pool.find((p) => p.id === id);
  if (!preset) throw new Error(`Missing preset ${id}`);
  const s = makeTestSettings();
  for (const [k, v] of Object.entries(preset.patch)) {
    setSetting(s, k, v);
  }
  return s;
}

describe("remote, network share & mobile auto folder sizing policy", () => {
  it("disables remote/network/mobile auto sizing on lower presets and enables it on mid/high presets", () => {
    for (const id of ["barebones", "feather", "reduced", "acceptable"]) {
      const s = withPreset(id);
      expect(isLowerPerformancePreset(s)).toBe(true);
      expect(canAutoCalculateRemoteFolderSizes(s, wifiClean)).toBe(false);
    }
    for (const id of ["average", "satisfactory", "decent", "performance", "power", "excelling", "exceptional", "godlike"]) {
      const s = withPreset(id);
      expect(isLowerPerformancePreset(s)).toBe(false);
      expect(canAutoCalculateRemoteFolderSizes(s, wifiClean)).toBe(true);
    }
    for (const id of ["m-essential", "m-light", "m-balanced", "m-smooth"]) {
      const s = withPreset(id, true);
      expect(isLowerPerformancePreset(s)).toBe(true);
      expect(canAutoCalculateRemoteFolderSizes(s, wifiClean)).toBe(false);
    }
    for (const id of ["m-fast", "m-max"]) {
      const s = withPreset(id, true);
      expect(isLowerPerformancePreset(s)).toBe(false);
      expect(canAutoCalculateRemoteFolderSizes(s, wifiClean)).toBe(true);
    }
  });

  it("blocks auto sizing on metered Wi-Fi, cellular mobile data, mobile hotspots, or when switched off", () => {
    const high = withPreset("performance");
    expect(canAutoCalculateRemoteFolderSizes(high, wifiClean)).toBe(true);
    expect(canAutoCalculateRemoteFolderSizes(high, wifiMetered)).toBe(false);
    expect(canAutoCalculateRemoteFolderSizes(high, wifiHotspot)).toBe(false);
    expect(canAutoCalculateRemoteFolderSizes(high, cellular)).toBe(false);

    const toggledOff: Settings = {
      ...high,
      advanced: { ...high.advanced, "files.remoteFolderSizes": false },
    };
    expect(canAutoCalculateRemoteFolderSizes(toggledOff, wifiClean)).toBe(false);

    const mainOff: Settings = {
      ...high,
      advanced: { ...high.advanced, "files.folderSizes": false },
    };
    expect(canAutoCalculateRemoteFolderSizes(mainOff, wifiClean)).toBe(false);
  });

  it("classifies servers, SMB network shares, mapped network drives, and MTP mobile devices cleanly", () => {
    const high = withPreset("average");
    expect(isServerNetworkOrMobilePath("sftp://host/var/www", drives)).toBe(true);
    expect(isServerNetworkOrMobilePath("ftp://files.local/pub", drives)).toBe(true);
    expect(isServerNetworkOrMobilePath("dav://cloud.local/work", drives)).toBe(true);
    expect(isServerNetworkOrMobilePath("mtp://Pixel 9/Internal shared storage/DCIM", drives)).toBe(true);
    expect(isServerNetworkOrMobilePath("\\\\nas\\media", drives)).toBe(true);
    expect(isServerNetworkOrMobilePath("Z:\\Projects", drives)).toBe(true);
    expect(isServerNetworkOrMobilePath("C:\\Users\\test", drives)).toBe(false);

    // Local SSD continues measuring even on metered Wi-Fi; network/server/mobile pause on metered Wi-Fi & hotspot.
    expect(shouldAutoMeasurePath("C:\\Users\\test", drives, high, wifiMetered)).toBe(true);
    expect(shouldAutoMeasurePath("Z:\\Projects", drives, high, wifiClean)).toBe(true);
    expect(shouldAutoMeasurePath("Z:\\Projects", drives, high, wifiMetered)).toBe(false);
    expect(shouldAutoMeasurePath("sftp://host/var/www", drives, high, wifiClean)).toBe(true);
    expect(shouldAutoMeasurePath("sftp://host/var/www", drives, high, wifiHotspot)).toBe(false);
    expect(shouldAutoMeasurePath("mtp://Pixel 9/DCIM", drives, high, wifiClean)).toBe(true);
    expect(shouldAutoMeasurePath("mtp://Pixel 9/DCIM", drives, high, wifiMetered)).toBe(false);
  });
});
