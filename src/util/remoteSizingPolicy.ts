// Policy governing automatic folder-size and content-distribution calculation
// on remote servers, network shares, and connected mobile devices.

import type { ConnectionState, Drive, Settings } from "../api";
import { adv } from "../settings/advanced";
import { isMeteredOrHotspot } from "./network";
import { dirKey, isArchiveLoc, isRemote } from "./path";

/**
 * True when active performance settings match a low-resource / battery-saving tier
 * (e.g. Barebones, Feather, Reduced, Acceptable on desktop; Essential–Smooth on mobile).
 */
export function isLowerPerformancePreset(settings: Settings | null | undefined): boolean {
  if (!settings) return true;
  const p = settings.performance;
  if (!p.metadataCaching) return true;
  if (!p.predictivePrefetch) {
    const lowMem = p.maxCacheMb > 0 && p.maxCacheMb <= 128;
    const lowThreads = p.maxThreads > 0 && p.maxThreads <= 2;
    if (lowMem || lowThreads) return true;
  }
  return false;
}

/** Match the longest mounted drive volume prefix containing `target`. */
export function matchDriveVolume(target: string, drives: Drive[]): Drive | null {
  const tk = dirKey(target);
  let best: Drive | null = null;
  let bestLen = -1;
  for (const d of drives) {
    const dk = dirKey(d.mount);
    if (!dk) continue;
    if ((tk === dk || tk.startsWith(dk.endsWith("/") ? dk : `${dk}/`)) && dk.length > bestLen) {
      best = d;
      bestLen = dk.length;
    }
  }
  return best;
}

/** True when `target` is a remote server (`sftp://`, `ftp://`, `dav://`), mobile device (`mtp://`), or network share. */
export function isServerNetworkOrMobilePath(
  target: string | null | undefined,
  drives: Drive[],
  knownMedia?: string | null,
): boolean {
  if (!target) return false;
  if (isArchiveLoc(target)) return false;
  if (isRemote(target)) return true;
  if (target.startsWith("\\\\") || target.startsWith("//")) return true;
  if (knownMedia === "network") return true;
  return matchDriveVolume(target, drives)?.media === "network";
}

/**
 * Automatic folder size and content distribution calculation is enabled on servers,
 * network shares, and mobile devices unless:
 *  1. "Show folder sizes" or "Calculate folder sizes... on servers, network shares, and mobile devices" is off,
 *  2. the user is on a lower performance preset, or
 *  3. the connection is metered Wi-Fi, cellular mobile data, or a mobile hotspot.
 */
export function canAutoCalculateRemoteFolderSizes(
  settings: Settings | null | undefined,
  conn: ConnectionState | null | undefined,
): boolean {
  if (!settings) return false;
  if (!adv<boolean>(settings, "files.folderSizes")) return false;
  if (!adv<boolean>(settings, "files.remoteFolderSizes")) return false;
  if (isLowerPerformancePreset(settings)) return false;
  if (isMeteredOrHotspot(conn)) return false;
  return true;
}

/** Effective auto-sizing check for a specific folder or selection path. */
export function shouldAutoMeasurePath(
  target: string | null | undefined,
  drives: Drive[],
  settings: Settings | null | undefined,
  conn: ConnectionState | null | undefined,
  knownMedia?: string | null,
): boolean {
  if (!target || !settings || isArchiveLoc(target)) return false;
  if (!adv<boolean>(settings, "files.folderSizes")) return false;
  if (isServerNetworkOrMobilePath(target, drives, knownMedia)) {
    return canAutoCalculateRemoteFolderSizes(settings, conn);
  }
  return true;
}
