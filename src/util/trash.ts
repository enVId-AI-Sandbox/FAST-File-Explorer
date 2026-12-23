// Pure helpers for the Recycle Bin / Trash view: sorting, filtering, relative dates,
// and peek-pane limits. Kept DOM-free so they can be strictly unit-tested.

import type { BinItem } from "../api";
import { viewKindOf, type ViewKind } from "./viewerCore";

export type TrashOrder = "deleted" | "name" | "from" | "type" | "size";
export type TrashTypeFilter = "all" | "files" | "folders";

/** Max bytes read inline for text or hex previews inside the Recycle Bin peek pane. */
export const PEEK_TEXT_BYTES = 64 * 1024;
export const PEEK_HEX_BYTES = 4 * 1024;
/** Max bytes loaded directly into an object URL for inline image/audio/video/PDF peek. */
export const PEEK_MEDIA_LIMIT: Partial<Record<ViewKind, number>> = {
  image: 24 << 20,
  audio: 32 << 20,
  video: 48 << 20,
  pdf: 24 << 20,
  html: 2 << 20,
};

/** Returns a compact human-readable file extension or "Folder". */
export function trashItemType(item: Pick<BinItem, "name" | "isDir">): string {
  if (item.isDir) return "Folder";
  const dot = item.name.lastIndexOf(".");
  if (dot > 0 && dot < item.name.length - 1) {
    return item.name.slice(dot + 1).toUpperCase();
  }
  return "File";
}

/** Filters bin items by kind (`all` | `files` | `folders`) and free-text query across name, original path, and type. */
export function filterTrashItems(
  items: readonly BinItem[],
  query: string,
  typeFilter: TrashTypeFilter,
): BinItem[] {
  const q = query.trim().toLowerCase();
  return items.filter((item) => {
    if (typeFilter === "files" && item.isDir) return false;
    if (typeFilter === "folders" && !item.isDir) return false;
    if (!q) return true;
    const name = item.name.toLowerCase();
    const from = (item.originalParent ?? "").toLowerCase();
    const type = trashItemType(item).toLowerCase();
    return name.includes(q) || from.includes(q) || type.includes(q);
  });
}

/** Sorts bin items deterministically by the selected column and direction. */
export function sortTrashItems(
  items: readonly BinItem[],
  by: TrashOrder,
  asc: boolean,
): BinItem[] {
  const dir = asc ? 1 : -1;
  const list = [...items];
  const keyOf = (i: BinItem): string | number => {
    switch (by) {
      case "name":
        return i.name.toLowerCase();
      case "from":
        return (i.originalParent ?? "").toLowerCase();
      case "type":
        return `${i.isDir ? "0" : "1"}:${trashItemType(i).toLowerCase()}`;
      case "size":
        return i.size ?? -1;
      case "deleted":
      default:
        return i.deleted ?? 0;
    }
  };
  list.sort((a, b) => {
    const ka = keyOf(a);
    const kb = keyOf(b);
    if (ka < kb) return -dir;
    if (ka > kb) return dir;
    const na = a.name.toLowerCase();
    const nb = b.name.toLowerCase();
    return na < nb ? -1 : na > nb ? 1 : a.id.localeCompare(b.id);
  });
  return list;
}

/** Returns the original full path when known, or just the item name. */
export function originalFullPath(item: Pick<BinItem, "name" | "originalParent">): string {
  if (!item.originalParent) return item.name;
  const sep = item.originalParent.includes("\\") ? "\\" : "/";
  const base = item.originalParent.endsWith("\\") || item.originalParent.endsWith("/")
    ? item.originalParent.slice(0, -1)
    : item.originalParent;
  return `${base}${sep}${item.name}`;
}

/** Formats a Unix timestamp (seconds) as a concise relative age ("Just now", "5m ago", "3d ago", etc.). */
export function formatRelativeDeleted(unixSecs: number | null, nowMs = Date.now()): string {
  if (unixSecs == null || !Number.isFinite(unixSecs) || unixSecs <= 0) return "";
  const deltaSecs = Math.floor(nowMs / 1000 - unixSecs);
  if (deltaSecs < 0) return "Just now";
  if (deltaSecs < 60) return "Just now";
  const mins = Math.floor(deltaSecs / 60);
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  const days = Math.floor(hrs / 24);
  if (days < 30) return `${days}d ago`;
  const months = Math.floor(days / 30);
  if (months < 12) return `${months}mo ago`;
  const years = Math.floor(days / 365);
  return `${years}y ago`;
}

/** True when a file is small enough to load directly as an inline media preview inside the peek pane. */
export function canPeekMedia(name: string, size: number): boolean {
  const kind = viewKindOf(name);
  const limit = PEEK_MEDIA_LIMIT[kind];
  return limit != null && size > 0 && size <= limit;
}

/** Removes IDs optimistically while keeping track of the remaining items for instant UI feedback. */
export function withoutTrashIds(items: readonly BinItem[], ids: ReadonlySet<string>): BinItem[] {
  return items.filter((item) => !ids.has(item.id));
}
