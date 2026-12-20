import { useEffect, useRef, useState } from "react";
import { api, type FileEntry } from "../api";
import { useStore } from "../store";
import { formatSize, kindOf } from "../util/format";
import { baseName, isArchiveLoc, isRemote, joinPath } from "../util/path";
import { decode, looksLikeText, mimeOf, resolveEnc, viewKindOf } from "../util/viewerCore";
import { FileIcon, Icon } from "./Icons";
import { Thumb } from "./Thumb";

const TEXT_PEEK_BYTES = 16 * 1024;
const IMAGE_PEEK_LIMIT = 4 * 1024 * 1024;
const FOLDER_PEEK_CAP = 50;

export type PeekData =
  | { kind: "folder"; entries: FileEntry[]; total: number }
  | { kind: "image"; url: string; mime: string }
  | { kind: "text"; text: string; truncated: boolean }
  | { kind: "binary"; note: string }
  | { kind: "error"; message: string };

/**
 * Load a strictly bounded, low-memory peek for a file or folder.
 * Callers must pass an object URL cleanup or revoke returned image URLs on change/unmount.
 */
export async function loadBoundedPeek(
  path: string,
  name: string,
  isDir: boolean,
  size: number,
  isCancelled: () => boolean,
): Promise<PeekData> {
  if (isDir) {
    const listing = await api.listDir(path);
    if (isCancelled()) return { kind: "folder", entries: [], total: 0 };
    const sorted = [...listing.entries].sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name));
    return { kind: "folder", entries: sorted.slice(0, FOLDER_PEEK_CAP), total: listing.entries.length };
  }

  if (isRemote(path) || isArchiveLoc(path)) {
    return { kind: "binary", note: "Open or download to inspect remote/archive contents." };
  }

  const vk = viewKindOf(name);
  if (vk === "image" && size > 0 && size <= IMAGE_PEEK_LIMIT) {
    const bytes = await api.viewRead(path, 0, size);
    if (isCancelled()) return { kind: "binary", note: "" };
    const mime = mimeOf(name);
    const url = URL.createObjectURL(new Blob([bytes.buffer as ArrayBuffer], { type: mime }));
    if (isCancelled()) {
      URL.revokeObjectURL(url);
      return { kind: "binary", note: "" };
    }
    return { kind: "image", url, mime };
  }

  if (vk === "video" || vk === "audio" || vk === "pdf" || (vk === "image" && size > IMAGE_PEEK_LIMIT)) {
    return { kind: "binary", note: `Press F3 or Space to inspect this ${vk.toUpperCase()} file.` };
  }

  const sample = await api.viewRead(path, 0, TEXT_PEEK_BYTES);
  if (isCancelled()) return { kind: "binary", note: "" };
  if (sample.length === 0) return { kind: "text", text: "(empty file)", truncated: false };
  if (!looksLikeText(sample)) {
    return { kind: "binary", note: "Binary file — press F3 to open hex/binary inspector." };
  }
  const { enc, bom } = resolveEnc(sample, "auto", size > sample.length);
  const text = decode(sample.subarray(bom), enc);
  return { kind: "text", text, truncated: size > sample.length };
}

/**
 * Inline Inspector peek widget inside DetailsPane (and reusable in QuickSearchModal):
 * lets users inspect images with zoom/checkerboard, text up to 16 KB, or folder children without navigating away.
 */
export function InspectorPeek({
  path,
  name,
  isDir,
  size,
  modified,
  compact = false,
}: {
  path: string;
  name: string;
  isDir: boolean;
  size: number;
  modified?: number | null;
  compact?: boolean;
}) {
  const [peek, setPeek] = useState<PeekData | null>(null);
  const [zoomPct, setZoomPct] = useState<number>(100);
  const [fit, setFit] = useState(true);
  const [subPath, setSubPath] = useState<string | null>(null);
  const effectivePath = subPath ?? path;
  const effectiveName = subPath ? baseName(subPath) : name;

  useEffect(() => {
    setSubPath(null);
    setFit(true);
    setZoomPct(100);
  }, [path]);

  const lastPeekPathRef = useRef<string>("");
  useEffect(() => {
    let cancelled = false;
    let imageUrlToRevoke: string | null = null;
    // Keep displaying existing peek when only a growing file's size ticked up (no blank flash / scroll reset).
    const sameTarget = lastPeekPathRef.current === effectivePath;
    lastPeekPathRef.current = effectivePath;
    if (!sameTarget) setPeek(null);

    const timer = setTimeout(() => {
      void loadBoundedPeek(effectivePath, effectiveName, isDir || !!subPath, size, () => cancelled)
        .then((data) => {
          if (cancelled) {
            if (data.kind === "image") URL.revokeObjectURL(data.url);
            return;
          }
          if (data.kind === "image") imageUrlToRevoke = data.url;
          setPeek(data);
        })
        .catch((err) => {
          if (!cancelled) setPeek({ kind: "error", message: String(err) });
        });
    }, sameTarget ? 600 : 85);

    return () => {
      cancelled = true;
      clearTimeout(timer);
      if (imageUrlToRevoke) URL.revokeObjectURL(imageUrlToRevoke);
    };
  }, [effectivePath, effectiveName, isDir, subPath, size]);

  const { navigate, openViewer } = useStore.getState();

  return (
    <div className="inspector-peek" data-compact={compact || undefined}>
      <div className="inspector-peek-bar">
        <span className="inspector-peek-label">
          {subPath ? (
            <>
              <button type="button" className="link-button" onClick={() => setSubPath(null)}>
                {name}
              </button>
              <span className="muted"> / {baseName(subPath)}</span>
            </>
          ) : (
            <span className="muted">{isDir ? "Folder peek" : "Content peek"}</span>
          )}
        </span>
        {peek?.kind === "image" && (
          <div className="inspector-zoom-controls">
            <button type="button" className="icon-button" title="Zoom out" aria-label="Zoom out" onClick={() => { setFit(false); setZoomPct((z) => Math.max(25, z - 25)); }}>
              −
            </button>
            <button type="button" className="link-button inspector-zoom-pct" title="Toggle fit" onClick={() => { setFit((f) => !f); setZoomPct(100); }}>
              {fit ? "Fit" : `${zoomPct}%`}
            </button>
            <button type="button" className="icon-button" title="Zoom in" aria-label="Zoom in" onClick={() => { setFit(false); setZoomPct((z) => Math.min(400, z + 25)); }}>
              +
            </button>
          </div>
        )}
        {!isDir && !subPath && !isRemote(path) && !isArchiveLoc(path) && (
          <button type="button" className="link-button" title="Open full viewer (F3)" onClick={() => openViewer(path)}>
            Viewer
          </button>
        )}
      </div>

      <div className="inspector-peek-body" data-kind={peek?.kind ?? (isDir ? "folder" : "file")}>
        {!peek ? (
          <div className="inspector-thumb-fallback">
            <Thumb path={effectivePath} name={effectiveName} isDir={isDir} modified={modified ?? null} size={140} iconSize={56} view="pane" />
          </div>
        ) : peek.kind === "image" ? (
          <div className="inspector-checker" data-fit={fit || undefined} onClick={() => setFit((f) => !f)} title="Click to toggle fit / 1:1 zoom">
            <img
              src={peek.url}
              alt={effectiveName}
              draggable={false}
              style={fit ? undefined : { width: `${zoomPct}%`, maxWidth: "none", maxHeight: "none" }}
            />
          </div>
        ) : peek.kind === "text" ? (
          <pre className="inspector-text">
            {peek.text}
            {peek.truncated && "\n\n… (showing first 16 KB — press F3 for full file)"}
          </pre>
        ) : peek.kind === "folder" ? (
          peek.entries.length === 0 ? (
            <div className="inspector-empty muted">Empty folder</div>
          ) : (
            <div className="inspector-folder-list" role="list">
              {peek.entries.map((entry) => {
                const entryPath = joinPath(effectivePath, entry.name);
                return (
                <button
                  key={entryPath}
                  type="button"
                  className="inspector-folder-row"
                  role="listitem"
                  title={`${entry.name} — click to ${entry.isDir ? "peek inside" : "open in explorer"}`}
                  onClick={() => {
                    if (entry.isDir) setSubPath(entryPath);
                    else openViewer(entryPath);
                  }}
                  onDoubleClick={() => {
                    if (entry.isDir) navigate(entryPath);
                  }}
                >
                  <FileIcon kind={kindOf(entryPath, entry.isDir)} size={14} />
                  <span className="inspector-folder-name">{entry.name}</span>
                  <span className="inspector-folder-meta muted">
                    {entry.isDir ? <Icon name="chevron" size={11} /> : formatSize(entry.size)}
                  </span>
                </button>
                );
              })}
              {peek.total > peek.entries.length && (
                <div className="inspector-folder-more muted">
                  +{peek.total - peek.entries.length} more items ·{" "}
                  <button type="button" className="link-button" onClick={() => navigate(effectivePath)}>
                    Open folder
                  </button>
                </div>
              )}
            </div>
          )
        ) : peek.kind === "error" ? (
          <div className="inspector-empty muted">{peek.message}</div>
        ) : (
          <div className="inspector-thumb-fallback">
            <Thumb path={effectivePath} name={effectiveName} isDir={isDir} modified={modified ?? null} size={140} iconSize={56} view="pane" />
            {peek.note && <span className="muted inspector-note">{peek.note}</span>}
          </div>
        )}
      </div>
    </div>
  );
}
