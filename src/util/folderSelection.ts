// Scoped per-folder selection memory that also supports continuous multi-selection
// across directories: returning to any folder restores its blue boxes and global actions
// act across every folder currently holding selected items until cleared or acted upon.

const MAX_DIRS = 500;
const byDir = new Map<string, Set<string>>();
const displayByDir = new Map<string, string>();
let selectionVersion = 0;

export function normSelectionDir(path: string): string {
  const trimmed = path.trim();
  if (/^[a-z]+:\/\//i.test(trimmed)) {
    return trimmed.replace(/\/+$/, "");
  }
  const slashed = trimmed.replace(/\\/g, "/").replace(/\/+$/, "");
  if (!slashed) return "/";
  return /^[a-z]:/i.test(slashed) ? slashed.toLowerCase() : slashed;
}

export function getFolderSelection(path: string): Set<string> {
  const k = normSelectionDir(path);
  const existing = byDir.get(k);
  if (!existing) return new Set();
  // Touch LRU order.
  byDir.delete(k);
  byDir.set(k, existing);
  return new Set(existing);
}

export function rememberFolderSelection(path: string, names: Iterable<string>): void {
  const k = normSelectionDir(path);
  const next = new Set(names);
  byDir.delete(k);
  if (next.size === 0) {
    displayByDir.delete(k);
    selectionVersion++;
    return;
  }
  byDir.set(k, next);
  displayByDir.set(k, path);
  selectionVersion++;
  while (byDir.size > MAX_DIRS) {
    const oldest = byDir.keys().next().value;
    if (oldest === undefined) break;
    byDir.delete(oldest);
    displayByDir.delete(oldest);
  }
}

export function clearFolderSelections(): void {
  if (byDir.size === 0) return;
  byDir.clear();
  displayByDir.clear();
  selectionVersion++;
}

export function getAllSelectedPaths(joinFn: (dir: string, name: string) => string): string[] {
  const out: string[] = [];
  for (const [k, names] of byDir) {
    const dir = displayByDir.get(k) ?? k;
    for (const n of names) {
      out.push(joinFn(dir, n));
    }
  }
  return out;
}

export function getOtherSelectionSummary(currentDir: string): { otherCount: number; otherDirs: number } {
  const curKey = normSelectionDir(currentDir);
  let otherCount = 0;
  let otherDirs = 0;
  for (const [k, names] of byDir) {
    if (k === curKey || names.size === 0) continue;
    otherDirs++;
    otherCount += names.size;
  }
  return { otherCount, otherDirs };
}

export function removeSelectedPaths(
  paths: Iterable<string>,
  parentFn: (p: string) => string | null,
  baseFn: (p: string) => string,
): boolean {
  let changed = false;
  for (const p of paths) {
    const parent = parentFn(p);
    if (!parent) continue;
    const k = normSelectionDir(parent);
    const set = byDir.get(k);
    if (!set) continue;
    if (set.delete(baseFn(p))) {
      changed = true;
      if (set.size === 0) {
        byDir.delete(k);
        displayByDir.delete(k);
      }
    }
  }
  if (changed) selectionVersion++;
  return changed;
}

export function renameSelectedPath(
  oldPath: string,
  newPath: string,
  parentFn: (p: string) => string | null,
  baseFn: (p: string) => string,
): boolean {
  const parent = parentFn(oldPath);
  if (!parent) return false;
  const k = normSelectionDir(parent);
  const set = byDir.get(k);
  if (!set) return false;
  const oldName = baseFn(oldPath);
  if (!set.has(oldName)) return false;
  set.delete(oldName);
  set.add(baseFn(newPath));
  selectionVersion++;
  return true;
}
