import { useEffect, useState } from "react";

/** A phone or camera on a cable. */
export const isDevicePath = (p: string) => p.slice(0, 6).toLowerCase() === "mtp://";

/** Below this charge, on battery, optional background work waits. */
export const LOW_BATTERY = 0.3;

export const isLowBattery = (b: { charging: boolean; level: number } | null | undefined) => !!b && !b.charging && b.level < LOW_BATTERY;

interface BatteryLike extends EventTarget {
  charging: boolean;
  level: number;
}

export interface BatteryStatus {
  supported: boolean;
  charging: boolean;
  level: number;
  onBattery: boolean;
}

const DEFAULT_STATUS: BatteryStatus = { supported: false, charging: true, level: 1, onBattery: false };

/** Live power status when the platform exposes a battery sensor. */
export function useBatteryStatus(): BatteryStatus {
  const [status, setStatus] = useState<BatteryStatus>(DEFAULT_STATUS);
  useEffect(() => {
    const nav = navigator as Navigator & { getBattery?: () => Promise<BatteryLike> };
    if (!nav.getBattery) return;
    let gone = false;
    let battery: BatteryLike | undefined;
    const update = () => {
      if (!battery || gone) return;
      setStatus({
        supported: true,
        charging: battery.charging,
        level: battery.level,
        onBattery: !battery.charging,
      });
    };
    nav
      .getBattery()
      .then((b) => {
        if (gone) return;
        battery = b;
        update();
        b.addEventListener("chargingchange", update);
        b.addEventListener("levelchange", update);
      })
      .catch(() => {});
    return () => {
      gone = true;
      battery?.removeEventListener("chargingchange", update);
      battery?.removeEventListener("levelchange", update);
    };
  }, []);
  return status;
}

/** True while this computer is on low battery. Always false where the system does not say. */
export function useThriftyBattery(enabled: boolean): boolean {
  const [low, setLow] = useState(false);
  useEffect(() => {
    if (!enabled) return setLow(false);
    const nav = navigator as Navigator & { getBattery?: () => Promise<BatteryLike> };
    if (!nav.getBattery) return;
    let gone = false;
    let battery: BatteryLike | undefined;
    const update = () => battery && !gone && setLow(isLowBattery(battery));
    nav
      .getBattery()
      .then((b) => {
        if (gone) return;
        battery = b;
        update();
        b.addEventListener("chargingchange", update);
        b.addEventListener("levelchange", update);
      })
      .catch(() => {});
    return () => {
      gone = true;
      battery?.removeEventListener("chargingchange", update);
      battery?.removeEventListener("levelchange", update);
    };
  }, [enabled]);
  return low;
}

const HIGH_DRAIN_PRESETS = new Set(["performance", "power", "excelling", "exceptional", "godlike"]);

/** Human-readable warning when selecting or running a high-drain performance preset on battery. */
export function batteryWarningForPreset(presetId: string | undefined, onBattery: boolean): string | null {
  if (!onBattery || !presetId || !HIGH_DRAIN_PRESETS.has(presetId)) return null;
  if (presetId === "godlike" || presetId === "exceptional") {
    return "Running on battery: this preset lifts CPU, GPU VSync, and background indexing caps and can drain battery rapidly while unplugged.";
  }
  return "Running on battery: high-performance presets keep aggressive indexing, prefetching, and caching active, increasing battery drain.";
}

/** Whether to show a setting's battery notice right now. */
export function shouldShowBatteryWarning(onBattery: boolean, warnAlways: boolean | undefined, active = false): boolean {
  if (onBattery) return true;
  return !!warnAlways && active;
}
