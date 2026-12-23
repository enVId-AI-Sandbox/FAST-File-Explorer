import { afterEach, describe, expect, it } from "vitest";
import type { Device, Drive } from "../../../src/api";
import {
  attributeDeviceError,
  clearRememberedDevices,
  didPathReconnect,
  disconnectedDeviceForPath,
  isDriveOnline,
  markPathLive,
  rememberDevicesAndDrives,
  summarizeDisconnectedPaths,
  unmarkPathLive,
} from "../../../src/util/deviceConnection";

const phone = (overrides: Partial<Device> = {}): Device => ({
  id: "3f9a000011112222",
  name: "Pixel 8",
  maker: "Google",
  kind: "phone",
  path: "mtp://3f9a000011112222/",
  connectable: false,
  open: null,
  note: "",
  ...overrides,
});

const drive = (overrides: Partial<Drive> = {}): Drive => ({
  name: "Local Disk",
  mount: "C:\\",
  fs: "NTFS",
  total: 1000,
  available: 500,
  media: "ssd",
  removable: false,
  readOnly: false,
  online: true,
  ...overrides,
});

describe("deviceConnection", () => {
  afterEach(() => {
    clearRememberedDevices();
  });

  it("identifies connected vs disconnected mtp:// paths and remembers names after unplugging", () => {
    const connected = [phone()];
    rememberDevicesAndDrives(connected, [drive()], "windows");

    expect(
      disconnectedDeviceForPath("mtp://3f9a000011112222/Internal storage/DCIM", {
        devices: connected,
        drives: [drive()],
        os: "windows",
        devicesLoaded: true,
        drivesLoaded: true,
      }),
    ).toBeNull();

    const whenGone = disconnectedDeviceForPath("mtp://3f9a000011112222/Internal storage/DCIM", {
      devices: [],
      drives: [drive()],
      os: "windows",
      devicesLoaded: true,
      drivesLoaded: true,
    });
    expect(whenGone).toEqual({
      name: "Pixel 8",
      root: "mtp://3f9a000011112222/",
      kind: "mobile",
      reason: "disconnected",
    });
  });

  it("handles USB devices that are detected but not connected/mounted (path === null)", () => {
    const lockedPhone = phone({ path: null });
    const dis = disconnectedDeviceForPath("mtp://3f9a000011112222/Internal storage", {
      devices: [lockedPhone],
      drives: [],
      devicesLoaded: true,
      drivesLoaded: true,
    });
    expect(dis).toEqual({
      name: "Pixel 8",
      root: "mtp://3f9a000011112222/",
      kind: "mobile",
      reason: "not connected",
    });
  });

  it("detects offline removable drives and missing Windows drive letters", () => {
    const c = drive();
    const offlineUsb = drive({ name: "My USB", mount: "E:\\", media: "removable", removable: true, online: false, total: 0, available: 0 });
    rememberDevicesAndDrives([], [c, drive({ name: "External SSD", mount: "F:\\", media: "removable", removable: true, online: true })], "windows");

    const onOffline = disconnectedDeviceForPath("e:\\Photos\\trip.jpg", {
      devices: [],
      drives: [c, offlineUsb],
      os: "windows",
      devicesLoaded: true,
      drivesLoaded: true,
    });
    expect(onOffline).toEqual({
      name: "My USB (E:)",
      root: "E:\\",
      kind: "drive",
      reason: "no media",
    });

    const onUnplugged = disconnectedDeviceForPath("F:\\Backups", {
      devices: [],
      drives: [c],
      os: "windows",
      devicesLoaded: true,
      drivesLoaded: true,
    });
    expect(onUnplugged).toEqual({
      name: "External SSD (F:)",
      root: "F:\\",
      kind: "drive",
      reason: "disconnected",
    });
  });

  it("attributes errors to disconnected devices and produces copy-warning summaries", () => {
    rememberDevicesAndDrives([phone()], [drive()], "windows");
    const snap = { devices: [], drives: [drive()], os: "windows", devicesLoaded: true, drivesLoaded: true };

    const errMsg = attributeDeviceError("The system cannot find the path specified. (os error 3)", ["mtp://3f9a000011112222/Internal storage/DCIM"], snap, "copy files");
    expect(errMsg).toContain("Pixel 8 is disconnected");
    expect(errMsg).toContain("Files and folders will not copy until it is reconnected");

    const summary = summarizeDisconnectedPaths(
      ["C:\\Users\\me", "mtp://3f9a000011112222/Internal storage/DCIM", "mtp://3f9a000011112222/Internal storage/Downloads"],
      snap,
    );
    expect(summary?.devices).toHaveLength(1);
    expect(summary?.banner).toContain("Pixel 8 is disconnected");
    expect(summary?.banner).toContain("Files and folders will not copy until it is reconnected.");
  });

  it("detects when a previously disconnected path reconnects", () => {
    const before = { devices: [], drives: [drive()], os: "windows", devicesLoaded: true, drivesLoaded: true };
    const after = { devices: [phone()], drives: [drive()], os: "windows", devicesLoaded: true, drivesLoaded: true };
    expect(didPathReconnect("mtp://3f9a000011112222/Internal storage/DCIM/Camera", before, after)).toBe(true);
    expect(didPathReconnect("mtp://3f9a000011112222/Internal storage/DCIM/Camera", after, after)).toBe(false);
  });

  it("treats the media share and live-loaded network shares as online even when backend reports offline", () => {
    const mediaShare = drive({
      name: "media (\\\\192.168.100.1) (U:)",
      mount: "U:\\",
      fs: "network",
      media: "network",
      remote: "\\\\192.168.100.1\\media",
      online: false,
    });
    const otherShare = drive({
      name: "work (\\\\192.168.100.1) (W:)",
      mount: "W:\\",
      fs: "network",
      media: "network",
      remote: "\\\\192.168.100.1\\work",
      online: false,
    });
    const snap = { devices: [], drives: [mediaShare, otherShare], os: "windows", devicesLoaded: true, drivesLoaded: true };

    expect(isDriveOnline(mediaShare, "windows")).toBe(true);
    expect(disconnectedDeviceForPath("U:\\Erick Tran", snap)).toBeNull();

    // Non-media offline shares stay offline until a listing succeeds, then stay live unless a disconnect error occurs.
    expect(isDriveOnline(otherShare, "windows")).toBe(false);
    expect(disconnectedDeviceForPath("W:\\richard", snap)?.reason).toBe("offline");

    markPathLive("W:\\richard", snap.drives, "windows");
    expect(isDriveOnline(otherShare, "windows")).toBe(true);
    expect(disconnectedDeviceForPath("W:\\richard", snap)).toBeNull();

    unmarkPathLive("U:\\Erick Tran", snap.drives, "windows");
    expect(isDriveOnline(mediaShare, "windows")).toBe(false);
  });
});
