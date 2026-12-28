// Per-tab, per-history-entry scroll position memory.
//
// Keys are `${tabId}:${historyIndex}` for normal tabs (so closing a tab and opening a brand-new tab
// starts at 0, while switching tabs, back/forward, Ctrl+Shift+T reopen, and refresh all preserve
// the exact scroll position). Evicted closed tabs drop their saved entries so memory stays bounded.

const byTab = new Map<string, Map<number, number>>();
const bySplit = new Map<string, number>();

const MAX_SPLIT_ENTRIES = 64;

function clampScroll(top: number): number {
  return Number.isFinite(top) && top > 0 ? Math.round(top) : 0;
}

export function rememberTabScroll(tabId: string, historyIndex: number, scrollTop: number): void {
  if (!tabId) return;
  const top = clampScroll(scrollTop);
  let entries = byTab.get(tabId);
  if (top === 0) {
    if (entries) {
      entries.delete(historyIndex);
      if (entries.size === 0) byTab.delete(tabId);
    }
    return;
  }
  if (!entries) {
    entries = new Map();
    byTab.set(tabId, entries);
  }
  entries.set(historyIndex, top);
}

export function getTabScroll(tabId: string, historyIndex: number): number {
  if (!tabId) return 0;
  return byTab.get(tabId)?.get(historyIndex) ?? 0;
}

/** Discard saved forward-history scroll offsets when navigating from an earlier history index. */
export function truncateTabScrollsAfter(tabId: string, historyIndex: number): void {
  const entries = byTab.get(tabId);
  if (!entries) return;
  for (const idx of entries.keys()) {
    if (idx > historyIndex) entries.delete(idx);
  }
  if (entries.size === 0) byTab.delete(tabId);
}

/** Shift saved scroll indices left when a tab's history is capped/trimmed from the front. */
export function shiftTabScrolls(tabId: string, dropCount: number): void {
  if (dropCount <= 0) return;
  const entries = byTab.get(tabId);
  if (!entries) return;
  const next = new Map<number, number>();
  for (const [idx, top] of entries) {
    if (idx >= dropCount) next.set(idx - dropCount, top);
  }
  if (next.size === 0) byTab.delete(tabId);
  else byTab.set(tabId, next);
}

/** Snapshot all saved scroll positions for a tab (e.g., when moving it between panes). */
export function snapshotTabScrolls(tabId: string): Map<number, number> | null {
  const entries = byTab.get(tabId);
  return entries && entries.size ? new Map(entries) : null;
}

/** Restore snapshotted scroll positions onto a destination tab id. */
export function restoreTabScrolls(tabId: string, snapshot: Map<number, number> | null): void {
  if (!tabId || !snapshot || snapshot.size === 0) return;
  byTab.set(tabId, new Map(snapshot));
}

/** Drop all saved scroll positions for a tab (e.g., when evicted from closedTabs). */
export function forgetTabScrolls(tabId: string): void {
  byTab.delete(tabId);
}

/** Clear all saved scroll positions (used by tests / memory compaction). */
export function clearAllTabScrolls(): void {
  byTab.clear();
  bySplit.clear();
}

export function rememberSplitScroll(slotKey: string, scrollTop: number): void {
  const top = clampScroll(scrollTop);
  if (top === 0) {
    bySplit.delete(slotKey);
    return;
  }
  if (bySplit.has(slotKey)) bySplit.delete(slotKey);
  bySplit.set(slotKey, top);
  while (bySplit.size > MAX_SPLIT_ENTRIES) {
    const oldest = bySplit.keys().next().value;
    if (oldest !== undefined) bySplit.delete(oldest);
    else break;
  }
}

export function getSplitScroll(slotKey: string): number {
  return bySplit.get(slotKey) ?? 0;
}
