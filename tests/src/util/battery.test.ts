import { describe, expect, it } from "vitest";
import { batteryWarningForPreset, isDevicePath, isLowBattery, shouldShowBatteryWarning } from "../../../src/util/battery";

describe("device thumbnails & battery warnings", () => {
  it("knows device paths", () => {
    expect(isDevicePath("mtp://abc/DCIM")).toBe(true);
    expect(isDevicePath("MTP://abc/")).toBe(true);
    expect(isDevicePath("sftp://h/x")).toBe(false);
  });
  it("pauses on battery below 30%", () => {
    expect(isLowBattery({ charging: false, level: 0.1 })).toBe(true);
    expect(isLowBattery({ charging: false, level: 0.25 })).toBe(true);
    expect(isLowBattery({ charging: true, level: 0.1 })).toBe(false);
    expect(isLowBattery({ charging: false, level: 0.5 })).toBe(false);
    expect(isLowBattery(null)).toBe(false);
  });
  it("warns about high-drain presets only when running on battery", () => {
    expect(batteryWarningForPreset("godlike", true)).toMatch(/battery/i);
    expect(batteryWarningForPreset("performance", true)).toMatch(/battery/i);
    expect(batteryWarningForPreset("godlike", false)).toBeNull();
    expect(batteryWarningForPreset("average", true)).toBeNull();
  });
  it("evaluates setting battery warning visibility", () => {
    expect(shouldShowBatteryWarning(true, false, false)).toBe(true);
    expect(shouldShowBatteryWarning(false, true, true)).toBe(true);
    expect(shouldShowBatteryWarning(false, true, false)).toBe(false);
  });
});
