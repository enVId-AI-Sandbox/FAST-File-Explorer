// Which arrangement of the window is in use. Every style shows the same parts
// (tabs, address bar, commands, navigation pane, details, status bar); this
// decides how they are arranged and trimmed, like the file manager of that system.

import { adv } from "../settings/advanced";
import { useStore } from "../store";

export type Chrome =
  | "windows"
  | "windows10"
  | "win7"
  | "winxp"
  | "win95"
  | "mac-glass"
  | "macos"
  | "mac-classic"
  | "linux"
  | "kde"
  | "xfce"
  | "simplified";

/** The phone arrangements, each like the file manager that comes with that maker's phones. */
export type PhoneChrome = "google" | "samsung" | "apple";

const ALL_CHROMES = new Set<Chrome>([
  "windows",
  "windows10",
  "win7",
  "winxp",
  "win95",
  "mac-glass",
  "macos",
  "mac-classic",
  "linux",
  "kde",
  "xfce",
  "simplified",
]);

/** The computer arrangement to use. A phone look saved in the settings shows as the nearest computer one. */
export const asChrome = (v: unknown): Chrome => {
  if (typeof v === "string" && ALL_CHROMES.has(v as Chrome)) return v as Chrome;
  if (v === "apple") return "macos";
  return "windows";
};

/** True for Windows desktop chromes (Windows 11, 10, 7, XP, 95). */
export const isWindowsChrome = (c: Chrome): boolean => c === "windows" || c === "windows10" || c === "win7" || c === "winxp" || c === "win95";

/** The phone arrangement to use. A computer look saved in the settings shows as the nearest phone one. */
export const asPhoneChrome = (v: unknown): PhoneChrome =>
  v === "samsung" ? "samsung" : v === "apple" || v === "macos" || v === "mac-glass" || v === "mac-classic" ? "apple" : "google";

export function usePhoneChrome(): PhoneChrome {
  return useStore((s) => asPhoneChrome(s.settings ? adv<string>(s.settings, "ui.chrome") : "google"));
}

export function useChrome(): Chrome {
  return useStore((s) => asChrome(s.settings ? adv<string>(s.settings, "ui.chrome") : "windows"));
}

const MAC_SIDE: Record<string, string> = { Navigation: "", Pinned: "Favorites", Drives: "Locations", Servers: "Shared" };
const LINUX_SIDE: Record<string, string> = { Navigation: "", Pinned: "Starred", Drives: "Devices", Servers: "Network" };
const KDE_SIDE: Record<string, string> = { Navigation: "", Pinned: "Places", Drives: "Devices", Servers: "Remote" };

/** What each system calls the navigation pane's sections. */
export const SIDE_NAMES: Record<Chrome, Record<string, string>> = {
  windows: {},
  windows10: {},
  win7: { Pinned: "Favorites", Drives: "Computer", Servers: "Network" },
  winxp: { Pinned: "File and Folder Tasks" },
  win95: {},
  "mac-glass": MAC_SIDE,
  macos: MAC_SIDE,
  "mac-classic": MAC_SIDE,
  linux: LINUX_SIDE,
  kde: KDE_SIDE,
  xfce: LINUX_SIDE,
  simplified: { Pinned: "Folders", Drives: "Drives" },
};
