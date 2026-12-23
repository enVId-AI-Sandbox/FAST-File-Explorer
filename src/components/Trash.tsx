// The Recycle Bin (Windows) / Trash (macOS, Linux): modern master-detail view with
// live search/type filtering, instant optimistic deletion with authoritative refresh,
// and a side-by-side Peek pane to inspect deleted files and folders without restoring them.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type Bin, type BinItem, type FileEntry } from "../api";
import { ask, confirmDeletePassword, openFile, useStore } from "../store";
import { createDoublePressTracker } from "../util/doublePress";
import { formatCount, formatDate, formatSize, kindOf } from "../util/format";
import { joinPath, trashLabel } from "../util/path";
import { pickFolder } from "../util/pickFile";
import {
  PEEK_HEX_BYTES,
  PEEK_TEXT_BYTES,
  canPeekMedia,
  filterTrashItems,
  formatRelativeDeleted,
  originalFullPath,
  sortTrashItems,
  trashItemType,
  withoutTrashIds,
  type TrashOrder,
  type TrashTypeFilter,
} from "../util/trash";
import { decode, hexRow, looksLikeText, mimeOf, offsetWidth, resolveEnc, viewKindOf } from "../util/viewerCore";
import { ContextMenu, type MenuState } from "./ContextMenu";
import { FileIcon, Icon } from "./Icons";

type PeekTab = "preview" | "text" | "hex" | "details";

interface PeekState {
  loading: boolean;
  error: string | null;
  size: number;
  bytes: Uint8Array | null;
  truncated: boolean;
  isText: boolean;
  mediaUrl: string | null;
  mediaKind: "image" | "video" | "audio" | "pdf" | "html" | null;
  mediaTooLarge: boolean;
  dirEntries: FileEntry[] | null;
}

const EMPTY_PEEK: PeekState = {
  loading: false,
  error: null,
  size: 0,
  bytes: null,
  truncated: false,
  isText: false,
  mediaUrl: null,
  mediaKind: null,
  mediaTooLarge: false,
  dirEntries: null,
};

function TrashPeekPane({
  item,
  canRestore,
  busy,
  onClose,
  onRestore,
  onPurge,
  onOpen,
  onViewer,
  onCopyOut,
}: {
  item: BinItem;
  canRestore: boolean;
  busy: boolean;
  onClose: () => void;
  onRestore: (item: BinItem) => void;
  onPurge: (item: BinItem) => void;
  onOpen: (item: BinItem) => void;
  onViewer: (item: BinItem) => void;
  onCopyOut: (item: BinItem) => void;
}) {
  const [tab, setTab] = useState<PeekTab>("preview");
  const [peek, setPeek] = useState<PeekState>(EMPTY_PEEK);
  // Stack of browsed paths inside a deleted folder (lets users drill into nested subfolders/files without restoring).
  const [drill, setDrill] = useState<{ path: string; name: string; isDir: boolean }[]>([]);
  const active = drill.length > 0 ? drill[drill.length - 1] : item.path ? { path: item.path, name: item.name, isDir: item.isDir } : null;

  useEffect(() => {
    setDrill([]);
    setTab("preview");
  }, [item.id]);

  useEffect(() => {
    let live = true;
    let objectUrl: string | null = null;
    if (!active?.path) {
      setPeek({
        ...EMPTY_PEEK,
        error: "This item's data is not directly readable from here. Put it back or copy it out to inspect it.",
      });
      return;
    }

    const targetPath = active.path;
    const targetName = active.name;
    const targetIsDir = active.isDir;

    setPeek({ ...EMPTY_PEEK, loading: true });

    (async () => {
      try {
        if (targetIsDir) {
          const listing = await api.listDir(targetPath, undefined, true);
          if (!live) return;
          const sorted = [...listing.entries].sort((a, b) => {
            if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
            return a.name.toLowerCase().localeCompare(b.name.toLowerCase());
          });
          setPeek({ ...EMPTY_PEEK, dirEntries: sorted });
          return;
        }

        const info = await api.viewInfo(targetPath);
        if (!live) return;
        const viewKind = viewKindOf(targetName);
        const wantsMedia = tab === "preview" && viewKind !== "other" && viewKind !== "text";

        if (wantsMedia) {
          if (canPeekMedia(targetName, info.size)) {
            const buf = await api.readForView(targetPath);
            if (!live) return;
            const mime = viewKind === "html" ? "text/html" : mimeOf(targetName);
            objectUrl = URL.createObjectURL(new Blob([buf], { type: mime }));
            setPeek({
              ...EMPTY_PEEK,
              size: info.size,
              mediaUrl: objectUrl,
              mediaKind: viewKind as PeekState["mediaKind"],
            });
            return;
          }
          setPeek({
            ...EMPTY_PEEK,
            size: info.size,
            mediaTooLarge: true,
          });
          return;
        }

        const maxBytes = tab === "hex" ? PEEK_HEX_BYTES : PEEK_TEXT_BYTES;
        const toRead = Math.min(info.size, maxBytes);
        const bytes = toRead > 0 ? await api.viewRead(targetPath, 0, toRead) : new Uint8Array(0);
        if (!live) return;
        const isText = looksLikeText(bytes.subarray(0, Math.min(bytes.length, 8192)));
        setPeek({
          ...EMPTY_PEEK,
          size: info.size,
          bytes,
          truncated: info.size > maxBytes,
          isText,
        });
      } catch (e) {
        if (!live) return;
        setPeek({ ...EMPTY_PEEK, error: String(e).replace(/^Error:\s*/, "") });
      }
    })();

    return () => {
      live = false;
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [active?.path, active?.name, active?.isDir, tab]);

  const textPreview = useMemo(() => {
    if (!peek.bytes) return "";
    const { enc, bom } = resolveEnc(peek.bytes, "auto", peek.truncated);
    return decode(peek.bytes.subarray(bom), enc);
  }, [peek.bytes, peek.truncated]);

  const hexRows = useMemo(() => {
    if (!peek.bytes || peek.bytes.length === 0) return [];
    const slice = peek.bytes.subarray(0, Math.min(peek.bytes.length, PEEK_HEX_BYTES));
    const width = offsetWidth(peek.size || slice.length);
    const rows = [];
    for (let i = 0; i < slice.length; i += 16) {
      rows.push(hexRow(slice, i, 16, 0, "latin1", width));
    }
    return rows;
  }, [peek.bytes, peek.size]);

  const origFull = originalFullPath(item);
  const copyText = (text: string, label: string) => {
    void navigator.clipboard
      .writeText(text)
      .then(() => useStore.getState().showToast(`Copied ${label}`))
      .catch((e) => useStore.getState().showToast(String(e)));
  };

  return (
    <aside className="trash-peek" aria-label={`Peek inside ${active?.name ?? item.name}`}>
      <div className="trash-peek-head">
        <FileIcon kind={kindOf(active?.name ?? item.name, active?.isDir ?? item.isDir)} name={active?.name ?? item.name} size={22} />
        <div className="trash-peek-title">
          <div className="trash-peek-name" title={active?.name ?? item.name}>{active?.name ?? item.name}</div>
          <div className="trash-peek-origin muted" title={origFull}>{origFull}</div>
        </div>
        <button className="trash-icon-btn" onClick={onClose} title="Close peek pane (Space)" aria-label="Close peek pane">
          <Icon name="close" size={14} />
        </button>
      </div>

      <div className="trash-peek-meta">
        <span className="trash-chip-muted">{trashItemType(item)}</span>
        <span className="trash-chip-muted">{item.size != null ? formatSize(item.size) : item.entries != null ? `${formatCount(item.entries)} items` : "Unknown size"}</span>
        {item.deleted != null && (
          <span className="trash-chip-muted" title={formatDate(item.deleted * 1000)}>
            Deleted {formatRelativeDeleted(item.deleted)}
          </span>
        )}
      </div>

      <div className="trash-peek-toolbar">
        <div className="trash-peek-tabs" role="tablist" aria-label="Peek mode">
          {(["preview", "text", "hex", "details"] as PeekTab[]).map((t) => (
            <button
              key={t}
              role="tab"
              aria-selected={tab === t}
              className="trash-peek-tab"
              data-active={tab === t || undefined}
              disabled={t !== "preview" && t !== "details" && !!active?.isDir}
              onClick={() => setTab(t)}
            >
              {t === "preview" ? "Peek" : t === "text" ? "Text" : t === "hex" ? "Hex" : "Details"}
            </button>
          ))}
        </div>
        <div className="trash-peek-quick">
          {active && !active.isDir && (
            <button className="trash-icon-btn" onClick={() => (drill.length > 0 ? useStore.getState().openViewer(active.path) : onViewer(item))} title="Open in full viewer">
              <Icon name="popout" size={13} />
            </button>
          )}
          {!item.isDir && (tab === "preview" || tab === "text") && peek.isText && textPreview && (
            <button className="trash-icon-btn" onClick={() => copyText(textPreview, "preview text")} title="Copy preview text">
              <Icon name="copy" size={13} />
            </button>
          )}
        </div>
      </div>

      {drill.length > 0 && (
        <div className="trash-peek-crumb">
          <button className="trash-crumb-btn" onClick={() => setDrill((d) => d.slice(0, -1))} title="Back">
            <Icon name="back" size={12} /> Back
          </button>
          <span className="trash-crumb-path muted" title={drill.map((x) => x.name).join(" / ")}>
            {item.name} / {drill.map((x) => x.name).join(" / ")}
          </span>
        </div>
      )}

      <div className="trash-peek-body">
        {tab === "details" ? (
          <dl className="trash-details-list">
            <dt>Original name</dt>
            <dd>{item.name}</dd>
            <dt>Original location</dt>
            <dd className="trash-detail-path">
              <span>{item.originalParent ?? "Unknown"}</span>
              {item.originalParent && (
                <button className="trash-icon-btn" onClick={() => copyText(origFull, "original path")} title="Copy original path">
                  <Icon name="copy" size={12} />
                </button>
              )}
            </dd>
            <dt>Type</dt>
            <dd>{trashItemType(item)}</dd>
            <dt>Size</dt>
            <dd>{item.size != null ? `${formatSize(item.size)} (${item.size.toLocaleString()} bytes)` : item.entries != null ? `${formatCount(item.entries)} items` : "Unknown"}</dd>
            <dt>Date deleted</dt>
            <dd>{item.deleted ? `${formatDate(item.deleted * 1000)} (${formatRelativeDeleted(item.deleted)})` : "Unknown"}</dd>
            {item.path && (
              <>
                <dt>Stored in bin</dt>
                <dd className="trash-detail-path">
                  <span title={item.path}>{item.path}</span>
                  <button className="trash-icon-btn" onClick={() => copyText(item.path!, "bin path")} title="Copy bin path">
                    <Icon name="copy" size={12} />
                  </button>
                </dd>
              </>
            )}
          </dl>
        ) : peek.loading ? (
          <div className="trash-peek-status muted">Reading without restoring…</div>
        ) : peek.error ? (
          <div className="trash-peek-status trash-peek-error">{peek.error}</div>
        ) : active?.isDir && peek.dirEntries ? (
          peek.dirEntries.length === 0 ? (
            <div className="trash-peek-status muted">This deleted folder is empty.</div>
          ) : (
            <div className="trash-dir-list" role="list" aria-label={`Contents of ${active.name}`}>
              {peek.dirEntries.map((e) => (
                <button
                  key={e.name}
                  className="trash-dir-item"
                  role="listitem"
                  onClick={() => setDrill((d) => [...d, { path: joinPath(active.path, e.name), name: e.name, isDir: e.isDir }])}
                  title={e.isDir ? `Peek inside folder ${e.name}` : `Peek inside ${e.name}`}
                >
                  <FileIcon kind={kindOf(e.name, e.isDir)} name={e.name} size={15} />
                  <span className="trash-dir-name">{e.name}</span>
                  <span className="trash-dir-size muted">{e.isDir ? "Folder" : formatSize(e.size)}</span>
                  <Icon name="chevron" size={11} />
                </button>
              ))}
            </div>
          )
        ) : peek.mediaUrl && peek.mediaKind === "image" ? (
          <div className="trash-media-frame">
            <img src={peek.mediaUrl} alt={active?.name ?? item.name} />
          </div>
        ) : peek.mediaUrl && peek.mediaKind === "video" ? (
          <div className="trash-media-frame">
            <video src={peek.mediaUrl} controls preload="metadata" />
          </div>
        ) : peek.mediaUrl && peek.mediaKind === "audio" ? (
          <div className="trash-media-frame trash-media-audio">
            <FileIcon kind="audio" name={active?.name ?? item.name} size={44} />
            <audio src={peek.mediaUrl} controls preload="metadata" />
          </div>
        ) : peek.mediaUrl && (peek.mediaKind === "pdf" || peek.mediaKind === "html") ? (
          <iframe className="trash-media-pdf" src={peek.mediaUrl} sandbox="" title={`Preview of ${active?.name ?? item.name}`} />
        ) : peek.mediaTooLarge ? (
          <div className="trash-peek-status muted">
            <p>This file ({formatSize(peek.size)}) is too large for inline media preview.</p>
            <button onClick={() => setTab("hex")}>Inspect bytes in Hex</button>
          </div>
        ) : tab === "hex" || (tab === "preview" && !peek.isText) ? (
          peek.bytes && peek.bytes.length === 0 ? (
            <div className="trash-peek-status muted">Empty file (0 bytes).</div>
          ) : (
            <div className="trash-hex-wrap">
              {tab === "preview" && !peek.isText && <div className="trash-peek-banner">Binary file — showing first {formatSize(Math.min(peek.bytes?.length ?? 0, PEEK_HEX_BYTES))} in hex</div>}
              <pre className="trash-hex" aria-label="Hex preview">
                {hexRows.map((row) => (
                  <div key={row.offset} className="trash-hex-row">
                    <span className="trash-hex-off">{row.offset}</span>
                    <span className="trash-hex-bytes">{row.bytes.join(" ")}</span>
                    <span className="trash-hex-ascii">{row.text}</span>
                  </div>
                ))}
              </pre>
            </div>
          )
        ) : peek.bytes && peek.bytes.length === 0 ? (
          <div className="trash-peek-status muted">Empty file (0 bytes).</div>
        ) : (
          <div className="trash-text-wrap">
            {peek.truncated && (
              <div className="trash-peek-banner">
                Showing first {formatSize(PEEK_TEXT_BYTES)} of {formatSize(peek.size)}.
              </div>
            )}
            <pre className="trash-text" aria-label="Text preview">{textPreview}</pre>
          </div>
        )}
      </div>

      <div className="trash-peek-foot">
        {canRestore && (
          <button className="primary" disabled={busy} onClick={() => onRestore(item)}>
            <Icon name="undo" size={13} /> Put back
          </button>
        )}
        <button disabled={busy || !item.path} onClick={() => onOpen(item)}>
          {item.isDir ? <Icon name="folderOpen" size={13} /> : <Icon name="popout" size={13} />}
          {item.isDir ? "Browse" : "Open"}
        </button>
        <button disabled={busy || !item.path} onClick={() => onCopyOut(item)}>
          <Icon name="copy" size={13} /> Copy to…
        </button>
        <button className="trash-btn-danger" disabled={busy} onClick={() => onPurge(item)} title="Delete permanently">
          <Icon name="trash" size={13} /> Delete
        </button>
      </div>
    </aside>
  );
}

export function TrashView() {
  const os = useStore((s) => s.info?.os);
  const label = trashLabel(os);
  const [bin, setBin] = useState<Bin | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [order, setOrder] = useState<{ by: TrashOrder; asc: boolean }>({ by: "deleted", asc: false });
  const [query, setQuery] = useState("");
  const [typeFilter, setTypeFilter] = useState<TrashTypeFilter>("all");
  const [peekOpen, setPeekOpen] = useState(true);
  const [busy, setBusy] = useState(false);
  const anchor = useRef<string | null>(null);
  const filterRef = useRef<HTMLInputElement>(null);
  const loadSeq = useRef(0);
  const inFlightDelete = useRef<Set<string>>(new Set());
  const [menu, setMenu] = useState<MenuState | null>(null);
  const doublePress = useMemo(() => createDoublePressTracker(), []);
  const refreshedAt = useStore((s) => s.refreshedAt);

  const load = useCallback(async () => {
    const seq = ++loadSeq.current;
    setLoading(true);
    try {
      const b = await api.trashList();
      if (seq !== loadSeq.current) return;
      // Never resurrect items that are currently being deleted in-flight.
      const filtered = inFlightDelete.current.size > 0 ? withoutTrashIds(b.items, inFlightDelete.current) : b.items;
      setBin({ ...b, items: filtered });
      setError(null);
      setPicked((p) => new Set([...p].filter((id) => filtered.some((i) => i.id === id))));
    } catch (e) {
      if (seq !== loadSeq.current) return;
      setError(String(e));
    } finally {
      if (seq === loadSeq.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, refreshedAt]);

  useEffect(() => {
    const again = () => {
      if (!document.hidden) void load();
    };
    window.addEventListener("focus", again);
    return () => window.removeEventListener("focus", again);
  }, [load]);

  const allItems = bin?.items ?? [];
  const filteredItems = useMemo(() => filterTrashItems(allItems, query, typeFilter), [allItems, query, typeFilter]);
  const items = useMemo(() => sortTrashItems(filteredItems, order.by, order.asc), [filteredItems, order]);

  const chosen = useMemo(() => items.filter((i) => picked.has(i.id)), [items, picked]);
  const peekItem = chosen.length === 1 ? chosen[0] : null;
  const canRestore = !!bin?.canRestore;

  const totalBytes = useMemo(() => allItems.reduce((n, i) => n + (i.size ?? 0), 0), [allItems]);
  const chosenBytes = useMemo(() => chosen.reduce((n, i) => n + (i.size ?? 0), 0), [chosen]);
  const folderCount = useMemo(() => allItems.filter((i) => i.isDir).length, [allItems]);
  const fileCount = allItems.length - folderCount;

  const click = (e: React.MouseEvent, item: BinItem) => {
    if (e.shiftKey && anchor.current) {
      const a = items.findIndex((i) => i.id === anchor.current);
      const b = items.findIndex((i) => i.id === item.id);
      if (a >= 0 && b >= 0) {
        const [from, to] = a < b ? [a, b] : [b, a];
        setPicked(new Set(items.slice(from, to + 1).map((i) => i.id)));
        return;
      }
    }
    anchor.current = item.id;
    if (e.ctrlKey || e.metaKey) {
      setPicked((p) => {
        const next = new Set(p);
        if (!next.delete(item.id)) next.add(item.id);
        return next;
      });
    } else {
      setPicked(new Set([item.id]));
    }
  };

  const restoreList = async (targets: BinItem[]) => {
    if (!targets.length) return;
    const targetIds = new Set(targets.map((i) => i.id));
    const parents = [...new Set(targets.map((i) => i.originalParent).filter((p): p is string => !!p))];
    const previous = bin;
    // Optimistically remove right away so the UI responds instantaneously.
    for (const id of targetIds) inFlightDelete.current.add(id);
    setBin((b) => (b ? { ...b, items: withoutTrashIds(b.items, targetIds) } : b));
    setPicked((p) => new Set([...p].filter((id) => !targetIds.has(id))));
    setBusy(true);
    try {
      const n = await api.trashRestore(targets.map((i) => i.id), parents);
      useStore.getState().bumpDirs(parents);
      if (n < targets.length) {
        useStore.getState().showToast(`Put back ${n} of ${targets.length} items; some were no longer in the ${label}.`);
      } else {
        useStore.getState().showToast(targets.length === 1 ? `Put back ${targets[0].name}` : `Put back ${targets.length} items`);
      }
    } catch (e) {
      if (previous) setBin(previous);
      useStore.getState().showToast(String(e));
    } finally {
      for (const id of targetIds) inFlightDelete.current.delete(id);
      setBusy(false);
      await load();
    }
  };

  const purgeList = async (targets: BinItem[]) => {
    if (!targets.length) return;
    const r = await ask({
      title: "Delete permanently",
      message:
        targets.length === 1
          ? `Delete "${targets[0].name}" for good? It cannot be brought back.`
          : `Delete these ${formatCount(targets.length)} items for good? They cannot be brought back.`,
      buttons: [
        { id: "ok", label: "Delete permanently", primary: true },
        { id: "cancel", label: "Cancel" },
      ],
    });
    if (r?.button !== "ok") return;
    if (!(await confirmDeletePassword(targets.length === 1 ? targets[0].name : `${targets.length} items`))) return;

    const targetIds = new Set(targets.map((i) => i.id));
    const previous = bin;
    // Optimistically remove immediately — backend direct `$R`/`$I` removal completes in milliseconds.
    for (const id of targetIds) inFlightDelete.current.add(id);
    setBin((b) => (b ? { ...b, items: withoutTrashIds(b.items, targetIds) } : b));
    setPicked((p) => new Set([...p].filter((id) => !targetIds.has(id))));
    setBusy(true);
    try {
      const deleted = await api.trashPurge(targets.map((i) => i.id));
      if (deleted === 0) {
        if (previous) setBin(previous);
        useStore.getState().showToast(`Could not delete the selected items from the ${label}.`);
      } else if (deleted < targets.length) {
        useStore.getState().showToast(`Deleted ${formatCount(deleted)} of ${formatCount(targets.length)} items; refreshing ${label}.`);
      } else {
        useStore.getState().showToast(deleted === 1 ? `Deleted ${targets[0].name}` : `Deleted ${formatCount(deleted)} items`);
      }
    } catch (e) {
      if (previous) setBin(previous);
      useStore.getState().showToast(String(e));
    } finally {
      for (const id of targetIds) inFlightDelete.current.delete(id);
      setBusy(false);
      await load();
    }
  };

  const emptyBin = async () => {
    if (!allItems.length) return;
    const r = await ask({
      title: `Empty the ${label}`,
      message: `Delete all ${formatCount(allItems.length)} items${totalBytes ? ` (${formatSize(totalBytes)})` : ""} in the ${label} for good? They cannot be brought back.`,
      buttons: [
        { id: "ok", label: `Empty the ${label}`, primary: true },
        { id: "cancel", label: "Cancel" },
      ],
    });
    if (r?.button !== "ok") return;
    if (!(await confirmDeletePassword(`everything in the ${label}`))) return;

    const allIds = new Set(allItems.map((i) => i.id));
    const previous = bin;
    for (const id of allIds) inFlightDelete.current.add(id);
    setBin((b) => (b ? { ...b, items: [] } : b));
    setPicked(new Set());
    setBusy(true);
    try {
      await api.trashEmpty();
      useStore.getState().showToast(`The ${label} is empty`);
    } catch (e) {
      if (previous) setBin(previous);
      useStore.getState().showToast(String(e));
    } finally {
      for (const id of allIds) inFlightDelete.current.delete(id);
      setBusy(false);
      await load();
    }
  };

  const open = (i: BinItem) => {
    if (!i.path) return void useStore.getState().showToast("This item cannot be opened from here. Put it back, or copy it out.");
    if (i.isDir) useStore.getState().navigate(i.path);
    else void openFile(i.path);
  };

  const preview = (i: BinItem) => {
    if (i.path && !i.isDir) {
      useStore.getState().openViewer(i.path, { siblings: items.filter((x) => x.path && !x.isDir).map((x) => x.path!) });
    }
  };

  const copyOut = async (list: BinItem[]) => {
    const paths = list.map((i) => i.path).filter((p): p is string => !!p);
    if (!paths.length) return void useStore.getState().showToast("These items cannot be copied from here. Put them back instead.");
    const to = await pickFolder("Copy to which folder?");
    if (!to) return;
    await useStore.getState().startTransfer(paths, to, "copy");
  };

  const head = (by: TrashOrder, text: string, className?: string) => (
    <button
      className={`trash-th ${className ?? ""}`}
      data-active={order.by === by || undefined}
      onClick={() => setOrder((o) => (o.by === by ? { by, asc: !o.asc } : { by, asc: by === "name" || by === "from" || by === "type" }))}
    >
      {text}
      {order.by === by && <span aria-hidden> {order.asc ? "▲" : "▼"}</span>}
    </button>
  );

  const moveSelection = (delta: number) => {
    if (!items.length) return;
    const currentId = chosen.length ? chosen[chosen.length - 1].id : anchor.current;
    const idx = currentId ? items.findIndex((i) => i.id === currentId) : -1;
    const nextIdx = idx < 0 ? 0 : Math.max(0, Math.min(items.length - 1, idx + delta));
    const nextItem = items[nextIdx];
    anchor.current = nextItem.id;
    setPicked(new Set([nextItem.id]));
  };

  return (
    <div
      className="page trash-view"
      tabIndex={-1}
      onKeyDown={(e) => {
        const inInput = (e.target as HTMLElement | null)?.tagName === "INPUT";
        if (e.key === "f" && (e.ctrlKey || e.metaKey)) {
          e.preventDefault();
          filterRef.current?.focus();
          return;
        }
        if (e.key === "F5" || (e.key.toLowerCase() === "r" && (e.ctrlKey || e.metaKey))) {
          e.preventDefault();
          void load();
          return;
        }
        if (inInput) return;
        if (e.key === "Delete" && chosen.length) void purgeList(chosen);
        else if (e.key === "Enter" && chosen.length === 1) open(chosen[0]);
        else if (e.key === " " && chosen.length === 1) {
          e.preventDefault();
          setPeekOpen((openState) => !openState);
        } else if (e.key === "ArrowDown") {
          e.preventDefault();
          moveSelection(1);
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          moveSelection(-1);
        } else if (e.key.toLowerCase() === "a" && (e.ctrlKey || e.metaKey)) {
          e.preventDefault();
          setPicked(new Set(items.map((i) => i.id)));
        }
      }}
    >
      <div className="trash-hero">
        <div className="trash-hero-left">
          <div className="trash-hero-icon" aria-hidden>
            <Icon name="trash" size={20} />
          </div>
          <div>
            <h2 className="trash-title">{label}</h2>
            <p className="trash-subtitle muted">
              {bin
                ? chosen.length > 0
                  ? `${formatCount(chosen.length)} selected${chosenBytes ? ` (${formatSize(chosenBytes)})` : ""} · ${formatCount(allItems.length)} total${totalBytes ? ` (${formatSize(totalBytes)})` : ""}`
                  : `${formatCount(allItems.length)} ${allItems.length === 1 ? "item" : "items"}${totalBytes ? ` · ${formatSize(totalBytes)}` : ""}`
                : "Reading…"}
            </p>
          </div>
        </div>
        <div className="trash-hero-right">
          <button
            className="trash-btn"
            data-active={peekOpen || undefined}
            onClick={() => setPeekOpen((v) => !v)}
            title="Toggle side-by-side Peek pane (Space)"
          >
            <Icon name="details" size={13} /> Peek
          </button>
          <button className="trash-btn" disabled={busy || loading} onClick={() => void load()} title="Refresh list (F5)">
            <span className={loading ? "trash-spin" : undefined}><Icon name="refresh" size={13} /></span> Refresh
          </button>
          <button className="trash-btn trash-btn-danger-outline" disabled={busy || !allItems.length} onClick={() => void emptyBin()}>
            <Icon name="trash" size={13} /> Empty {label}
          </button>
        </div>
      </div>

      <div className="trash-toolbar">
        <div className="trash-search-wrap">
          <Icon name="search" size={13} />
          <input
            ref={filterRef}
            className="trash-search"
            type="text"
            placeholder="Filter by name, original path, or type… (Ctrl+F)"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            aria-label={`Filter ${label}`}
          />
          {query && (
            <button className="trash-icon-btn" onClick={() => setQuery("")} title="Clear filter" aria-label="Clear filter">
              <Icon name="close" size={12} />
            </button>
          )}
        </div>

        <div className="trash-filter-chips" role="group" aria-label="Item type filter">
          {(
            [
              ["all", `All ${allItems.length}`],
              ["files", `Files ${fileCount}`],
              ["folders", `Folders ${folderCount}`],
            ] as [TrashTypeFilter, string][]
          ).map(([id, text]) => (
            <button
              key={id}
              className="trash-filter-chip"
              data-active={typeFilter === id || undefined}
              onClick={() => setTypeFilter(id)}
            >
              {text}
            </button>
          ))}
        </div>

        <div className="trash-toolbar-sep" />

        <div className="trash-actions">
          {canRestore && (
            <button className="primary trash-btn" disabled={busy || !chosen.length} onClick={() => void restoreList(chosen)} title="Put the selected items back where they were deleted from">
              <Icon name="undo" size={13} /> Put back{chosen.length > 1 ? ` (${chosen.length})` : ""}
            </button>
          )}
          <button className="trash-btn" disabled={busy || !chosen.some((i) => i.path)} onClick={() => void copyOut(chosen)} title="Copy the selected items to a folder without restoring">
            <Icon name="copy" size={13} /> Copy to…
          </button>
          <button className="trash-btn trash-btn-danger" disabled={busy || !chosen.length} onClick={() => void purgeList(chosen)} title="Delete the selected items permanently (Del)">
            <Icon name="trash" size={13} /> Delete{chosen.length > 1 ? ` (${chosen.length})` : ""}
          </button>
        </div>
      </div>

      {!canRestore && bin && allItems.length > 0 && (
        <p className="muted trash-note">Items cannot be put back from here on this system. Peek inside any item, copy it out with Copy to…, or use Put Back in Finder.</p>
      )}

      {menu && <ContextMenu menu={menu} onClose={() => setMenu(null)} />}

      <div className="trash-workspace" data-peek={peekOpen && !!peekItem ? "open" : undefined}>
        <div className="trash-list-pane">
          {error && <div className="empty-state" data-error>{error}</div>}
          {bin && !error && allItems.length === 0 && (
            <div className="trash-empty">
              <div className="trash-empty-icon" aria-hidden>
                <Icon name="trash" size={32} />
              </div>
              <h3>The {label} is empty</h3>
              <p className="muted">Deleted files and folders show up here so you can peek inside before deleting permanently.</p>
            </div>
          )}
          {bin && !error && allItems.length > 0 && items.length === 0 && (
            <div className="trash-empty">
              <h3>No matching items</h3>
              <p className="muted">Nothing in the {label} matches your current filter.</p>
              <button className="trash-btn" onClick={() => { setQuery(""); setTypeFilter("all"); }}>
                Clear filter
              </button>
            </div>
          )}
          {items.length > 0 && (
            <div className="trash-table" role="grid" aria-label={label} aria-multiselectable>
              <div className="trash-row trash-header" role="row">
                {head("name", "Name")}
                {head("from", "Original location")}
                {head("type", "Type")}
                {head("deleted", "Deleted")}
                {head("size", "Size", "trash-size-head")}
              </div>
              {items.map((i) => {
                const selected = picked.has(i.id);
                return (
                  <div
                    key={i.id}
                    role="row"
                    className="trash-row"
                    aria-selected={selected}
                    data-selected={selected || undefined}
                    onMouseDown={(e) => {
                      if (doublePress.onMouseDown(e, i.id)) {
                        e.preventDefault();
                        open(i);
                      }
                    }}
                    onClick={(e) => click(e, i)}
                    onDoubleClick={() => doublePress.shouldRunDoubleClick(i.id) && open(i)}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      const now = selected ? chosen : [i];
                      if (!selected) setPicked(new Set([i.id]));
                      const one = now.length === 1 ? now[0] : null;
                      setMenu({
                        x: e.clientX,
                        y: e.clientY,
                        items: [
                          ...(one
                            ? [
                                {
                                  id: "peek",
                                  label: peekOpen && selected ? "Close peek" : "Peek inside",
                                  icon: "details" as const,
                                  run: () => {
                                    setPicked(new Set([one.id]));
                                    setPeekOpen((v) => (selected ? !v : true));
                                  },
                                },
                                { id: "open", label: one.isDir ? "Open folder" : "Open", disabled: !one.path, run: () => open(one) },
                              ]
                            : []),
                          ...(one && !one.isDir ? [{ id: "preview", label: "Open in full viewer", disabled: !one.path, run: () => preview(one) }] : []),
                          { id: "copy", label: "Copy to…", disabled: !now.some((x) => x.path), run: () => void copyOut(now) },
                          ...(canRestore ? [{ id: "restore", label: "Put back", icon: "undo" as const, separatorBefore: true, run: () => void restoreList(now) }] : []),
                          { id: "purge", label: "Delete permanently", icon: "trash", separatorBefore: !canRestore, run: () => void purgeList(now) },
                        ],
                      });
                    }}
                  >
                    <span className="trash-name" role="gridcell" title={i.name}>
                      <FileIcon kind={kindOf(i.name, i.isDir)} name={i.name} size={16} />
                      <span className="trash-name-text">{i.name}</span>
                      <span className="trash-row-actions" onClick={(e) => e.stopPropagation()} onDoubleClick={(e) => e.stopPropagation()}>
                        <button
                          className="trash-icon-btn"
                          title="Peek inside without restoring"
                          onClick={() => {
                            setPicked(new Set([i.id]));
                            setPeekOpen(true);
                          }}
                        >
                          <Icon name="details" size={12} />
                        </button>
                        {canRestore && (
                          <button className="trash-icon-btn" title="Put back" onClick={() => void restoreList([i])}>
                            <Icon name="undo" size={12} />
                          </button>
                        )}
                        <button className="trash-icon-btn trash-icon-danger" title="Delete permanently" onClick={() => void purgeList([i])}>
                          <Icon name="trash" size={12} />
                        </button>
                      </span>
                    </span>
                    <span className="trash-from muted" role="gridcell" title={i.originalParent ?? ""}>{i.originalParent ?? "—"}</span>
                    <span className="trash-type muted" role="gridcell">{trashItemType(i)}</span>
                    <span className="trash-date muted" role="gridcell" title={i.deleted ? formatDate(i.deleted * 1000) : ""}>
                      {i.deleted ? formatRelativeDeleted(i.deleted) : ""}
                    </span>
                    <span className="muted trash-size" role="gridcell">
                      {i.size != null ? formatSize(i.size) : i.entries != null ? `${formatCount(i.entries)} items` : ""}
                    </span>
                  </div>
                );
              })}
            </div>
          )}
        </div>

        {peekOpen && peekItem && (
          <TrashPeekPane
            item={peekItem}
            canRestore={canRestore}
            busy={busy}
            onClose={() => setPeekOpen(false)}
            onRestore={(it) => void restoreList([it])}
            onPurge={(it) => void purgeList([it])}
            onOpen={open}
            onViewer={preview}
            onCopyOut={(it) => void copyOut([it])}
          />
        )}
      </div>
    </div>
  );
}
