import type { FileEntry, Listing } from "../api";
import { dirKey } from "./path";

export interface ReconcileResult {
  listing: Listing;
  changedNames: Set<string>;
  structural: boolean;
}

function sameEntry(a: FileEntry, b: FileEntry): boolean {
  return (
    a.name === b.name &&
    a.isDir === b.isDir &&
    a.size === b.size &&
    a.modified === b.modified &&
    a.created === b.created &&
    a.isHidden === b.isHidden &&
    a.isSymlink === b.isSymlink
  );
}

/**
 * Merges an incoming listing into the currently shown one without disrupting
 * unchanged entries, resetting loaded columns, or tearing down row identity.
 */
export function reconcileListing(prev: Listing | null, next: Listing): ReconcileResult {
  if (!prev || dirKey(prev.path) !== dirKey(next.path)) {
    return { listing: next, changedNames: new Set(), structural: true };
  }

  const prevByName = new Map<string, FileEntry>();
  for (const e of prev.entries) prevByName.set(e.name, e);

  const changedNames = new Set<string>();
  const nextNames = new Set<string>();
  let structural = prev.entries.length !== next.entries.length;
  let reusedAll = prev.entries.length === next.entries.length;

  const entries = next.entries.map((item, idx) => {
    nextNames.add(item.name);
    const old = prevByName.get(item.name);
    if (!old) {
      structural = true;
      reusedAll = false;
      changedNames.add(item.name);
      return item;
    }
    if (sameEntry(old, item)) {
      if (prev.entries[idx] !== old) reusedAll = false;
      return old;
    }
    if (old.isDir !== item.isDir || old.isHidden !== item.isHidden) {
      structural = true;
    }
    reusedAll = false;
    changedNames.add(item.name);
    return item;
  });

  for (const old of prev.entries) {
    if (!nextNames.has(old.name)) {
      structural = true;
      reusedAll = false;
      changedNames.add(old.name);
    }
  }

  if (reusedAll && changedNames.size === 0 && !structural && prev.cached === next.cached) {
    return { listing: prev, changedNames, structural: false };
  }

  return {
    listing: { ...next, entries },
    changedNames,
    structural,
  };
}
