// Unloading the interface while nobody is looking at it.
//
// When the window is minimized, on another virtual desktop or covered by other windows, the browser engine reports the
// page as hidden. After a wait that depends on the level, the app takes its heavy interface down (the file list with its
// pictures, the navigation pane, the toolbars) and keeps everything that matters: tabs, selection, settings and running
// jobs live outside it. When the window shows again the interface is put back at once, at the scroll position it had.
// Pictures kept in memory for the file list are let go as well.

import type { Settings } from "../api";
import { adv } from "../settings/advanced";

export type UnloadLevel = "off" | "minimal" | "light" | "balanced" | "aggressive";
export const UNLOAD_LEVELS: UnloadLevel[] = ["off", "minimal", "light", "balanced", "aggressive"];

/** The setting: a level, or "auto" to follow the performance level. */
export const UNLOAD_KEY = "perf.uiUnload";

/**
 * "auto" follows how much memory the performance level lets the app keep: a level with a big cache keeps the UI
 * mounted for immediate return while still trimming stale background caches ("minimal"), whereas smaller caches unload
 * everything non-essential much sooner ("aggressive"). Phones are at least "light".
 */
export function autoLevel(settings: Settings | null | undefined, mobile = false, onBattery = false): UnloadLevel {
  const mb = settings?.performance.maxCacheMb ?? 256;
  let level: UnloadLevel = mb === 0 || mb >= 2048 ? "minimal" : mb >= 768 ? "light" : mb >= 128 ? "balanced" : "aggressive";
  if (mobile && level === "minimal") level = "light";
  if (onBattery) {
    if (mb > 0 && mb <= 256) level = "aggressive";
    else if (level === "minimal" || level === "light") level = "balanced";
  }
  return level;
}

export function unloadLevelOf(settings: Settings | null | undefined, mobile = false, onBattery = false): UnloadLevel {
  const chosen = adv<string>(settings, UNLOAD_KEY);
  return (UNLOAD_LEVELS as string[]).includes(chosen) ? (chosen as UnloadLevel) : autoLevel(settings, mobile, onBattery);
}

export interface UnloadPlan {
  /** How long the window must stay out of sight before unloading begins. Null: never. */
  afterMs: number | null;
  /** Unmount the main UI tree while hidden (false on "minimal" for immediate loading). */
  unmountUi: boolean;
  /** Trim or clear decoded preview pictures in the frontend cache. */
  dropPictures: boolean;
  /** How many decoded blob URLs to retain after dropping (0 = drop all). */
  keepPictures: number;
  /** How aggressively to trim module-level JS lookup caches and tab history bloat. */
  clearJsCaches: "none" | "trim" | "all";
  /** Hint WebView2 to lower its target memory level. */
  lowMemoryTarget: boolean;
  /** Ask WebView2 to suspend the renderer while hidden/minimized. */
  suspendWebview: boolean;
  /** Backend RAM trim policy when unloading. */
  trimBackendRam: "none" | "soft" | "aggressive";
}

export function planFor(level: UnloadLevel): UnloadPlan {
  switch (level) {
    case "off":
      return {
        afterMs: null,
        unmountUi: false,
        dropPictures: false,
        keepPictures: Infinity,
        clearJsCaches: "none",
        lowMemoryTarget: false,
        suspendWebview: false,
        trimBackendRam: "none",
      };
    case "minimal":
      return {
        afterMs: 120_000,
        unmountUi: false,
        dropPictures: true,
        keepPictures: 150,
        clearJsCaches: "trim",
        lowMemoryTarget: true,
        suspendWebview: false,
        trimBackendRam: "soft",
      };
    case "light":
      return {
        afterMs: 180_000,
        unmountUi: true,
        dropPictures: true,
        keepPictures: 40,
        clearJsCaches: "trim",
        lowMemoryTarget: true,
        suspendWebview: false,
        trimBackendRam: "soft",
      };
    case "balanced":
      return {
        afterMs: 45_000,
        unmountUi: true,
        dropPictures: true,
        keepPictures: 0,
        clearJsCaches: "all",
        lowMemoryTarget: true,
        suspendWebview: true,
        trimBackendRam: "soft",
      };
    case "aggressive":
      return {
        afterMs: 5_000,
        unmountUi: true,
        dropPictures: true,
        keepPictures: 0,
        clearJsCaches: "all",
        lowMemoryTarget: true,
        suspendWebview: true,
        trimBackendRam: "aggressive",
      };
  }
}

// ---- the state, as a tiny store so any component can follow it ----

let suspended = false;
const listeners = new Set<() => void>();
export const isSuspended = () => suspended;
export const onSuspendChange = (fn: () => void) => {
  listeners.add(fn);
  return () => void listeners.delete(fn);
};
function setSuspended(v: boolean) {
  if (v === suspended) return;
  suspended = v;
  listeners.forEach((l) => l());
}

export interface UnloaderHooks {
  /** Current settings (read when the timer is set, so a change applies the next time). */
  settings: () => Settings | null | undefined;
  mobile: () => boolean;
  onBattery?: () => boolean;
  /** Called just before the interface comes down (to remember scroll positions) and after it is back. */
  before?: () => void;
  after?: () => void;
  dropPictures?: () => void;
  onUnload?: (plan: UnloadPlan) => void;
  onRestore?: () => void;
}

/** Watch the page's visibility. Returns a function that stops watching. */
export function startUnloader(hooks: UnloaderHooks, doc: Document = document): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let unloaded = false;
  const clear = () => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
  };
  const restoreNow = () => {
    clear();
    const wasSuspended = suspended;
    const wasUnloaded = unloaded;
    unloaded = false;
    if (wasSuspended) {
      setSuspended(false);
      hooks.after?.();
      setTimeout(() => (resumedSelection = null), 3000);
    }
    if (wasSuspended || wasUnloaded) {
      hooks.onRestore?.();
    }
  };
  const check = () => {
    clear();
    if (doc.visibilityState === "visible") {
      restoreNow();
      return;
    }
    const plan = planFor(unloadLevelOf(hooks.settings(), hooks.mobile(), hooks.onBattery?.() ?? false));
    if (plan.afterMs === null) return;
    timer = setTimeout(() => {
      timer = undefined;
      if (doc.visibilityState === "visible") return;
      unloaded = true;
      if (plan.unmountUi) {
        hooks.before?.();
        setSuspended(true);
      }
      if (plan.dropPictures) hooks.dropPictures?.();
      hooks.onUnload?.(plan);
    }, plan.afterMs);
  };
  const win = doc.defaultView;
  const onFocus = () => {
    if (suspended || unloaded) restoreNow();
  };
  doc.addEventListener("visibilitychange", check);
  win?.addEventListener?.("focus", onFocus);
  return () => {
    doc.removeEventListener("visibilitychange", check);
    win?.removeEventListener?.("focus", onFocus);
    clear();
    unloaded = false;
    setSuspended(false);
  };
}

/** Scroll positions to put back when the interface returns, keyed by the area's name. */
const scrolls = new Map<string, number>();
export function rememberScrolls(doc: Document = document) {
  scrolls.clear();
  doc.querySelectorAll<HTMLElement>("[data-scroll-keep]").forEach((el) => {
    if (el.scrollTop > 0) scrolls.set(el.dataset.scrollKeep!, el.scrollTop);
  });
}
export function restoreScrolls(doc: Document = document) {
  if (!scrolls.size) return;
  let tries = 0;
  const put = () => {
    let left = 0;
    scrolls.forEach((top, key) => {
      const el = doc.querySelector<HTMLElement>(`[data-scroll-keep="${key}"]`);
      if (el && el.scrollHeight - el.clientHeight >= top) {
        el.scrollTop = top;
        scrolls.delete(key);
      } else left++;
    });
    // The list fills in a moment after it is shown; keep trying briefly.
    if (left && ++tries < 20) setTimeout(put, 100);
    else scrolls.clear();
  };
  requestAnimationFrame(put);
}

/** What was selected when the interface came down, for the list to take back up when it returns. */
let resumedSelection: string[] | null = null;
export const keepSelection = (paths: string[]) => void (resumedSelection = paths.length ? [...paths] : null);
/**
 * The names selected in `folder` before the interface came down, or null. It stays available for a few seconds after
 * the interface returns rather than being handed out once, because a list can be built twice in a row.
 */
export function takeSelection(folder: string, parent: (p: string) => string | null, name: (p: string) => string): string[] | null {
  const names = resumedSelection?.filter((p) => parent(p) === folder).map(name) ?? [];
  return names.length ? names : null;
}
