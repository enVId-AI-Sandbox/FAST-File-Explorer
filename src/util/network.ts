// Thumbnails of files on network shares: always, never, or only while on a cable.

import type { ConnectionKind, ConnectionState } from "../api";
import { adv } from "../settings/advanced";

export type Link = "wired" | "wireless" | "unknown";

/** Whether thumbnails of network shares are wanted now. */
export function networkThumbs(settings: Parameters<typeof adv>[0], link: Link): boolean {
  // Older versions saved a yes/no here.
  const saved = settings?.advanced?.["thumbs.networkDrives"];
  const mode = saved === true ? "on" : saved === false ? "auto" : adv<string>(settings, "thumbs.networkDrives");
  return mode === "on" || (mode === "auto" && link === "wired");
}

interface NetworkInformationLike {
  type?: string;
  saveData?: boolean;
  addEventListener?: (type: string, listener: () => void) => void;
  removeEventListener?: (type: string, listener: () => void) => void;
}

/** Return true when the connection is cellular, metered Wi-Fi, or a mobile hotspot/tethered AP. */
export function isMeteredOrHotspot(conn: ConnectionState | null | undefined): boolean {
  return !!conn && (conn.onMobileData || conn.kind === "cellular" || conn.metered === true || conn.hotspot === true);
}

/** Read browser NetworkInformation transport when WebView exposes `cellular`, `wifi`, `ethernet`, or `saveData`. */
export function navigatorConnectionHints(nav?: { connection?: NetworkInformationLike } | null): {
  kind: ConnectionKind | null;
  metered: boolean;
  hotspot: boolean;
} {
  const conn = nav?.connection ?? (typeof navigator !== "undefined" ? (navigator as unknown as { connection?: NetworkInformationLike }).connection : undefined);
  if (!conn) return { kind: null, metered: false, hotspot: false };
  const raw = (conn.type ?? "").toLowerCase();
  const saveData = conn.saveData === true;
  if (raw === "cellular" || raw === "wimax" || raw === "bluetooth") {
    return { kind: "cellular", metered: true, hotspot: raw === "bluetooth" };
  }
  if (raw === "wifi") return { kind: "wifi", metered: saveData, hotspot: false };
  if (raw === "ethernet") return { kind: "wired", metered: saveData, hotspot: false };
  if (saveData) return { kind: "cellular", metered: true, hotspot: false };
  return { kind: null, metered: false, hotspot: false };
}

/** Read browser NetworkInformation transport when WebView exposes `cellular`, `wifi`, or `ethernet`. */
export function navigatorConnectionKind(nav?: { connection?: NetworkInformationLike } | null): ConnectionKind | null {
  return navigatorConnectionHints(nav).kind;
}

/** Merge OS-detected transport state with a WebView NetworkInformation hint. */
export function mergeConnectionState(native: ConnectionState, hint: ConnectionKind | null): ConnectionState {
  if (!hint) return native;
  if (native.kind === "unknown" || hint === "cellular") {
    const link: Link = hint === "wired" ? "wired" : hint === "wifi" || hint === "cellular" ? "wireless" : "unknown";
    return {
      link,
      kind: hint,
      onWifi: hint === "wifi",
      onMobileData: hint === "cellular",
    };
  }
  return native;
}

/** True when connected via a wired Ethernet cable or tethered link (USB/cable). */
export function isWiredOrTetheredConnection(conn: ConnectionState | null | undefined): boolean {
  return !!conn && (conn.kind === "wired" || conn.link === "wired");
}

/** Block update checks and downloads on mobile data unless explicitly allowed (default false). */
export function isUpdateBlockedOnNetwork(conn: ConnectionState | null | undefined, allowMobileData: boolean): boolean {
  if (isWiredOrTetheredConnection(conn)) return false;
  return !!conn?.onMobileData && !allowMobileData;
}

/** Show mobile data warning on the Updates page when on non-Wi-Fi wireless/cellular connections (never on wired/tethered links). */
export function shouldWarnAboutMobileData(conn: ConnectionState | null | undefined): boolean {
  if (!conn || conn.onWifi || isWiredOrTetheredConnection(conn)) return false;
  return conn.onMobileData || conn.kind === "unknown";
}
