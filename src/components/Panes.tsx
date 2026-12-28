// Two more ways to look at folders, added next to the normal view and off by default:
//  - a second pane beside the file list (Total Commander style: copy and move between the two panes),
//  - Miller columns (OneCommander / Finder style: one column per folder level, a preview at the end).

import { commandsFor } from "../settings/keys";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type FileEntry } from "../api";
import { openFile, tabTitle, thisPcLabel, useStore } from "../store";
import { baseName, dirKey, isAppLocation, isArchiveLoc, isRemote, joinPath, parentPath } from "../util/path";
import { formatDate, formatSize } from "../util/format";
import { AddressBreadcrumbs, buildBreadcrumbs } from "./AddressBreadcrumbs";
import { FileIcon, Icon } from "./Icons";
import { Thumb } from "./Thumb";
import { createDoublePressTracker, resolveFolderOpenClicks } from "../util/doublePress";
import { adv } from "../settings/advanced";
import { PaneTabs } from "./PaneTabs";
import { FileView } from "./FileView";
import { cyclePane, focusPane, navigatePane, openPaneTab, otherPane, stepPane, useSplit } from "../split/state";
import {
  attributeDeviceError,
  disconnectedBannerCopy,
  disconnectedDeviceForPath,
  looksLikeDisconnectErrorText,
} from "../util/deviceConnection";

/** The folders from the top down to `path`: C:\, C:\a, C:\a\b. */
export function ancestors(path: string): string[] {
  const out: string[] = [];
  let cur: string | null = path;
  while (cur) {
    out.unshift(cur);
    const up: string | null = parentPath(cur);
    if (!up || up === cur) break;
    cur = up;
  }
  return out;
}

const byName = (a: FileEntry, b: FileEntry) => (a.isDir === b.isDir ? a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" }) : a.isDir ? -1 : 1);

function useFolder(path: string | null) {
  const key = path ? dirKey(path) : "";
  const version = useStore((s) => (key ? s.dirVersion[key] ?? 0 : 0));
  const forceVersion = useStore((s) => (key ? s.dirForceVersion[key] ?? 0 : 0));
  const dirPatch = useStore((s) => (key ? s.dirPatch[key] : undefined));
  const hidden = useStore((s) => s.settings?.general.showHidden ?? false);
  const devices = useStore((s) => s.devices);
  const drives = useStore((s) => s.drives);
  const os = useStore((s) => s.info?.os);
  const devicesLoaded = useStore((s) => s.devicesLoaded);
  const drivesLoaded = useStore((s) => s.drivesLoaded);
  const snap = { devices, drives, os, devicesLoaded, drivesLoaded };
  const dis = disconnectedDeviceForPath(path, snap);
  const [entries, setEntries] = useState<FileEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const seenForce = useRef<Record<string, number>>({});
  useEffect(() => {
    if (!path) return;
    let alive = true;
    const force = forceVersion > (seenForce.current[key] ?? 0);
    seenForce.current[key] = forceVersion;
    setError(null);
    api
      .listDir(path, undefined, force)
      .then((l) => alive && setEntries(l.entries.filter((e) => hidden || !e.isHidden).sort(byName)))
      .catch((e) => {
        const msg = String(e).replace(/^Error: /, "");
        if (looksLikeDisconnectErrorText(msg)) useStore.getState().refreshDrives();
        if (alive) {
          setEntries([]);
          setError(attributeDeviceError(msg, [path], snap, "open this folder"));
        }
      });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path, key, version, hidden, dis?.root]);

  useEffect(() => {
    if (!path || !dirPatch || dirKey(dirPatch.listing.path) !== key) return;
    setEntries(dirPatch.listing.entries.filter((e) => hidden || !e.isHidden).sort(byName));
  }, [dirPatch, path, key, hidden]);
  return { entries, error, loading: !!path && entries === null, disconnected: dis };
}

// ---- The extra panes ----------------------------------------------------------------------------------

/** Reusable individual navigation bar rendered inside each split pane when `split.navBarMode === "perPane"`. */
export function PaneNavBar({
  slot,
  resetKey,
  path,
  displayPath,
  canBack,
  canForward,
  canUp,
  onBack,
  onForward,
  onUp,
  onNavigate,
  onSync,
}: {
  slot: number;
  resetKey?: string;
  path: string;
  displayPath?: string;
  canBack: boolean;
  canForward: boolean;
  canUp: boolean;
  onBack: () => void;
  onForward: () => void;
  onUp: () => void;
  onNavigate: (path: string) => void;
  onSync?: () => void;
}) {
  const shown = displayPath ?? path;
  const [editing, setEditing] = useState(false);
  const [typed, setTyped] = useState(shown);
  const drives = useStore((s) => s.drives);
  const devices = useStore((s) => s.devices);
  const devicesLoaded = useStore((s) => s.devicesLoaded);
  const drivesLoaded = useStore((s) => s.drivesLoaded);
  const info = useStore((s) => s.info);
  const appearance = useStore((s) => s.settings?.appearance);
  const deviceSnap = { devices, drives, os: info?.os, devicesLoaded, drivesLoaded };
  const trail = useMemo(
    () =>
      buildBreadcrumbs({
        location: path,
        drives,
        appearance,
        thisPcLabel: thisPcLabel(info?.os),
        titleFor: tabTitle,
      }),
    [path, drives, info?.os, appearance],
  );

  useEffect(() => {
    setTyped(shown);
    setEditing(false);
  }, [resetKey, path, shown]);

  useEffect(() => {
    const onFocusAddr = (e: Event) => {
      if ((e as CustomEvent<number>).detail === slot) setEditing(true);
    };
    window.addEventListener("fast:focus-pane-address", onFocusAddr);
    return () => window.removeEventListener("fast:focus-pane-address", onFocusAddr);
  }, [slot]);

  const handleCrumb = (dest: string) => {
    if (slot > 0 && (isAppLocation(dest) || isRemote(dest) || isArchiveLoc(dest))) {
      focusPane(0);
      useStore.getState().navigate(dest);
    } else {
      onNavigate(dest);
    }
  };

  return (
    <div className="second-pane-bar" data-pane-nav={slot}>
      <button className="icon-button" aria-label="Back" title="Back (Alt+Left)" disabled={!canBack} onClick={onBack}><Icon name="back" size={14} /></button>
      <button className="icon-button" aria-label="Forward" title="Forward (Alt+Right)" disabled={!canForward} onClick={onForward}><Icon name="forward" size={14} /></button>
      <button className="icon-button" aria-label="Up one level" title="Up (Backspace)" disabled={!canUp} onClick={onUp}><Icon name="up" size={14} /></button>
      <div
        className="address-bar second-pane-address"
        data-editing={editing || undefined}
        title={editing ? undefined : "Click empty space or press Ctrl+L to type a path"}
        onMouseDown={(e) => {
          if (!editing && e.button === 0 && !(e.target as HTMLElement).closest(".crumb")) {
            e.preventDefault();
            setEditing(true);
          }
        }}
      >
        {editing ? (
          <input
            className="address-input second-pane-path"
            data-pane-path={slot}
            aria-label={`Folder of pane ${slot + 1}`}
            autoFocus
            value={typed}
            spellCheck={false}
            onFocus={(e) => e.target.select()}
            onBlur={() => setEditing(false)}
            onChange={(e) => setTyped(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.stopPropagation();
                const next = typed.trim();
                if (next) onNavigate(next);
                setEditing(false);
              } else if (e.key === "Escape") {
                e.stopPropagation();
                setTyped(shown);
                setEditing(false);
              } else {
                e.stopPropagation();
              }
            }}
          />
        ) : (
          <AddressBreadcrumbs
            trail={trail}
            deviceSnap={deviceSnap}
            onNavigate={handleCrumb}
            scrollToEndKey={`${resetKey ?? ""}:${path}`}
          />
        )}
      </div>
      {onSync && (
        <button className="icon-button" aria-label="Show the folder of the main file list" title="Same folder as the main file list" onClick={onSync}>=</button>
      )}
    </div>
  );
}

/** An extra pane of the split view (slot 1 to 7) with full FileView parity (virtualization, view modes, thumbnails, copy/cut/paste, rename, drag-and-drop, context menus). */
export function SplitPane({ slot, leftFolder }: { slot: number; leftFolder: string }) {
  const tab = useSplit((s) => {
    const p = s.panes[slot];
    return p ? (p.tabs.find((t) => t.id === p.active) ?? p.tabs[0]) : undefined;
  });
  const navBarMode = useStore((s) => adv<string>(s.settings, "split.navBarMode"));
  const path = tab?.path ?? leftFolder;
  const tabId = tab?.id ?? "";
  const root = useRef<HTMLDivElement>(null);
  const store = useStore.getState;

  const go = useCallback((p: string) => navigatePane(slot, p), [slot]);
  const up = () => {
    const p = parentPath(path);
    if (p) go(p);
  };

  // "The other pane" is the one that had the focus before this one (the normal file list to begin with).
  const target = () => otherPane(slot, leftFolder);
  const transfer = (op: "copy" | "move", from: "this" | "main") => {
    const other = target();
    const sel = store().selection;
    const sources = from === "this" ? sel : sel;
    const dest = from === "this" ? other.path : path;
    if (!sources.length) {
      store().showToast(from === "this" ? "Select something in this pane first." : "Select something in the other pane first.");
      return;
    }
    void store().startTransfer(sources, dest, op);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if ((e.target as HTMLElement).tagName === "INPUT") return;
    const cmds = commandsFor(useStore.getState().settings, e.nativeEvent);
    const is = (id: string) => cmds.includes(id);
    if (is("copyToOtherPane")) transfer("copy", "this");
    else if (is("moveToOtherPane")) transfer("move", "this");
    else if (is("nextPane")) cyclePane(slot, 1);
    else if (is("prevPane")) cyclePane(slot, -1);
    else if (is("back")) stepPane(slot, -1);
    else if (is("forward")) stepPane(slot, 1);
    else return;
    e.preventDefault();
    e.stopPropagation();
    e.nativeEvent.stopImmediatePropagation();
  };

  return (
    <div
      ref={root}
      className="second-pane"
      tabIndex={-1}
      data-split-pane={slot}
      onKeyDown={onKeyDown}
      onFocusCapture={() => focusPane(slot)}
      onMouseDownCapture={() => focusPane(slot)}
      aria-label={`Pane ${slot + 1}`}
    >
      <PaneTabs slot={slot} />
      {navBarMode === "perPane" && (
        <PaneNavBar
          slot={slot}
          resetKey={tabId}
          path={path}
          canBack={!!tab?.back.length}
          canForward={!!tab?.fwd.length}
          canUp={!!parentPath(path)}
          onBack={() => stepPane(slot, -1)}
          onForward={() => stepPane(slot, 1)}
          onUp={up}
          onNavigate={go}
          onSync={() => go(leftFolder)}
        />
      )}
      <div className="second-pane-actions">
        <button title="Copy selected items into this pane's folder" onClick={() => transfer("copy", "main")}>← Copy</button>
        <button title="Move selected items into this pane's folder" onClick={() => transfer("move", "main")}>← Move</button>
        <span className="grow" />
        <button title="Copy this pane's selection to the other pane (F5)" onClick={() => transfer("copy", "this")}>Copy →</button>
        <button title="Move this pane's selection to the other pane (F6)" onClick={() => transfer("move", "this")}>Move →</button>
      </div>
      <div className="second-pane-body" data-drop="folder" data-drop-path={path}>
        <FileView
          path={path}
          paneSlot={slot}
          paneTabId={tabId}
          paneHistoryIndex={tab?.back.length ?? 0}
          onPaneNavigate={go}
          onPaneNewTab={(p) => openPaneTab(slot, p)}
        />
      </div>
    </div>
  );
}

// ---- Miller columns -------------------------------------------------------------------------------------------

/** Deduplicates Miller column paths while keeping hierarchy order intact. */
export function dedupeMillerCols(base: string[], deeper: string[]): string[] {
  const seen = new Set(base);
  const out = [...base];
  for (const p of deeper) {
    if (!seen.has(p)) {
      seen.add(p);
      out.push(p);
    }
  }
  return out;
}

/** Computes the next deeper columns and selection state when picking an entry in column `col`. */
export function nextMillerPick(cols: string[], base: string[], col: number, entry: { name: string; isDir: boolean }): { nextPath: string; deeper: string[] } {
  const here = cols[col] ?? "";
  const nextPath = here ? joinPath(here, entry.name) : entry.name;
  const keep = cols.slice(0, col + 1);
  const tail = keep.length > base.length ? keep.slice(base.length) : [];
  if (!entry.isDir) return { nextPath, deeper: tail };
  if (col < base.length - 1) {
    // Picking inside an ancestor column already present in `base` opens `nextPath` cleanly beyond `keep`.
    return { nextPath, deeper: base[col + 1] === nextPath ? [] : [nextPath] };
  }
  return { nextPath, deeper: tail.includes(nextPath) ? tail : [...tail, nextPath] };
}

function Column({ path, chosen, focus, onPick, onOpen }: { path: string; chosen: string | null; focus: boolean; onPick: (e: FileEntry) => void; onOpen: (e: FileEntry) => void }) {
  const { entries, error, loading, disconnected } = useFolder(path);
  const settings = useStore((s) => s.settings);
  const folderClicks = settings
    ? resolveFolderOpenClicks(
        settings.advanced["files.folderOpenClicks"],
        adv<boolean>(settings, "files.singleClickFolders"),
        adv<boolean>(settings, "files.singleClickOpen"),
        Object.prototype.hasOwnProperty.call(settings.advanced, "files.folderOpenClicks"),
      )
    : 2;
  const clicksFor = (e: FileEntry) => (e.isDir ? folderClicks : settings && adv<boolean>(settings, "files.singleClickOpen") ? 1 : 2);
  const ref = useRef<HTMLDivElement>(null);
  const doublePress = useMemo(() => createDoublePressTracker(), []);
  useEffect(() => {
    ref.current?.querySelector<HTMLElement>("[data-chosen]")?.scrollIntoView({ block: "nearest" });
  }, [chosen, entries]);
  return (
    <div ref={ref} className="miller-col" data-focus={focus || undefined} role="listbox" aria-label={baseName(path) || path}>
      {disconnected && (
        <div className="analysis-banner device-disconnected-banner" role="alert">
          <Icon name="warning" size={13} />
          <div className="dir-loading-copy">
            <strong>{disconnectedBannerCopy(disconnected).title}</strong>
            <span>{disconnectedBannerCopy(disconnected).detail}</span>
          </div>
        </div>
      )}
      {loading && <div className="loading-bar" />}
      {error && <div className="empty-state"><span>{error}</span></div>}
      {entries?.map((e) => (
        <div
          key={e.name}
          className="miller-row"
          role="option"
          aria-selected={chosen === e.name}
          data-chosen={chosen === e.name || undefined}
          onMouseDown={(ev) => {
            const need = clicksFor(e);
            if (need > 1 && doublePress.onMouseDown(ev, `${path}\0${e.name}`, need)) {
              ev.preventDefault();
              onOpen(e);
            }
          }}
          onClick={() => {
            onPick(e);
            if (clicksFor(e) === 1) onOpen(e);
          }}
          onDoubleClick={() => clicksFor(e) === 2 && doublePress.shouldRunDoubleClick(`${path}\0${e.name}`) && onOpen(e)}
        >
          <FileIcon kind={e.isDir ? "folder" : "file"} name={e.name} size={16} />
          <span className="miller-name" title={e.name}>{e.name}</span>
          {e.isDir && <Icon name="expand" size={9} />}
        </div>
      ))}
      {entries && entries.length === 0 && !error && <div className="empty-state"><span>Empty</span></div>}
    </div>
  );
}

export function MillerColumns({ path }: { path: string }) {
  const navigate = useStore((s) => s.navigate);
  // The columns: every folder from the top down to the one being viewed, then whatever was opened beyond it.
  const base = useMemo(() => ancestors(path), [path]);
  const [deeper, setDeeper] = useState<string[]>([]);
  const [file, setFile] = useState<FileEntry | null>(null);
  const [focusCol, setFocusCol] = useState(0);
  const [chosen, setChosen] = useState<Record<string, string>>({});
  const root = useRef<HTMLDivElement>(null);
  const strip = useRef<HTMLDivElement>(null);
  const cols = useMemo(() => dedupeMillerCols(base, deeper), [base, deeper]);
  useEffect(() => {
    setDeeper([]);
    setFile(null);
    setFocusCol(Math.max(0, base.length - 1));
    setChosen(Object.fromEntries(base.slice(0, -1).map((p, i) => [p, baseName(base[i + 1])])));
  }, [path]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => void (strip.current && (strip.current.scrollLeft = strip.current.scrollWidth)), [cols.length, file]);

  const pick = (col: number, e: FileEntry) => {
    const here = cols[col];
    if (!here) return;
    const { nextPath, deeper: nextDeeper } = nextMillerPick(cols, base, col, e);
    root.current?.focus();
    setFocusCol(col);
    setChosen((c) => ({ ...c, [here]: e.name }));
    if (e.isDir) {
      setFile(null);
      setDeeper(nextDeeper);
      useStore.getState().setSelection([nextPath]);
    } else {
      setFile(e);
      setDeeper(nextDeeper);
      useStore.getState().setSelection([nextPath]);
    }
  };
  const open = (col: number, e: FileEntry) => {
    const here = cols[col];
    if (!here) return;
    const target = joinPath(here, e.name);
    if (e.isDir) navigate(target);
    else void openFile(target);
  };

  const onKeyDown = async (ev: React.KeyboardEvent) => {
    const here = cols[focusCol];
    if (!here) return;
    const cmds = commandsFor(useStore.getState().settings, ev.nativeEvent);
    const is = (id: string) => cmds.includes(id);
    if (!["cursorDown", "cursorUp", "cursorRight", "cursorLeft", "open", "view"].some(is)) return;
    ev.preventDefault();
    ev.stopPropagation();
    if (is("cursorLeft")) {
      if (focusCol > 0) setFocusCol(focusCol - 1);
      return;
    }
    if (is("cursorRight")) {
      const next = cols[focusCol + 1];
      if (next) {
        setFocusCol(focusCol + 1);
        const first = (await api.listDir(next).catch(() => null))?.entries.filter((x) => useStore.getState().settings?.general.showHidden || !x.isHidden).sort(byName)[0];
        if (first && !chosen[next]) pick(focusCol + 1, first);
      }
      return;
    }
    if (is("view")) {
      if (file) useStore.getState().openViewer(joinPath(here, file.name), { siblings: [joinPath(here, file.name)] });
      return;
    }
    const list = (await api.listDir(here).catch(() => null))?.entries.filter((x) => useStore.getState().settings?.general.showHidden || !x.isHidden).sort(byName) ?? [];
    const i = list.findIndex((x) => x.name === chosen[here]);
    if (is("cursorDown") && list.length) pick(focusCol, list[Math.min(list.length - 1, i + 1)]);
    else if (is("cursorUp") && list.length) pick(focusCol, list[Math.max(0, i - 1)]);
    else if (is("open") && list[i]) open(focusCol, list[i]);
  };

  const safeCol = Math.max(0, Math.min(cols.length - 1, focusCol));
  const focusPath = cols[safeCol];
  const filePath = file && focusPath ? joinPath(focusPath, file.name) : null;
  return (
    <div ref={root} className="miller" tabIndex={0} onKeyDown={(e) => void onKeyDown(e)} aria-label="Columns">
      <div ref={strip} className="miller-strip">
        {cols.map((p, i) => (
          <Column key={p} path={p} chosen={chosen[p] ?? null} focus={safeCol === i} onPick={(e) => pick(i, e)} onOpen={(e) => open(i, e)} />
        ))}
        {file && filePath && (
          <div className="miller-preview" aria-label="Preview">
            <div className="miller-preview-pic"><Thumb path={filePath} name={file.name} isDir={false} modified={file.modified} size={200} iconSize={72} view="xl" /></div>
            <strong className="miller-preview-name">{file.name}</strong>
            <span className="muted">{formatSize(file.size)}</span>
            <span className="muted">{file.modified ? formatDate(file.modified) : ""}</span>
            <div className="miller-preview-buttons">
              <button onClick={() => void openFile(filePath)}>Open</button>
              <button onClick={() => useStore.getState().openViewer(filePath, { siblings: [filePath] })}>View</button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
