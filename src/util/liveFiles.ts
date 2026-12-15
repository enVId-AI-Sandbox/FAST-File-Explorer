// Following files that are being written or copied: their size, how fast they grow, and when they stop.
//
// Activated on demand by lightweight OS watcher events ("fs-activity"), active transfers of this app,
// or inspected folder/selection changes. When changes are idle, no background polling runs; when files
// are actively being modified, update cadence and tracked concurrency scale dynamically up to the
// explorer's current resource budget and Settings limits.

import { create } from "zustand";
import { api, type Budget } from "../api";
import { adv } from "../settings/advanced";
import { useStore } from "../store";
import { baseName, joinPath, parentPath } from "./path";

export interface LiveFile {
  path: string;
  /** When it was first seen changing. */
  since: number;
  /** Its size at that moment. */
  startSize: number;
  size: number;
  modified: number | null;
  /** The last time the size or the modified time moved. */
  lastChange: number;
  /** Bytes per second over the last few seconds. */
  rate: number;
  /** The fastest rate seen. */
  peak: number;
  /** Still changing (moved within the "finished after" seconds). */
  growing: boolean;
  samples: [number, number][];
}

export interface LiveMeta {
  paceMs: number;
  budgetLabel: string;
  bursting: boolean;
  inspectedFolder: string | null;
}

interface LiveState {
  files: Record<string, LiveFile>;
  meta: LiveMeta;
}

const NONE: Record<string, LiveFile> = {};
const DEFAULT_META: LiveMeta = { paceMs: 1000, budgetLabel: "Idle", bursting: false, inspectedFolder: null };
export const useLive = create<LiveState>(() => ({ files: NONE, meta: DEFAULT_META }));

/** Files being followed because something changed them, by path. */
const candidates = new Map<string, number>();
/** Folders where OS activity was just observed (keeps burst pace engaged cleanly across short pauses). */
const activeDirs = new Map<string, number>();
const WINDOW_MS = 5000;

let lastEventWake = 0;
let wakeCallback: (() => void) | null = null;

function normPathKey(p: string): string {
  if (p.length <= 3) return p.toLowerCase();
  return p.replace(/[\\/]+$/, "").toLowerCase();
}

export function setInspectedFolder(dir: string | null): void {
  const prev = useLive.getState().meta.inspectedFolder;
  if (prev === dir) return;
  useLive.setState((s) => ({ meta: { ...s.meta, inspectedFolder: dir } }));
  if (dir) wakeLiveTracker();
}

export function wakeLiveTracker(): void {
  lastEventWake = Date.now();
  wakeCallback?.();
}

/** The rate over the last few seconds, from (time, size) samples. */
export function rateOf(samples: [number, number][], now: number): number {
  const recent = samples.filter(([t]) => now - t <= WINDOW_MS);
  if (recent.length < 2) return 0;
  const [t0, s0] = recent[0];
  const [t1, s1] = recent[recent.length - 1];
  return t1 > t0 && s1 >= s0 ? ((s1 - s0) * 1000) / (t1 - t0) : 0;
}

/** Marks files as worth following (the listing saw them change) and wakes the tracker immediately. */
export function followFiles(paths: string[]): void {
  if (!paths.length) return;
  const now = Date.now();
  for (const p of paths) {
    candidates.set(p, now);
    const parent = parentPath(p);
    if (parent) activeDirs.set(normPathKey(parent), now);
  }
  wakeLiveTracker();
}

/** Called directly when the OS folder watcher sees real file writes/creations cleanly without polling. */
export function noteFsActivity(dirs: string[], files: string[]): void {
  const now = Date.now();
  for (const d of dirs) {
    if (d) activeDirs.set(normPathKey(d), now);
  }
  if (files.length) {
    for (const f of files) {
      candidates.set(f, now);
      const parent = parentPath(f);
      if (parent) activeDirs.set(normPathKey(parent), now);
    }
  }
  wakeLiveTracker();
}

/** What the listing says about a folder now against what it said before: the files to follow. */
export function changedSince(
  dir: string,
  now: { name: string; size: number; modified: number | null; isDir: boolean }[],
  before: Map<string, { size: number; modified: number | null }> | null,
  recentMs: number,
  at = Date.now(),
): string[] {
  const out: string[] = [];
  for (const e of now) {
    if (e.isDir) continue;
    const old = before?.get(e.name);
    const recent = e.modified != null && at - e.modified < recentMs;
    // A file that was not there a moment ago is followed even with an old date (a copy keeps the date it had).
    if (old ? old.size !== e.size || old.modified !== e.modified : before ? true : recent) out.push(joinPath(dir, e.name));
  }
  return out;
}

/** The size of a file as it will be when it stops growing is not known; this says what is. */
export function liveOf(path: string): LiveFile | undefined {
  return useLive.getState().files[path];
}

export function intervalFor(
  settings: Parameters<typeof adv>[0],
  tierOrBudget: string | Budget | undefined,
  activelyChanging = false,
): number {
  const chosen = adv<string>(settings, "live.interval");
  const tier = typeof tierOrBudget === "string" ? tierOrBudget : tierOrBudget?.tier;
  const budget = typeof tierOrBudget === "object" ? tierOrBudget : undefined;
  const reduceBattery = adv<boolean>(settings, "performance.reduceOnBattery");

  if (chosen && chosen !== "auto") {
    const manual = Math.max(100, Number(chosen) || 1000);
    if (budget?.background) return Math.max(manual, 1500);
    if (tier === "saver" && reduceBattery) return Math.max(manual, 1000);
    return manual;
  }

  if (budget?.background) return 2000;

  if (activelyChanging && budget) {
    if (tier === "saver") return 1500;
    if (budget.intensity >= 80) return 150;
    if (budget.intensity >= 55) return 250;
    if (budget.intensity >= 30) return 450;
    return 800;
  }

  if (activelyChanging) {
    return tier === "full" || tier === "manual" ? 200 : tier === "saver" ? 1500 : 450;
  }

  return tier === "full" || tier === "manual" ? 500 : tier === "saver" ? 3000 : 1000;
}

export function maxFollowed(settings: Parameters<typeof adv>[0], tierOrBudget: string | Budget | undefined): number {
  const n = Math.max(1, adv<number>(settings, "live.maxFiles"));
  const tier = typeof tierOrBudget === "string" ? tierOrBudget : tierOrBudget?.tier;
  const budget = typeof tierOrBudget === "object" ? tierOrBudget : undefined;
  if (budget?.background) return Math.min(n, 4);
  if (tier === "saver") return Math.min(n, 4);
  if (tier === "balanced") return Math.min(n, 12);
  if (budget) {
    // Allow Full/Manual presets to use up to the user's configured cap scaled cleanly by intensity.
    const cap = Math.max(4, Math.ceil((n * Math.max(25, budget.intensity)) / 100));
    return Math.min(n, cap);
  }
  return n;
}

export function budgetLabelOf(budget: Budget | null | undefined, activelyChanging: boolean): string {
  if (!activelyChanging) return "Idle";
  if (!budget) return "Active";
  if (budget.background) return "Background cap";
  if (budget.tier === "saver") return "Power saver";
  if (budget.intensity >= 80) return "High budget";
  if (budget.tier === "manual") return `Manual (${budget.intensity}%)`;
  return "Balanced";
}

export interface FolderLiveSummary {
  activeCount: number;
  trackedCount: number;
  totalRate: number;
  totalPeak: number;
  totalWritten: number;
  lastChange: number | null;
  activeFiles: LiveFile[];
}

export function folderLiveSummary(
  files: Record<string, LiveFile>,
  folderPath: string,
  now = Date.now(),
): FolderLiveSummary {
  const targetKey = normPathKey(folderPath);
  const matching: LiveFile[] = [];
  for (const l of Object.values(files)) {
    const p = parentPath(l.path);
    if (p && normPathKey(p) === targetKey) {
      matching.push(l);
    }
  }
  const activeFiles = matching
    .filter((l) => l.growing || now - l.lastChange <= 1500)
    .sort((a, b) => b.rate - a.rate || b.size - b.startSize - (a.size - a.startSize));
  const growingOnly = activeFiles.filter((l) => l.growing);
  const list = growingOnly.length ? growingOnly : activeFiles;
  let totalRate = 0;
  let totalPeak = 0;
  let totalWritten = 0;
  let lastChange: number | null = null;
  for (const l of list) {
    totalRate += l.rate;
    totalPeak += l.peak;
    totalWritten += Math.max(0, l.size - l.startSize);
    if (lastChange === null || l.lastChange > lastChange) lastChange = l.lastChange;
  }
  return {
    activeCount: list.length,
    trackedCount: matching.length,
    totalRate,
    totalPeak,
    totalWritten,
    lastChange,
    activeFiles: list,
  };
}

export function folderLiveKey(files: Record<string, LiveFile>, folderPath: string): string {
  const targetKey = normPathKey(folderPath);
  let out = "";
  for (const l of Object.values(files)) {
    const p = parentPath(l.path);
    if (p && normPathKey(p) === targetKey && l.growing) {
      out += `${l.path}:${l.size}:${Math.round(l.rate)}|`;
    }
  }
  return out;
}

/** Applies one round of answers to what is followed. Returns the paths that just stopped changing. */
export function applyStats(
  files: Record<string, LiveFile>,
  stats: { path: string; exists: boolean; size: number; modified: number | null }[],
  now: number,
  idleMs: number,
): { files: Record<string, LiveFile>; finished: string[] } {
  const next: Record<string, LiveFile> = { ...files };
  const finished: string[] = [];
  for (const s of stats) {
    const old = next[s.path];
    if (!s.exists) {
      delete next[s.path];
      continue;
    }
    if (!old) {
      next[s.path] = { path: s.path, since: now, startSize: s.size, size: s.size, modified: s.modified, lastChange: now, rate: 0, peak: 0, growing: false, samples: [[now, s.size]] };
      continue;
    }
    const moved = s.size !== old.size || s.modified !== old.modified;
    const samples = [...old.samples, [now, s.size] as [number, number]].filter(([t]) => now - t <= WINDOW_MS * 2).slice(-40);
    const lastChange = moved ? now : old.lastChange;
    // Changing now, or changed a moment ago (a copy can pause between chunks).
    const growing = moved || (old.growing && now - lastChange < idleMs);
    const rate = rateOf(samples, now);
    next[s.path] = { ...old, size: s.size, modified: s.modified, lastChange, rate, peak: Math.max(old.peak, rate), growing, samples };
    if (old.growing && !growing) finished.push(s.path);
  }
  return { files: next, finished };
}

let timer: ReturnType<typeof setTimeout> | undefined;
let running = false;

/** Starts event-driven following. Safe to call again: only one loop runs and it stays dormant while nothing changes. */
export function startLiveTracker(): () => void {
  if (running) return () => {};
  running = true;

  const scheduleNext = (delayMs: number | null) => {
    clearTimeout(timer);
    timer = undefined;
    if (!running || delayMs == null) return;
    timer = setTimeout(() => void loop(), delayMs);
  };

  const loop = async () => {
    const st = useStore.getState();
    const settings = st.settings;
    if (!settings || !adv<boolean>(settings, "live.enabled") || document.hidden) {
      useLive.setState((s) => (s.meta.bursting ? { meta: { ...s.meta, bursting: false, budgetLabel: "Idle" } } : {}));
      scheduleNext(null);
      return;
    }

    const budget = st.budget;
    const idleMs = Math.max(1, adv<number>(settings, "live.idleSeconds")) * 1000;
    const now = Date.now();
    const want = new Set<string>();

    // Files belonging to running transfers of this app.
    let hasRunningTransfer = false;
    for (const t of Object.values(st.transfers)) {
      if (t.phase !== "running" || !t.current) continue;
      hasRunningTransfer = true;
      const dest = t.current.includes("/") || t.current.includes("\\") ? joinPath(t.destDir, baseName(t.current)) : joinPath(t.destDir, t.current);
      candidates.set(dest, now);
    }

    for (const [dir, at] of activeDirs) {
      if (now - at > idleMs * 2) activeDirs.delete(dir);
    }

    for (const [p, at] of candidates) {
      const live = useLive.getState().files[p];
      if (now - at > idleMs * 3 && !live?.growing) candidates.delete(p);
      else want.add(p);
    }

    // Include selected items only while actively changing, recently woken, or running a single initial check on details open.
    const detailsLive = adv<boolean>(settings, "live.details") && settings.appearance.showDetailsPane;
    const recentlyWoken = now - lastEventWake <= Math.max(idleMs, 4000);
    if (detailsLive && (recentlyWoken || candidates.size > 0 || hasRunningTransfer)) {
      for (const p of st.selection.slice(0, 40)) want.add(p);
    }

    const curFiles = useLive.getState().files;
    const hasGrowing = Object.values(curFiles).some((f) => f.growing);
    const activelyChanging = hasGrowing || hasRunningTransfer || candidates.size > 0 || activeDirs.size > 0;
    const paceMs = intervalFor(settings, budget ?? undefined, activelyChanging);
    const budgetLabel = budgetLabelOf(budget, activelyChanging);
    const maxCount = maxFollowed(settings, budget ?? undefined);
    const list = [...want].slice(0, maxCount + (detailsLive ? Math.min(st.selection.length, 40) : 0));

    if (list.length) {
      try {
        const stats = await api.statMany(list);
        const cur = useLive.getState().files;
        const { files, finished } = applyStats(cur, stats, Date.now(), idleMs);
        for (const p of Object.keys(files)) {
          if (!want.has(p) && !files[p].growing) delete files[p];
        }
        const stillGrowing = Object.values(files).some((f) => f.growing);
        useLive.setState((s) => ({
          files,
          meta: { ...s.meta, paceMs, budgetLabel, bursting: stillGrowing || candidates.size > 0 || hasRunningTransfer },
        }));
        if (finished.length) {
          const dirs = [...new Set(finished.map((p) => parentPath(p) ?? ""))].filter(Boolean);
          if (dirs.length) useStore.getState().bumpDirs(dirs);
          for (const p of finished) candidates.delete(p);
        }
      } catch {
        /* wait cleanly for next wake or retry */
      }
    } else if (Object.keys(curFiles).length || useLive.getState().meta.bursting) {
      useLive.setState((s) => ({
        files: NONE,
        meta: { ...s.meta, paceMs, budgetLabel: "Idle", bursting: false },
      }));
    }

    // Super lightweight when idle: once active bursts quiet down, stop polling until another OS event or user action wakes us.
    const keepPolling =
      Object.values(useLive.getState().files).some((f) => f.growing) ||
      candidates.size > 0 ||
      hasRunningTransfer ||
      now - lastEventWake < idleMs;
    scheduleNext(keepPolling ? paceMs : null);
  };

  wakeCallback = () => {
    if (running) scheduleNext(40);
  };

  let lastSelRef = useStore.getState().selection;
  let lastTransfersRef = useStore.getState().transfers;
  let lastSelKey = lastSelRef.join("\n");
  let lastTransferCount = Object.values(lastTransfersRef).filter((t) => t.phase === "running").length;
  const unsubStore = useStore.subscribe((st) => {
    if (st.selection !== lastSelRef) {
      lastSelRef = st.selection;
      const selKey = st.selection.join("\n");
      if (selKey !== lastSelKey) {
        lastSelKey = selKey;
        if (st.selection.length && adv<boolean>(st.settings, "live.details") && st.settings?.appearance.showDetailsPane) {
          wakeLiveTracker();
        }
      }
    }
    if (st.transfers !== lastTransfersRef) {
      lastTransfersRef = st.transfers;
      const activeT = Object.values(st.transfers).filter((t) => t.phase === "running").length;
      if (activeT > 0 && activeT !== lastTransferCount) {
        wakeLiveTracker();
      }
      lastTransferCount = activeT;
    }
  });

  const onVisible = () => {
    if (!document.hidden && (candidates.size > 0 || Object.keys(useLive.getState().files).length > 0)) {
      wakeLiveTracker();
    }
  };
  document.addEventListener("visibilitychange", onVisible);

  // Initial check only if something is already selected at startup.
  if (useStore.getState().selection.length > 0) {
    lastEventWake = Date.now();
    scheduleNext(200);
  }

  return () => {
    clearTimeout(timer);
    timer = undefined;
    running = false;
    wakeCallback = null;
    unsubStore();
    document.removeEventListener("visibilitychange", onVisible);
  };
}

/** For the file list and the details pane: is this file being written right now? */
export function isGrowing(path: string): boolean {
  return !!useLive.getState().files[path]?.growing;
}

/** Text that changes whenever one of these paths starts, stops or grows: lets a component redraw only when it matters. */
export function liveKey(files: Record<string, LiveFile>, paths: string[]): string {
  let out = "";
  for (const p of paths) {
    const l = files[p];
    if (l?.growing) out += `${p}:${l.size}:${l.modified ?? ""}|`;
  }
  return out;
}

/** Whether this file is being followed and has changed within the last few seconds (read outside React). */
export function isLiveAt(path: string): boolean {
  return isGrowing(path);
}

/** The numbers shown for a growing file. */
export function liveSummary(l: LiveFile, now: number): { added: number; average: number; seconds: number; sinceChange: number } {
  const seconds = Math.max(0, (now - l.since) / 1000);
  const added = Math.max(0, l.size - l.startSize);
  return { added, average: seconds >= 1 ? added / seconds : 0, seconds, sinceChange: Math.max(0, (now - l.lastChange) / 1000) };
}
