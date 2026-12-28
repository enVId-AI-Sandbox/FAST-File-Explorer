import type { FileEntry, Listing } from "../api";
import { baseName, dirKey, parentPath } from "./path";

function isCaseInsensitivePath(p: string): boolean {
  return /^[a-zA-Z]:/.test(p) || p.startsWith("\\\\");
}

function entryKey(name: string, listPath: string): string {
  return isCaseInsensitivePath(listPath) ? name.toLowerCase() : name;
}

/** Optimistically update a cached `Listing` when an item in that folder is renamed. */
export function patchListingRename(listing: Listing, fromPath: string, toPath: string): Listing {
  return patchListingRenames(listing, [{ from: fromPath, to: toPath }]);
}

/** Optimistically apply multiple renames simultaneously (safe for chains `a->b, b->c` and swaps `a<->b`). */
export function patchListingRenames(listing: Listing, pairs: { from: string; to: string }[]): Listing {
  if (!pairs.length) return listing;
  const listKey = dirKey(listing.path);
  const renames = new Map<string, string>();
  for (const pair of pairs) {
    const parent = parentPath(pair.to) ?? parentPath(pair.from);
    if (!parent || dirKey(parent) !== listKey) continue;
    const oldName = baseName(pair.from);
    const newName = baseName(pair.to);
    if (!oldName || !newName) continue;
    renames.set(entryKey(oldName, listing.path), newName);
  }
  if (!renames.size) return listing;
  let changed = false;
  const entries = listing.entries.map((entry) => {
    const nextName = renames.get(entryKey(entry.name, listing.path));
    if (!nextName || nextName === entry.name) return entry;
    changed = true;
    return { ...entry, name: nextName };
  });
  return changed ? { ...listing, entries } : listing;
}

/** Optimistically remove deleted/moved items from a cached `Listing`. */
export function patchListingRemove(listing: Listing, removedPaths: string[]): Listing {
  const listKey = dirKey(listing.path);
  const gone = new Set<string>();
  for (const p of removedPaths) {
    const parent = parentPath(p);
    if (parent && dirKey(parent) === listKey) {
      const name = baseName(p);
      if (name) gone.add(entryKey(name, listing.path));
    }
  }
  if (!gone.size) return listing;
  const entries = listing.entries.filter((e) => !gone.has(entryKey(e.name, listing.path)));
  return entries.length === listing.entries.length ? listing : { ...listing, entries };
}

/** Optimistically add a newly created item into a cached `Listing` if missing. */
export function patchListingAdd(listing: Listing, itemPath: string, isDir: boolean): Listing {
  const parent = parentPath(itemPath);
  if (!parent || dirKey(listing.path) !== dirKey(parent)) return listing;
  const name = baseName(itemPath);
  if (!name) return listing;
  const targetKey = entryKey(name, listing.path);
  if (listing.entries.some((e) => entryKey(e.name, listing.path) === targetKey)) return listing;
  const now = Date.now();
  const created: FileEntry = {
    name,
    isDir,
    isSymlink: false,
    isHidden: name.startsWith("."),
    size: 0,
    modified: now,
    created: now,
  };
  return { ...listing, entries: [...listing.entries, created] };
}
