// Wording for the action notices ("Copied 3 items").

import { baseName } from "./path";

export type NoticeKind = "copy" | "cut" | "move" | "delete" | "rename" | "create" | "undo" | "info" | "error";

export interface Notice {
  id: number;
  kind: NoticeKind;
  title: string;
  detail?: string;
  at: number;
  /** What the expanded view lists, as label and value (the same layout a transfer's card uses). */
  facts?: [string, string][];
  /** Names of the items concerned, shown in the expanded view (the first few). */
  names?: string[];
  /** Buttons under the text (for a notice the person may want to act on). */
  actions?: { label: string; run: () => void }[];
  /** Still showing as a pop-up. */
  popup: boolean;
}

/** "report.pdf" for one item (quoted), "3 items" for several. */
export function describeItems(paths: string[]): string {
  return paths.length === 1 ? `"${baseName(paths[0])}"` : `${paths.length} items`;
}

const VERB: Record<"copy" | "move", [string, string]> = { copy: ["Copied", "copy"], move: ["Moved", "move"] };

export function transferNotice(op: "copy" | "move", sources: string[], destDir: string): { title: string; detail: string } {
  return { title: `${VERB[op][0]} ${describeItems(sources)}`, detail: `to ${baseName(destDir) || destDir}` };
}

/** What an expanded notice can say about a set of items; `extra` adds action-specific rows. */
export function itemFacts(action: string, paths: string[], extra: [string, string][] = []): { facts: [string, string][]; names: string[] } {
  const places = [...new Set(paths.map((p) => p.replace(/[\\/][^\\/]*$/, "") || p))];
  const facts: [string, string][] = [["Action", action], ["Items", String(paths.length)]];
  if (places.length === 1) facts.push(["Location", places[0]]);
  else if (places.length > 1) facts.push(["Locations", `${places.length} folders`]);
  facts.push(...extra);
  return { facts, names: paths.map((p) => baseName(p)) };
}

/** Clamps notification display duration to a safe [1, 30]s range (default 3s). */
export function clampNoticeSeconds(seconds: unknown): number {
  const n = typeof seconds === "number" ? seconds : Number(seconds);
  if (!Number.isFinite(n)) return 3;
  return Math.max(1, Math.min(30, Math.round(n)));
}

/** Computes notice pop-up display timeout in milliseconds. */
export function noticeTimeoutMs(settingSeconds: unknown, overrideSeconds?: number): number {
  return clampNoticeSeconds(overrideSeconds ?? settingSeconds) * 1000;
}

/** Computes toast display timeout in milliseconds, giving errors slightly more room to click. */
export function toastTimeoutMs(settingSeconds: unknown, isError: boolean): number {
  const baseMs = clampNoticeSeconds(settingSeconds) * 1000;
  return isError ? Math.min(Math.max(Math.round(baseMs * 1.5), 4000), 15000) : baseMs;
}

/**
 * Caps active floating pop-ups to `maxPopups`, demoting older pop-ups to the
 * history list (`popup: false`) and returning their IDs so timers can be cleared.
 */
export function capPopupNotices(
  notices: Notice[],
  maxPopups: number,
): { notices: Notice[]; demotedIds: number[] } {
  const limit = Math.max(1, Math.round(Number.isFinite(maxPopups) ? maxPopups : 2));
  let seen = 0;
  const demotedIds: number[] = [];
  const next = new Array<Notice>(notices.length);
  for (let i = notices.length - 1; i >= 0; i--) {
    const n = notices[i];
    if (n.popup) {
      if (seen < limit) {
        seen++;
        next[i] = n;
      } else {
        demotedIds.push(n.id);
        next[i] = { ...n, popup: false };
      }
    } else {
      next[i] = n;
    }
  }
  return { notices: next, demotedIds };
}
