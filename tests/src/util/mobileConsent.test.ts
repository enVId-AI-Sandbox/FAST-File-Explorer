import { describe, expect, it } from "vitest";
import type { Settings } from "../../../src/api";
import {
  grantMobileConsent,
  isMobileConsented,
  isMobilePath,
  mobileDeviceRoot,
  revokeMobileConsent,
} from "../../../src/util/mobileConsent";

const blank = (): Settings => ({ advanced: {} } as unknown as Settings);

describe("mobile device caching consent", () => {
  it("extracts mtp device roots accurately", () => {
    expect(isMobilePath("mtp://Pixel 9/Internal shared storage/DCIM")).toBe(true);
    expect(isMobilePath("C:\\Users\\test")).toBe(false);
    expect(mobileDeviceRoot("mtp://Pixel 9/Internal shared storage/DCIM")).toBe("mtp://Pixel 9");
    expect(mobileDeviceRoot("mtp://")).toBeNull();
  });

  it("grants and revokes consent per device", () => {
    const s = blank();
    expect(isMobileConsented(s, "mtp://Pixel 9/DCIM")).toBe(false);
    grantMobileConsent(s, "mtp://Pixel 9/DCIM", true);
    expect(isMobileConsented(s, "mtp://Pixel 9/Downloads")).toBe(true);
    expect(isMobileConsented(s, "mtp://Galaxy S25/DCIM")).toBe(false);
    expect(s.advanced["cache.mobileDevices"]).toBe(true);

    revokeMobileConsent(s, "mtp://Pixel 9");
    expect(isMobileConsented(s, "mtp://Pixel 9/DCIM")).toBe(false);
  });
});
