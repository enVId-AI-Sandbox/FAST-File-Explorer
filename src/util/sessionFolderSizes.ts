// Synchronous in-memory session cache for streamed/measured folder sizes so both
// FileView rows and DetailsPane drag metrics read known subfolder totals on frame 0.

import type { FolderSize } from "../api";
import { baseName, dirKey, parentPath } from "./path";

const SESSION_FOLDERS = 300;
const sizesByDir = new Map<string, Record<string, FolderSize>>();

export function clearSessionSizes(): void {
  sizesByDir.clear();
}

export function trimSessionSizes(keep: number): void {
  const cap = Math.max(0, Math.round(keep));
  while (sizesByDir.size > cap) {
    const oldest = sizesByDir.keys().next().value;
    if (oldest === undefined) break;
    sizesByDir.delete(oldest);
  }
}

/** Merge incoming `folder-size` updates without letting partial (`!complete`) events regress cached totals to 0. */
export function mergeFolderSizeEvent(prev: FolderSize | undefined, next: FolderSize): FolderSize {
  if (!prev) return next;
  if (next.complete) return next;
  if (prev.complete || prev.bytes > next.bytes) {
    return {
      ...next,
      bytes: Math.max(prev.bytes, next.bytes),
      files: Math.max(prev.files, next.files),
      complete: prev.complete,
      cached: prev.complete ? prev.cached : next.cached,
    };
  }
  return next;
}

export function rememberSessionFolderSize(m: FolderSize & { dir: string }): void {
  const key = dirKey(m.dir);
  const have = sizesByDir.get(key) ?? {};
  have[m.name] = mergeFolderSizeEvent(have[m.name], m);
  sizesByDir.delete(key); // re-insert: most recently used last
  sizesByDir.set(key, have);
  if (sizesByDir.size > SESSION_FOLDERS) {
    const oldest = sizesByDir.keys().next().value;
    if (oldest !== undefined) sizesByDir.delete(oldest);
  }
}

export function rememberSessionFolderSizesBatch(items: readonly (FolderSize & { dir: string })[]): void {
  for (const item of items) {
    rememberSessionFolderSize(item);
  }
}

export function peekSessionFolderSizes(dir: string): Record<string, FolderSize> | null {
  if (!dir) return null;
  return sizesByDir.get(dirKey(dir)) ?? null;
}

export function peekSessionFolderSizeByPath(
  fullPath: string,
  parentDir?: string | null,
  entryName?: string,
): FolderSize | null {
  const par = parentDir !== undefined ? parentDir : parentPath(fullPath);
  if (!par) return null;
  const map = sizesByDir.get(dirKey(par));
  if (!map) return null;
  const name = entryName ?? baseName(fullPath);
  return map[name] ?? null;
}
