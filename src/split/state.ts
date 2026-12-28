// Split view state: the layout of the panes, the tabs each extra pane has, which pane has the focus, and the dragging
// of tabs onto the panes. The normal file list (pane 0) keeps using the tabs of the window; the extra panes (1 to 7)
// each have tabs of their own, which are only folders.

import { forgetTabScrolls, restoreTabScrolls, shiftTabScrolls, snapshotTabScrolls, truncateTabScrollsAfter } from "../util/scrollMemory";
import { create } from "zustand";
import { useStore } from "../store";
import { isAppLocation, isRemote, isArchiveLoc, parentPath } from "../util/path";
import {
  GHOST,
  MAX_PANES,
  evenOut,
  insertPane,
  leaves,
  parseTree,
  presetsFor,
  removePane,
  setShares as setTreeShares,
  zoneAt,
  type Node,
  type Preset,
  type Rect,
  type Side,
  type Zone,
} from "../util/splitLayout";

export interface PTab {
  id: string;
  path: string;
  back: string[];
  fwd: string[];
}
export interface PaneState {
  tabs: PTab[];
  active: string;
}

/** What a dragged tab is over right now. */
export interface Hover {
  zone?: Zone;
  preset?: string;
  /** Over the "Choose tabs…" button: dropping opens the list of tabs to pick from. */
  choose?: boolean;
}

interface SplitState {
  /** The layout: pane 0 is the normal file list. */
  tree: Node;
  panes: Record<number, PaneState>;
  /** The panes, most recently used first. */
  history: number[];
  /** Whether the current place can be split (not a server, phone or archive folder). */
  allowed: boolean;
  /** A tab is being dragged: what it is over, what it is called, and the pane it would empty (if it is that pane's only tab). */
  drag: { hover: Hover | null; label: string; empties: number | null } | null;
  /** The "choose which tabs to split" list is open; `first` is the tab that was dropped on it (ticked to begin with). */
  chooser: { first: Source | null } | null;
}

const KEY = "fast.split.v3";
const uid = () => Math.random().toString(36).slice(2, 9);

function load(): Pick<SplitState, "tree" | "panes"> {
  try {
    const raw = JSON.parse(localStorage.getItem(KEY) ?? "null");
    const tree = parseTree(raw?.tree);
    const panes: Record<number, PaneState> = {};
    for (const slot of leaves(tree)) {
      const p = raw?.panes?.[slot];
      if (slot > 0 && p && Array.isArray(p.tabs) && p.tabs.length) {
        const tabs: PTab[] = p.tabs.filter((t: PTab) => t && typeof t.path === "string").map((t: PTab) => ({ id: String(t.id || uid()), path: t.path, back: Array.isArray(t.back) ? t.back : [], fwd: Array.isArray(t.fwd) ? t.fwd : [] }));
        if (tabs.length) panes[slot] = { tabs, active: tabs.some((t) => t.id === p.active) ? p.active : tabs[0].id };
      }
    }
    return { tree, panes };
  } catch {
    return { tree: 0, panes: {} };
  }
}

export const useSplit = create<SplitState>(() => ({ ...load(), history: [0], allowed: true, drag: null, chooser: null }));

useSplit.subscribe((s, prev) => {
  if (s.tree === prev.tree && s.panes === prev.panes) return;
  try {
    localStorage.setItem(KEY, JSON.stringify({ tree: s.tree, panes: s.panes }));
  } catch {
    /* not saved */
  }
});

const set = useSplit.setState;
const get = useSplit.getState;

// ---- Small helpers --------------------------------------------------------------------------------------

/** A folder the extra panes can show: the place itself, or the home folder for places they cannot show. */
export function plainFolder(location: string | undefined): string {
  const home = useStore.getState().info?.home ?? "";
  if (!location || isAppLocation(location) || isRemote(location) || isArchiveLoc(location)) return home;
  return location;
}

/** The folder of the normal file list. */
export function mainFolder(): string {
  const s = useStore.getState();
  return plainFolder(s.tabs.find((t) => t.id === s.activeTab)?.location);
}

export const activeTabOf = (slot: number): PTab | undefined => {
  const p = get().panes[slot];
  return p ? (p.tabs.find((t) => t.id === p.active) ?? p.tabs[0]) : undefined;
};

/** How many panes there are. */
export const paneCount = (tree: Node = get().tree) => leaves(tree).length;

/** The lowest pane number not in use (1 to 7), or null if all are. */
function freeSlot(tree: Node): number | null {
  const used = new Set(leaves(tree));
  for (let i = 1; i < MAX_PANES; i++) if (!used.has(i)) return i;
  return null;
}

/** The panes of a layout other than the normal file list, in the order they are drawn. */
const othersOf = (tree: Node) => leaves(tree).filter((s) => s !== 0);

function withPane(panes: Record<number, PaneState>, slot: number, tabOrPath: string | PTab): Record<number, PaneState> {
  const tab: PTab = typeof tabOrPath === "string" ? { id: uid(), path: tabOrPath, back: [], fwd: [] } : tabOrPath;
  return { ...panes, [slot]: { tabs: [tab], active: tab.id } };
}

// ---- Focus ----------------------------------------------------------------------------------------------

export const focusedPane = () => {
  const { history, tree } = get();
  const open = new Set(leaves(tree));
  return history.find((h) => open.has(h)) ?? 0;
};

export function focusPane(slot: number) {
  set((s) => (s.history[0] === slot ? s : { history: [slot, ...s.history.filter((x) => x !== slot)] }));
}

/** The pane that had the focus before `slot` (the normal file list if none), with the folder it shows. */
export function otherPane(slot: number, folder: string): { slot: number; path: string } {
  const { history, tree } = get();
  const open = new Set(leaves(tree));
  for (const h of [...history, ...leaves(tree)]) {
    if (h === slot || !open.has(h)) continue;
    const path = h === 0 ? folder : activeTabOf(h)?.path;
    if (path) return { slot: h, path };
  }
  return { slot: 0, path: folder };
}

/** Move the focus to the next (1) or previous (-1) pane. */
export function cyclePane(from: number, step: 1 | -1) {
  const slots = leaves(get().tree);
  const next = slots[(slots.indexOf(from) + step + slots.length) % slots.length];
  const el = document.querySelector<HTMLElement>(next === 0 ? '[data-split-pane="0"] .file-scroller, [data-split-pane="0"] .miller' : `[data-split-pane="${next}"]`);
  el?.focus();
  focusPane(next);
}

// ---- Panes and their tabs -------------------------------------------------------------------------------

/** Make sure every pane in the layout has a tab (a new one shows `folder`), and forget the panes that are gone. */
export function ensurePanes(folder: string) {
  const { tree, panes } = get();
  const slots = othersOf(tree);
  let next = panes;
  for (const s of slots) if (!next[s]) next = withPane(next, s, folder);
  const extra = Object.keys(next).map(Number).filter((k) => !slots.includes(k));
  if (extra.length) {
    next = { ...next };
    for (const k of extra) delete next[k];
  }
  if (next !== panes) set({ panes: next });
}

function patchPane(slot: number, fn: (p: PaneState) => PaneState) {
  set((s) => (s.panes[slot] ? { panes: { ...s.panes, [slot]: fn(s.panes[slot]) } } : s));
}

const patchTab = (slot: number, id: string, fn: (t: PTab) => PTab) => patchPane(slot, (p) => ({ ...p, tabs: p.tabs.map((t) => (t.id === id ? fn(t) : t)) }));

/** Show another folder in the tab that is open in a pane. */
export function navigatePane(slot: number, path: string) {
  const tab = activeTabOf(slot);
  if (!tab || tab.path === path) return;
  const scrollKey = `pane:${slot}:${tab.id}`;
  truncateTabScrollsAfter(scrollKey, tab.back.length);
  const rawBack = [...tab.back, tab.path];
  if (rawBack.length > 100) shiftTabScrolls(scrollKey, rawBack.length - 100);
  patchTab(slot, tab.id, (t) => ({ ...t, path, back: [...t.back, t.path].slice(-100), fwd: [] }));
}

export function stepPane(slot: number, step: -1 | 1) {
  const tab = activeTabOf(slot);
  if (!tab) return;
  if (step < 0 && tab.back.length) patchTab(slot, tab.id, (t) => ({ ...t, path: t.back[t.back.length - 1], back: t.back.slice(0, -1), fwd: [t.path, ...t.fwd] }));
  if (step > 0 && tab.fwd.length) patchTab(slot, tab.id, (t) => ({ ...t, path: t.fwd[0], fwd: t.fwd.slice(1), back: [...t.back, t.path] }));
}

export function openPaneTab(slot: number, path?: string, index?: number) {
  const p = get().panes[slot];
  if (!p) return;
  const tab: PTab = { id: uid(), path: path ?? activeTabOf(slot)?.path ?? mainFolder(), back: [], fwd: [] };
  const tabs = [...p.tabs];
  tabs.splice(Math.min(index ?? tabs.length, tabs.length), 0, tab);
  patchPane(slot, () => ({ tabs, active: tab.id }));
}

export function activatePaneTab(slot: number, id: string) {
  patchPane(slot, (p) => (p.tabs.some((t) => t.id === id) ? { ...p, active: id } : p));
}

export function closePaneTab(slot: number, id: string) {
  const p = get().panes[slot];
  if (!p) return;
  forgetTabScrolls(`pane:${slot}:${id}`);
  if (p.tabs.length <= 1) return closePane(slot);
  const i = p.tabs.findIndex((t) => t.id === id);
  const tabs = p.tabs.filter((t) => t.id !== id);
  patchPane(slot, () => ({ tabs, active: p.active === id ? tabs[Math.min(i, tabs.length - 1)].id : p.active }));
}

export function closeOtherPaneTabs(slot: number, id: string) {
  const p = get().panes[slot];
  if (p) {
    for (const t of p.tabs) if (t.id !== id) forgetTabScrolls(`pane:${slot}:${t.id}`);
  }
  patchPane(slot, (p) => ({ tabs: p.tabs.filter((t) => t.id === id), active: id }));
}

export function cyclePaneTab(slot: number, step: 1 | -1) {
  patchPane(slot, (p) => {
    const i = p.tabs.findIndex((t) => t.id === p.active);
    return { ...p, active: p.tabs[(i + step + p.tabs.length) % p.tabs.length].id };
  });
}

export function reorderPaneTab(slot: number, id: string, index: number) {
  patchPane(slot, (p) => {
    const tab = p.tabs.find((t) => t.id === id);
    if (!tab) return p;
    const rest = p.tabs.filter((t) => t.id !== id);
    rest.splice(Math.max(0, Math.min(index, rest.length)), 0, tab);
    return { ...p, tabs: rest };
  });
}

/** Close a pane and everything in it; the others take its room. */
export function closePane(slot: number) {
  if (slot === 0) return;
  const closing = get().panes[slot];
  if (closing) {
    for (const t of closing.tabs) forgetTabScrolls(`pane:${slot}:${t.id}`);
  }
  set((s) => {
    const panes = { ...s.panes };
    delete panes[slot];
    return { tree: removePane(s.tree, slot), panes, history: s.history.filter((h) => h !== slot) };
  });
}

/** Back to one pane. */
export function closeAllPanes() {
  for (const [slotStr, p] of Object.entries(get().panes)) {
    for (const t of p.tabs) forgetTabScrolls(`pane:${slotStr}:${t.id}`);
  }
  set({ tree: 0, panes: {}, history: [0] });
}

export function setBranchShares(path: string, shares: number[]) {
  set((s) => ({ tree: setTreeShares(s.tree, path, shares) }));
}

export function evenOutPanes() {
  set((s) => ({ tree: evenOut(s.tree) }));
}

// ---- Ready-made layouts ---------------------------------------------------------------------------------

/** The panes in the order a preset takes them: the normal file list first (it gets the large place), then the others. */
const slotsInOrder = (tree: Node) => [0, ...othersOf(tree)];

/** Use a ready-made layout: for as many panes as there are (they are rearranged), or one more (a new pane is added). */
export function applyPreset(preset: Preset) {
  const { tree, panes } = get();
  const n = paneCount(tree);
  if (preset.panes === n) return set({ tree: preset.build(slotsInOrder(tree)) });
  if (preset.panes !== n + 1) return;
  const slot = freeSlot(tree);
  if (slot === null) return;
  const activeMain = useStore.getState().tabs.find((t) => t.id === useStore.getState().activeTab);
  const cloned = activeMain ? sourceTab({ slot: 0, tabId: activeMain.id }) : undefined;
  const nextTab: PTab | string = cloned?.tab ?? mainFolder();
  if (cloned?.scrolls && typeof nextTab !== "string") {
    restoreTabScrolls(`pane:${slot}:${nextTab.id}`, cloned.scrolls);
  }
  set({ tree: preset.build([...slotsInOrder(tree), slot]), panes: withPane(panes, slot, nextTab) });
  focusPane(slot);
}

/** The ready-made layouts to offer now: for the panes there are, and for one more. */
export function presetsNow(): { current: Preset[]; more: Preset[]; count: number } {
  const count = paneCount();
  return { count, current: presetsFor(count), more: count < MAX_PANES ? presetsFor(count + 1) : [] };
}

/** Whether a preset has the shape of the layout in use. */
export const isCurrentShape = (preset: Preset) => {
  const t = get().tree;
  return preset.panes === paneCount(t) && shapeOf(preset.build(slotsInOrder(t))) === shapeOf(t);
};
const shapeOf = (n: Node): string => (typeof n === "number" ? "x" : `${n.dir}(${n.kids.map(shapeOf).join(",")})`);

// ---- Moving a tab onto the panes ------------------------------------------------------------------------

export interface Source {
  slot: number;
  tabId: string;
}

const isPlainFolder = (loc: string | undefined): loc is string =>
  !!loc && !isAppLocation(loc) && !isRemote(loc) && !isArchiveLoc(loc);

/** Extract a cloned pane tab with full back/forward history and optional scroll snapshot (when indices match 1:1). */
function sourceTab(src: Source): { tab: PTab; scrolls: Map<number, number> | null } | undefined {
  if (src.slot === 0) {
    const main = useStore.getState().tabs.find((t) => t.id === src.tabId);
    if (!main) return undefined;
    const path = plainFolder(main.location);
    if (!path) return undefined;
    const idx = Math.max(0, Math.min(main.historyIndex, main.history.length - 1));
    const rawBack = main.history.slice(0, idx);
    const rawFwd = main.history.slice(idx + 1);
    const back = rawBack.filter(isPlainFolder);
    const fwd = rawFwd.filter(isPlainFolder);
    const exactIndices = back.length === rawBack.length && fwd.length === rawFwd.length && isPlainFolder(main.location);
    const scrolls = exactIndices ? snapshotTabScrolls(src.tabId) : null;
    return { tab: { id: uid(), path, back, fwd }, scrolls };
  }
  const existing = get().panes[src.slot]?.tabs.find((t) => t.id === src.tabId);
  if (!existing) return undefined;
  const scrolls = snapshotTabScrolls(`pane:${src.slot}:${src.tabId}`);
  return { tab: { id: uid(), path: existing.path, back: [...existing.back], fwd: [...existing.fwd] }, scrolls };
}

/** The pane a tab would empty by leaving it: its only tab, in an extra pane. */
const emptiesOf = (src: Source) => (src.slot > 0 && get().panes[src.slot]?.tabs.length === 1 ? src.slot : null);

/** Take the tab out of where it was. The only tab of the window stays (the pane gets a copy). */
function takeOut(src: Source) {
  if (src.slot === 0) {
    const s = useStore.getState();
    if (s.tabs.length > 1) s.closeTab(src.tabId);
  } else {
    closePaneTab(src.slot, src.tabId);
  }
}

/** Put the tab where the zone says: among the tabs of a pane, or in a new pane beside one. */
export function moveTab(src: Source, zone: Zone): boolean {
  const extracted = sourceTab(src);
  if (!extracted) return false;
  const { tab, scrolls } = extracted;
  if (zone.side === "merge") {
    if (zone.target === src.slot) return false;
    if (zone.target !== 0 && !get().panes[zone.target]) return false;
    takeOut(src);
    if (zone.target === 0) {
      const beforeId = useStore.getState().activeTab;
      const history = [...tab.back, tab.path, ...tab.fwd];
      useStore.getState().newTab(tab.path, { history, historyIndex: tab.back.length });
      const newMainId = useStore.getState().activeTab;
      if (scrolls && newMainId && newMainId !== beforeId) restoreTabScrolls(newMainId, scrolls);
    } else {
      const p = get().panes[zone.target];
      if (!p) return false;
      if (scrolls) restoreTabScrolls(`pane:${zone.target}:${tab.id}`, scrolls);
      patchPane(zone.target, () => ({ tabs: [...p.tabs, tab], active: tab.id }));
    }
    focusPane(zone.target);
    return true;
  }
  if (zone.target === src.slot && emptiesOf(src) !== null) return false;
  const empties = emptiesOf(src);
  if (empties === null && paneCount() >= MAX_PANES) return false;
  takeOut(src);
  const { tree, panes } = get();
  if (!leaves(tree).includes(zone.target)) return false;
  const slot = freeSlot(tree);
  if (slot === null) return false;
  if (scrolls) restoreTabScrolls(`pane:${slot}:${tab.id}`, scrolls);
  set({ tree: insertPane(tree, zone.target, zone.side, slot), panes: withPane(panes, slot, tab) });
  focusPane(slot);
  return true;
}

/** Put the tab in a new pane, in the places of a ready-made layout for one more pane. */
export function moveTabToPreset(src: Source, presetId: string): boolean {
  const extracted = sourceTab(src);
  const preset = presetsFor(paneCount() + 1).find((p) => p.id === presetId);
  if (!extracted || !preset || emptiesOf(src) !== null) return false;
  takeOut(src);
  const { tree, panes } = get();
  const slot = freeSlot(tree);
  if (slot === null) return false;
  if (extracted.scrolls) restoreTabScrolls(`pane:${slot}:${extracted.tab.id}`, extracted.scrolls);
  set({ tree: preset.build([...slotsInOrder(tree), slot]), panes: withPane(panes, slot, extracted.tab) });
  focusPane(slot);
  return true;
}

// ---- Dragging a tab over the panes (used by every tab strip) --------------------------------------------

let snapshot: Record<number, Rect> | null = null;

const hostBox = () => document.querySelector<HTMLElement>(".split-host")?.getBoundingClientRect() ?? null;

function takeSnapshot(): Record<number, Rect> {
  const out: Record<number, Rect> = {};
  document.querySelectorAll<HTMLElement>(".split-host [data-leaf]").forEach((el) => {
    const r = el.getBoundingClientRect();
    out[Number(el.dataset.leaf)] = { left: r.left, top: r.top, width: r.width, height: r.height };
  });
  return out;
}

const sameHover = (a: Hover | null, b: Hover | null) => a?.choose === b?.choose && a?.preset === b?.preset && a?.zone?.target === b?.zone?.target && a?.zone?.side === b?.zone?.side;

/**
 * A tab is at (x, y). Returns whether that is over the panes; if so, work out where it would go and let the panes show
 * it (the layout shrinks to make room, with a box where the tab would end up).
 */
export function hoverPanes(x: number, y: number, src: Source, label: string): boolean {
  const s = get();
  const host = hostBox();
  if (!s.allowed || !host) {
    endHover();
    return false;
  }
  if (x < host.left || x > host.right || y < host.top || y > host.bottom) {
    if (s.drag?.hover) set({ drag: { ...s.drag, hover: null } });
    return false;
  }
  snapshot ??= takeSnapshot();
  const empties = emptiesOf(src);
  const full = paneCount() >= MAX_PANES && empties === null;
  const under = document.elementFromPoint(x, y);
  const preset = under?.closest<HTMLElement>("[data-preset]")?.dataset.preset;
  let hover: Hover | null = null;
  if (under?.closest("[data-choose-tabs]")) hover = full ? null : { choose: true };
  else if (preset && !full && empties === null) hover = { preset };
  else {
    const strip = under?.closest<HTMLElement>("[data-pane-tabs]");
    if (strip) {
      const target = Number(strip.dataset.paneTabs);
      if (target !== src.slot) hover = { zone: { target, side: "merge" } };
    } else {
      const zone = zoneAt(x, y, snapshot, {
        split: (t) => !full && !(t === src.slot && empties !== null),
        merge: (t) => t !== src.slot && (t === 0 || !!s.panes[t]),
      });
      if (zone) hover = { zone };
    }
  }
  if (!s.drag || s.drag.label !== label || s.drag.empties !== empties || !sameHover(s.drag.hover, hover)) set({ drag: { hover, label, empties } });
  return true;
}

/** Let go over the panes: do what was shown. */
export function dropOnPanes(src: Source): boolean {
  const hover = get().drag?.hover;
  endHover();
  if (!hover) return false;
  if (hover.choose) {
    openChooser(src);
    return true;
  }
  if (hover.preset) return moveTabToPreset(src, hover.preset);
  return hover.zone ? moveTab(src, hover.zone) : false;
}

export function endHover() {
  snapshot = null;
  if (get().drag) set({ drag: null });
}

// ---- Choosing several tabs to split -----------------------------------------------------------------------

/** Open the list of tabs to pick from; the dropped tab, if any, is ticked to begin with. */
export function openChooser(first: Source | null = null) {
  if (get().allowed) set({ chooser: { first } });
}
export const closeChooser = () => set({ chooser: null });

/** Every tab the window has open: those of the normal file list, then those of the extra panes. */
export interface OpenTab {
  src: Source;
  path: string;
  /** Pane number (0 = the window's own tab strip). */
  slot: number;
}
export function openTabs(): OpenTab[] {
  const out: OpenTab[] = [];
  for (const t of useStore.getState().tabs) {
    const path = plainFolder(t.location);
    if (path) out.push({ src: { slot: 0, tabId: t.id }, path, slot: 0 });
  }
  const { panes, tree } = get();
  for (const slot of othersOf(tree)) for (const t of panes[slot]?.tabs ?? []) out.push({ src: { slot, tabId: t.id }, path: t.path, slot });
  return out;
}

/** How many of these tabs could become panes: the free places, plus those that leaving frees (a pane's only tab). */
export function splitCapacity(srcs: Source[]): number {
  const freed = new Set(srcs.filter((s) => s.slot > 0 && get().panes[s.slot]?.tabs.length === 1).map((s) => s.slot));
  return Math.max(0, MAX_PANES - paneCount() + freed.size);
}

/** What the panes would be called, for showing the layout choices: the count after splitting these. */
export function paneCountAfter(srcs: Source[]): number {
  const freed = new Set(srcs.filter((s) => s.slot > 0 && get().panes[s.slot]?.tabs.length === 1).map((s) => s.slot));
  return Math.min(MAX_PANES, paneCount() - freed.size + Math.min(srcs.length, splitCapacity(srcs)));
}

/**
 * Make a pane of each of these tabs, taking them out of where they were (the window's only tab stays, its pane gets a
 * copy). `presetId` picks one of the ready-made layouts for the resulting number of panes; without it, they go side by
 * side. Returns how many panes were made.
 */
export function splitTabs(srcs: Source[], presetId?: string): number {
  const seen = new Set<string>();
  const picked = srcs.filter((s) => (seen.has(`${s.slot}:${s.tabId}`) ? false : (seen.add(`${s.slot}:${s.tabId}`), true)));
  const room = splitCapacity(picked);
  const chosen = picked
    .map((s) => ({ s, extracted: sourceTab(s) }))
    .filter((x): x is { s: Source; extracted: { tab: PTab; scrolls: Map<number, number> | null } } => x.extracted !== undefined)
    .slice(0, room);
  if (!chosen.length) return 0;
  for (const { s } of chosen) takeOut(s);
  return makePanes(chosen.map((c) => c.extracted), presetId);
}

/** Make a pane for each folder (up to the room there is), laid out by the ready-made layout `presetId` if it fits. */
export function splitPaths(paths: string[], presetId?: string): number {
  return makePanes(paths.slice(0, Math.max(0, MAX_PANES - paneCount())), presetId);
}

function makePanes(items: Array<string | { tab: PTab; scrolls: Map<number, number> | null }>, presetId?: string): number {
  if (!items.length) return 0;
  let { tree, panes } = get();
  const fresh: number[] = [];
  const used = new Set(leaves(tree));
  for (const item of items) {
    let slot = 1;
    while (used.has(slot) && slot < MAX_PANES) slot++;
    if (used.has(slot)) break;
    used.add(slot);
    fresh.push(slot);
    if (typeof item === "string") {
      panes = withPane(panes, slot, item);
    } else {
      if (item.scrolls) restoreTabScrolls(`pane:${slot}:${item.tab.id}`, item.scrolls);
      panes = withPane(panes, slot, item.tab);
    }
  }
  const order = [...slotsInOrder(tree), ...fresh];
  const options = presetsFor(order.length);
  const preset = options.find((p) => p.id === presetId) ?? options[0];
  tree = preset ? preset.build(order) : tree;
  set({ tree, panes, chooser: null });
  if (fresh.length) focusPane(fresh[fresh.length - 1]);
  return fresh.length;
}

// ---- Keys that act on the pane that has the focus -------------------------------------------------------

/** Returns the currently focused split pane's active folder path, falling back to `mainFolder`. */
export function focusedFolder(mainFolder: string | null): string | null {
  const s = get();
  const slot = focusedPane();
  if (!s.allowed || slot === 0 || !s.panes[slot]) return mainFolder;
  return activeTabOf(slot)?.path ?? mainFolder;
}

/** Route pane-scoped tab, navigation, and refresh commands to the focused extra split pane; false for slot 0. */
export function paneCommand(command: string): boolean {
  const s = get();
  const slot = focusedPane();
  if (!s.allowed || slot === 0 || !s.panes[slot]) return false;
  const pane = s.panes[slot];
  const tab = activeTabOf(slot);
  switch (command) {
    case "newTab":
      openPaneTab(slot);
      return true;
    case "closeTab":
      if (tab) closePaneTab(slot, tab.id);
      return true;
    case "duplicateTab":
      if (tab) openPaneTab(slot, tab.path);
      return true;
    case "nextTab":
      cyclePaneTab(slot, 1);
      return true;
    case "prevTab":
      cyclePaneTab(slot, -1);
      return true;
    case "tabLast":
      if (pane.tabs.length) activatePaneTab(slot, pane.tabs[pane.tabs.length - 1].id);
      return true;
    case "back":
    case "backMouse":
      stepPane(slot, -1);
      return true;
    case "forward":
    case "forwardMouse":
      stepPane(slot, 1);
      return true;
    case "goUp":
    case "goUpList":
      if (tab) {
        const up = parentPath(tab.path);
        if (up) navigatePane(slot, up);
      }
      return true;
    case "refresh":
    case "refreshAlt":
      if (tab) useStore.getState().bumpDirs([tab.path], { refresh: true });
      return true;
    case "focusAddress":
    case "focusAddressAlt":
    case "focusAddressF4": {
      if (document.querySelector(`[data-pane-nav="${slot}"]`)) {
        window.dispatchEvent(new CustomEvent("fast:focus-pane-address", { detail: slot }));
        return true;
      }
      const el = document.querySelector<HTMLInputElement>(`[data-split-pane="${slot}"] .second-pane-path`);
      if (el) {
        el.focus();
        el.select();
        return true;
      }
      return false;
    }
    default: {
      const m = /^tab([1-8])$/.exec(command);
      if (m && pane.tabs.length) {
        const idx = Math.min(Math.max(Number(m[1]) - 1, 0), pane.tabs.length - 1);
        activatePaneTab(slot, pane.tabs[idx].id);
        return true;
      }
      return false;
    }
  }
}

export { GHOST };
export type { Side };
