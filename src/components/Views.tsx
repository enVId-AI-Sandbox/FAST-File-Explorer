// Non-folder pages: Home, This PC, search results and disk usage.

import { commandsFor } from "../settings/keys";
import { sk, skShift } from "../util/shortcutText";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useSelectionBand } from "./useSelectionBand";
import { useEffect, useMemo, useRef, useState } from "react";
import type React from "react";
import { useReflowFlip } from "../util/useReflowFlip";
import { mergeHits } from "../util/searchHits";
import { levelHits } from "../util/levelSearch";
import { api, on, type Device, type Drive, type Hit, type SearchResponse, type ServerProtocol } from "../api";
import { VIEW_LEVELS, ask, compressPaths, deletePaths, extractArchive, isArchiveName, openFile, promptText, renamePath, thisPcLabel, useStore, type FilterState } from "../store";
import { viewLevelOf } from "../util/viewLevel";
import { Thumb } from "./Thumb";
import { sameShell, useShellItems } from "./shellMenu";
import { Select } from "./CustomSelect";
import { driveLetter, driveName, driveRemote, hidesAddress, visibleDrives, withoutLetter } from "../util/drives";
import { iconMenuItems } from "./IconPicker";
import { driveSlot } from "../util/customIcons";
import { deviceSlot, deviceTarget, driveTarget, serverSlot } from "../util/iconTarget";
import { KIND_LABEL, deviceIcon, deviceStatus, isMainDevice, openDevice } from "../util/devices";
import {
  disconnectedBannerCopy,
  disconnectedDeviceForPath,
  isDeviceUnconnected,
  RECONNECT_COPY_WARNING,
  summarizeDisconnectedPaths,
} from "../util/deviceConnection";
import { applyFilter, facets as computeFacets, isFiltering } from "../util/filter";
import { adv } from "../settings/advanced";
import { beginDrag, cancelPendingDrag, type DragPayload } from "../dnd";
import { createDoublePressTracker, resolveFolderOpenClicks } from "../util/doublePress";
import type { FileEntry } from "../api";
import { extensionOf, typeLabel } from "../util/format";
import { rankHits } from "../util/searchHits";
import type { SortKey } from "../store";
import { formatCount, formatDate, formatSize, kindOf } from "../util/format";
import { analyzeLocation, baseName, isRemote, maskAddresses, parentPath, savedServerUrl } from "../util/path";

function ReflowGrid({ className, children }: { className: string; children: React.ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  useReflowFlip(ref);
  return (
    <div ref={ref} className={className}>
      {children}
    </div>
  );
}
import { openGlobalContextMenu, updateGlobalContextMenu, type MenuItem } from "./ContextMenu";
import { driveMenuItems, mapNetworkDrive, networkMenuItems, renameServer, serverMenuItems } from "./driveActions";
import { FileIcon, Icon } from "./Icons";
import { usePulse } from "../util/pulse";
import { sniffedLook } from "../util/sniffCache";

// ---------------------------------------------------------------------------
// Home: pins and recents. Nothing appears here that the user did not pin or open.
// ---------------------------------------------------------------------------

export function HomeView() {
  const pins = useStore((s) => s.pins);
  const recent = useStore((s) => s.recent);
  const devices = useStore((s) => s.devices);
  const drives = useStore((s) => s.drives);
  const os = useStore((s) => s.info?.os);
  const devicesLoaded = useStore((s) => s.devicesLoaded);
  const drivesLoaded = useStore((s) => s.drivesLoaded);
  const deviceSnap = { devices, drives, os, devicesLoaded, drivesLoaded };
  const refreshedAt = useStore((s) => s.refreshedAt);
  const drivesRefreshedAt = useStore((s) => s.drivesRefreshedAt);
  const refreshing = usePulse(Math.max(refreshedAt, drivesRefreshedAt), 850);
  const { navigate, addRecent, clearRecent } = useStore.getState();

  const openPath = (path: string, isDir: boolean) => {
    if (isDir) navigate(path);
    else {
      addRecent(path, false);
      void openFile(path);
    }
  };
  const pinsDis = summarizeDisconnectedPaths(pins.map((p) => p.path), deviceSnap);
  const recentShown = recent.slice(0, 40);
  const recentDis = summarizeDisconnectedPaths(recentShown.map((r) => r.path), deviceSnap);

  return (
    <div className="page home-view" data-refreshing={refreshing}>
      <div className="refresh-sweep" data-pulse={refreshing} aria-hidden="true"><i /></div>
      <h2>Pinned</h2>
      {pinsDis && (
        <div className="analysis-banner device-disconnected-banner" role="alert">
          <Icon name="warning" size={15} />
          <span>{pinsDis.banner}</span>
        </div>
      )}
      {pins.length === 0 ? (
        <p className="muted">Nothing pinned yet. Drag a folder onto Pinned in the sidebar, or right-click it and choose "Pin to sidebar".</p>
      ) : (
        <ReflowGrid className="card-grid">
          {pins.map((p) => {
            const dis = disconnectedDeviceForPath(p.path, deviceSnap);
            return (
              <button
                key={p.path}
                data-reflow-key={p.path}
                className="card pin-card"
                data-offline={dis ? true : undefined}
                title={dis ? `${p.path}\n${disconnectedBannerCopy(dis).title}. ${RECONNECT_COPY_WARNING}` : p.path}
                onClick={() => openPath(p.path, !p.isFile)}
              >
                <FileIcon kind={p.isFile ? kindOf(p.label, false) : "folder"} name={p.isFile ? p.label : undefined} size={32} />
                <span>{p.label}</span>
                {dis && <span className="side-sub">{dis.reason}</span>}
              </button>
            );
          })}
        </ReflowGrid>
      )}

      <div className="section-head">
        <h2>Recent</h2>
        {recent.length > 0 && (
          <button className="link-button" onClick={clearRecent}>
            Clear
          </button>
        )}
      </div>
      {recentDis && (
        <div className="analysis-banner device-disconnected-banner" role="alert">
          <Icon name="warning" size={15} />
          <span>{recentDis.banner}</span>
        </div>
      )}
      {recent.length === 0 ? (
        <p className="muted">Folders and files you open will be listed here.</p>
      ) : (
        <div className="simple-list">
          {recentShown.map((r) => {
            const dis = disconnectedDeviceForPath(r.path, deviceSnap);
            return (
              <button
                key={r.path}
                className="simple-row"
                data-offline={dis ? true : undefined}
                onClick={() => openPath(r.path, r.isDir)}
                title={dis ? `${r.path}\n${disconnectedBannerCopy(dis).title}. ${RECONNECT_COPY_WARNING}` : r.path}
              >
                <FileIcon kind={kindOf(r.path, r.isDir)} name={baseName(r.path)} look={sniffedLook(r.path)} />
                <span className="grow">{baseName(r.path)}</span>
                {dis && <span className="side-sub">{dis.reason}</span>}
                <span className="muted path">{parentPath(r.path) ?? ""}</span>
                <span className="muted date">{formatDate(r.at)}</span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// This PC
// ---------------------------------------------------------------------------

const MEDIA_LABEL: Record<Drive["media"], string> = {
  ssd: "SSD",
  hdd: "Hard disk",
  network: "Network share",
  removable: "Removable",
  unknown: "Disk",
};

const SERVER_PROTOCOL_LABEL: Record<ServerProtocol, string> = {
  sftp: "SFTP (over SSH)",
  ssh: "SSH",
  ftp: "FTP",
  dav: "WebDAV",
  smb: "SMB Share",
};

function Donut({ fraction }: { fraction: number }) {
  const r = 26;
  const c = 2 * Math.PI * r;
  return (
    <svg className="donut" width="68" height="68" viewBox="0 0 68 68" role="img" aria-label={`${Math.round(fraction * 100)}% used`}>
      <circle cx="34" cy="34" r={r} className="donut-track" />
      <circle
        cx="34"
        cy="34"
        r={r}
        className="donut-value"
        strokeDasharray={`${c * fraction} ${c}`}
        transform="rotate(-90 34 34)"
      />
      <text x="34" y="38" textAnchor="middle">
        {Math.round(fraction * 100)}%
      </text>
    </svg>
  );
}

export function DrivesView() {
  const drives = useStore((s) => s.drives);
  const fresh = useStore((s) => s.drivesFresh);
  const devices = useStore((s) => s.devices);
  const servers = useStore((s) => s.servers);
  const os = useStore((s) => s.info?.os);
  const appearance = useStore((s) => s.settings!.appearance);
  const refreshedAt = useStore((s) => s.refreshedAt);
  const drivesRefreshedAt = useStore((s) => s.drivesRefreshedAt);
  const spinPulse = usePulse(Math.max(refreshedAt, drivesRefreshedAt), 850);
  const { navigate, updateSettings } = useStore.getState();
  const [folded, setFolded] = useState<Record<string, boolean>>({});
  const doublePress = useMemo(() => createDoublePressTracker(), []);
  const showSpace = appearance.showDriveSpace;
  // Every time this page is shown the drives are read again, network ones included: is the server there?
  useEffect(() => {
    useStore.getState().refreshDrives();
  }, []);

  // Local names are remembered with the system's name at the time. If the
  // drive is later renamed in the system, that newer name is shown instead.
  const setAlias = (d: Drive, patch: { name?: string; hideAddress?: boolean | null }) =>
    updateSettings((s) => {
      const cur = s.appearance.driveNames?.[d.mount] ?? { name: "", base: d.name, hideAddress: null };
      const next = { ...cur, ...patch };
      if (patch.name !== undefined) next.base = d.name;
      const names = { ...(s.appearance.driveNames ?? {}) };
      if (!next.name && next.hideAddress == null) delete names[d.mount];
      else names[d.mount] = next;
      s.appearance.driveNames = names;
    });

  const renameDrive = async (d: Drive) => {
    const r = await ask({
      title: "Rename drive",
      message: `This changes the name shown in this app only. If you rename the drive in the system later, that name is used instead. Leave empty to use the system's name.${
        driveLetter(d) ? ` The drive letter (${driveLetter(d)}) is always shown and cannot be changed.` : ""
      }`,
      input: withoutLetter(driveName(d, appearance)),
      buttons: [
        { id: "ok", label: "Rename", primary: true },
        { id: "cancel", label: "Cancel" },
      ],
    });
    if (r?.button !== "ok") return;
    // A typed letter is ignored: only the name before it can change.
    const name = withoutLetter(r.input.trim());
    setAlias(d, { name: name === withoutLetter(d.name) ? "" : name });
  };

  const deviceGroups: [string, Device[]][] = [
    ["Phones and cameras", devices.filter(isMainDevice)],
    ["Other devices", devices.filter((d) => !isMainDevice(d))],
  ];

  const shown = visibleDrives(drives, appearance);
  const groups: [string, Drive[]][] = [
    ["Devices and drives", shown.filter((d) => d.media !== "network")],
    ["Network locations", shown.filter((d) => d.media === "network")],
  ];

  return (
    <div
      className="page drives-view"
      data-refreshing={spinPulse}
      onContextMenu={(e) => {
        e.preventDefault();
        openGlobalContextMenu(e.clientX, e.clientY, networkMenuItems(drives, os, appearance));
      }}
    >
      <div className="refresh-sweep" data-pulse={spinPulse} aria-hidden="true"><i /></div>
      <div className="section-head">
        <h2>{thisPcLabel(os)}</h2>
        <button className="secondary reload-drives" data-spinning={!fresh ? "loop" : spinPulse} disabled={!fresh} title="Read the drives again and check that each network location can be reached (F5)" onClick={() => useStore.getState().refreshDrives()}>
          <Icon name="refresh" size={13} /> {fresh ? "Reload" : "Checking…"}
        </button>
        <label className="inline-toggle" title="Show how much space each drive has">
          <input
            type="checkbox"
            checked={showSpace}
            onChange={(e) => updateSettings((s) => void (s.appearance.showDriveSpace = e.target.checked))}
          />
          Show space
        </label>
        <div className="segmented" role="group" aria-label="Which drives to show">
          <button title="Show the drives of this computer" aria-pressed={appearance.showLocalDrives} data-on={appearance.showLocalDrives || undefined} onClick={() => updateSettings((s) => void (s.appearance.showLocalDrives = !s.appearance.showLocalDrives))}>
            Local
          </button>
          <button title="Show network drives and locations" aria-pressed={appearance.showNetworkDrives} data-on={appearance.showNetworkDrives || undefined} onClick={() => updateSettings((s) => void (s.appearance.showNetworkDrives = !s.appearance.showNetworkDrives))}>
            Network
          </button>
        </div>
        <div className="segmented" role="group" aria-label="Drive display">
          {(["bar", "donut"] as const).map((c) => (
            <button
              key={c}
              data-on={appearance.driveChart === c || undefined}
              onClick={() => updateSettings((s) => void (s.appearance.driveChart = c))}
            >
              {c === "bar" ? "Bars" : "Rings"}
            </button>
          ))}
          <span className="segmented-gap" />
          {(["used", "free"] as const).map((m) => (
            <button
              key={m}
              disabled={!showSpace}
              data-on={appearance.driveMetric === m || undefined}
              onClick={() => updateSettings((s) => void (s.appearance.driveMetric = m))}
            >
              {m === "used" ? "Used" : "Free"}
            </button>
          ))}
        </div>
      </div>
      {!appearance.showLocalDrives && !appearance.showNetworkDrives && <p className="muted">Local drives and network drives are both hidden. Turn one back on above.</p>}
      {!fresh && drives.length > 0 && <div className="loading-bar" title="Refreshing drive information and checking the network locations" />}
      {groups.map(
        ([title, list]) => {
          const alwaysShowNet = title === "Network locations" && appearance.showNetworkDrives;
          if (list.length === 0 && !alwaysShowNet) return null;
          return (
            <section key={title}>
              <h3>
                <button className="section-fold" aria-expanded={!folded[title]} onClick={() => setFolded({ ...folded, [title]: !folded[title] })}>
                  <Icon name={folded[title] ? "chevron" : "expand"} size={10} /> {title} <span className="muted">({list.length})</span>
                </button>
                {title === "Network locations" && (
                  <>
                    <button
                      className="link-button section-action"
                      title="Map a network folder or shared drive"
                      onClick={() => void mapNetworkDrive(drives, os !== "windows", os)}
                    >
                      Map network location…
                    </button>
                    <button
                      className="link-button section-action"
                      title="Connect to an SFTP, SSH, FTP, WebDAV, or SMB server"
                      onClick={() => useStore.getState().openConnect()}
                    >
                      Connect to server…
                    </button>
                    {os === "windows" && list.length > 0 && (
                      <button className="link-button section-action" title="Connect again to some or all of these with a new user name and password" onClick={() => useStore.getState().openSignIn()}>
                        Sign in again…
                      </button>
                    )}
                  </>
                )}
              </h3>
              {!folded[title] && list.length === 0 && (
                <p className="muted">No network locations mapped yet. Use “Map network location…” or “Connect to server…” above.</p>
              )}
              {!folded[title] && list.length > 0 && <ReflowGrid className="card-grid drives">
                {list.map((d) => {
                  const used = d.total - d.available;
                  const usedFraction = d.total > 0 ? used / d.total : 0;
                  const shown = appearance.driveMetric === "used" ? usedFraction : 1 - usedFraction;
                  const text = !d.online
                    ? `${d.removable ? "No media" : "Not reachable"} · won't copy until reconnected`
                    : appearance.driveMetric === "used"
                      ? `${formatSize(used)} used of ${formatSize(d.total)}`
                      : `${formatSize(d.available)} free of ${formatSize(d.total)}`;
                  return (
                    <button
                      key={d.mount}
                      data-reflow-key={d.mount}
                      className="card drive-card"
                      data-offline={!d.online || undefined}
                      data-nearly-full={usedFraction > 0.9 || undefined}
                      data-chart={appearance.driveChart}
                      onMouseDown={(e) => {
                        if (doublePress.onMouseDown(e, `drive:${d.mount}`)) {
                          e.preventDefault();
                          navigate(d.mount);
                        }
                      }}
                      onDoubleClick={() => doublePress.shouldRunDoubleClick(`drive:${d.mount}`) && navigate(d.mount)}
                      onKeyDown={(e) => e.key === "F2" && void renameDrive(d)}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        e.stopPropagation();
                        const alias = appearance.driveNames?.[d.mount];
                        openGlobalContextMenu(e.clientX, e.clientY, [
                          { id: "open", label: "Open", run: () => navigate(d.mount) },
                          ...driveMenuItems(d, { os, drives, appearance }),
                          { id: "rename", label: "Rename in this app…", icon: "rename", shortcut: "F2", separatorBefore: true, run: () => void renameDrive(d) },
                          ...(alias?.name && alias.base === d.name ? [{ id: "resetName", label: "Use the system's name", run: () => setAlias(d, { name: "" }) }] : []),
                          ...iconMenuItems(driveTarget(d.mount, driveName(d, appearance), d.media)).map((m, i) => (i === 0 ? { ...m, separatorBefore: true } : m)),
                        ]);
                      }}
                      title={`${hidesAddress(d, appearance) ? maskAddresses(d.mount, true) : d.mount}\nDouble-click to open`}
                    >
                      {showSpace && appearance.driveChart === "donut" && d.online ? (
                        <Donut fraction={shown} />
                      ) : (
                        <Icon name={d.media === "network" ? "network" : "drive"} slot={driveSlot(d.mount)} size={34} />
                      )}
                      <div className="drive-info">
                        <strong>{driveName(d, appearance)}</strong>
                        {showSpace && appearance.driveChart === "bar" && d.online && (
                          <div className="meter" role="img" aria-label={text}>
                            <div className="meter-fill" style={{ width: `${shown * 100}%` }} />
                          </div>
                        )}
                        {showSpace && <span className="muted drive-space">{text}</span>}
                        {driveRemote(d, appearance) && <span className="muted path">{d.remote}</span>}
                        <span className="muted">
                          {MEDIA_LABEL[d.media]}
                          {d.fs ? ` · ${d.fs.toUpperCase()}` : ""}
                          {d.readOnly ? " · Read-only" : ""}
                        </span>
                      </div>
                    </button>
                  );
                })}
              </ReflowGrid>}
            </section>
          );
        },
      )}
      {deviceGroups.map(
        ([title, list]) =>
          list.length > 0 && (
            <section key={title}>
              <h3>
                <button className="section-fold" aria-expanded={!folded[title]} onClick={() => setFolded({ ...folded, [title]: !folded[title] })}>
                  <Icon name={folded[title] ? "chevron" : "expand"} size={10} /> {title} <span className="muted">({list.length})</span>
                </button>
              </h3>
              {!folded[title] && (
                <ReflowGrid className="card-grid drives">
                  {list.map((d) => {
                    const unconnected = isDeviceUnconnected(d);
                    return (
                    <button
                      key={d.id}
                      data-reflow-key={d.id}
                      className="card drive-card"
                      data-offline={unconnected || undefined}
                      onMouseDown={(e) => {
                        if (doublePress.onMouseDown(e, `dev:${d.id}`)) {
                          e.preventDefault();
                          void openDevice(d);
                        }
                      }}
                      onDoubleClick={() => doublePress.shouldRunDoubleClick(`dev:${d.id}`) && void openDevice(d)}
                      onKeyDown={(e) => e.key === "Enter" && void openDevice(d)}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        e.stopPropagation();
                        openGlobalContextMenu(e.clientX, e.clientY, [
                          { id: "open", label: d.path ? "Open" : d.connectable ? "Connect and open" : d.open ? "Open in the system's file tool" : "Open", run: () => void openDevice(d), disabled: !d.path && !d.connectable && !d.open },
                          ...iconMenuItems(deviceTarget(d.id, d.name, deviceIcon(d))).map((m, i) => (i === 0 ? { ...m, separatorBefore: true } : m)),
                        ]);
                      }}
                      title={`${d.name}\n${d.note || deviceStatus(d)}${unconnected ? `\n${RECONNECT_COPY_WARNING}` : ""}\nDouble-click to open`}
                    >
                      <Icon name={deviceIcon(d)} slot={deviceSlot(d.id)} size={34} />
                      <div className="drive-info">
                        <strong>{d.name}</strong>
                        <span className="muted">{unconnected ? `${deviceStatus(d)} · Files/folders will not copy until reconnected` : deviceStatus(d)}</span>
                        {d.note && <span className="muted drive-note">{d.note}</span>}
                        <span className="muted">
                          {KIND_LABEL[d.kind]}
                          {d.maker && !d.name.toLowerCase().includes(d.maker.toLowerCase()) ? ` · ${d.maker}` : ""}
                        </span>
                      </div>
                    </button>
                    );
                  })}
                </ReflowGrid>
              )}
            </section>
          ),
      )}
      {servers.length > 0 && (
        <section key="Servers">
          <h3>
            <button className="section-fold" aria-expanded={!folded.Servers} onClick={() => setFolded({ ...folded, Servers: !folded.Servers })}>
              <Icon name={folded.Servers ? "chevron" : "expand"} size={10} /> Servers <span className="muted">({servers.length})</span>
            </button>
            <button
              className="link-button section-action"
              title="Connect to an SFTP, SSH, FTP, WebDAV, or SMB server"
              onClick={() => useStore.getState().openConnect()}
            >
              Connect to server…
            </button>
          </h3>
          {!folded.Servers && (
            <ReflowGrid className="card-grid drives">
              {servers.map((sv) => {
                const url = savedServerUrl(sv);
                const shownUrl = maskAddresses(url);
                return (
                  <button
                    key={sv.name}
                    data-reflow-key={sv.name}
                    className="card drive-card"
                    onMouseDown={(e) => {
                      if (doublePress.onMouseDown(e, `srv:${url}`)) {
                        e.preventDefault();
                        navigate(url);
                      }
                    }}
                    onDoubleClick={() => doublePress.shouldRunDoubleClick(`srv:${url}`) && navigate(url)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") navigate(url);
                      else if (e.key === "F2") void renameServer(sv);
                    }}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      openGlobalContextMenu(e.clientX, e.clientY, serverMenuItems(sv, { includeOpen: true }));
                    }}
                    title={`${sv.name}\n${shownUrl}\nDouble-click to open`}
                  >
                    <Icon name="network" slot={serverSlot(sv.name)} size={34} />
                    <div className="drive-info">
                      <strong>{sv.name}</strong>
                      <span className="muted path">{shownUrl}</span>
                      <span className="muted">
                        {sv.protocol === "dav" && sv.tls ? "WebDAV (HTTPS)" : SERVER_PROTOCOL_LABEL[sv.protocol]}
                        {sv.user ? ` · ${sv.user}` : ""}
                      </span>
                    </div>
                  </button>
                );
              })}
            </ReflowGrid>
          )}
        </section>
      )}
      {drives.length === 0 && devices.length === 0 && servers.length === 0 && <p className="muted">{fresh ? "No drives found." : "Looking for drives…"}</p>}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Search results
// ---------------------------------------------------------------------------

let searchSeq = 0;
const EMPTY_HITS: Hit[] = [];

type HitSortKey = "relevance" | SortKey;

const HIT_SORTS: [HitSortKey, string][] = [
  ["relevance", "Best match"],
  ["name", "Name"],
  ["modified", "Date modified"],
  ["size", "Size"],
  ["type", "Type"],
  ["extension", "Extension"],
];

/** A hit as the folder filter and sorter understand an entry. */
function asEntry(h: Hit): FileEntry {
  return { name: h.name, isDir: h.isDir, isSymlink: false, isHidden: false, size: h.size, modified: h.modified, created: null };
}

const collate = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

function sortHits(list: Hit[], key: HitSortKey, asc: boolean, foldersFirst: boolean): Hit[] {
  if (key === "relevance") return asc ? list : [...list].reverse();
  const dir = asc ? 1 : -1;
  return [...list].sort((a, b) => {
    if (foldersFirst && a.isDir !== b.isDir) return a.isDir ? -1 : 1;
    let r = 0;
    if (key === "size") r = a.size - b.size;
    else if (key === "modified") r = (a.modified ?? 0) - (b.modified ?? 0);
    else if (key === "type") r = collate.compare(typeLabel(a.name, a.isDir), typeLabel(b.name, b.isDir));
    else if (key === "extension") r = collate.compare(extensionOf(a.name), extensionOf(b.name));
    return (r || collate.compare(a.name, b.name) || rankHits(a, b)) * dir;
  });
}

export function SearchView({ query, scope, mode = "tree" }: { query: string; scope: string | null; mode?: "level" | "tree" | "global" }) {
  const settings = useStore((s) => s.settings)!;
  const indexStatus = useStore((s) => s.indexStatus);
  const clipboard = useStore((s) => s.clipboard);
  const { navigate, newTab, addRecent, showToast, setClipboard, pasteInto, setSelection } = useStore.getState();
  const folderView = useStore((s) => s.folderView);
  const storeFilter = useStore((s) => s.filter);
  const storeSort = useStore((s) => s.sort);
  const setStoreFilter = useStore.getState().setFilter;
  const viewLevel = VIEW_LEVELS[viewLevelOf(settings, folderView)] ?? "details";
  const isGridView = viewLevel === "small" || viewLevel === "medium" || viewLevel === "large" || viewLevel === "xl";
  const thumbSize = viewLevel === "xl" ? 192 : viewLevel === "large" ? 128 : viewLevel === "medium" ? 80 : 48;
  // Share useStore.filter so CommandBar FilterPanel and "Include subfolders" work seamlessly in Search.
  const filter = storeFilter;
  const setFilter = (patch: Partial<FilterState> | null) => setStoreFilter(patch);
  const [result, setResult] = useState<SearchResponse | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [sort, setSort] = useState<{ key: HitSortKey; asc: boolean }>({ key: "relevance", asc: true });
  const prevStoreSortRef = useRef(storeSort);
  useEffect(() => {
    const prev = prevStoreSortRef.current;
    prevStoreSortRef.current = storeSort;
    if (prev.key !== storeSort.key || prev.asc !== storeSort.asc) {
      setSort({ key: storeSort.key as HitSortKey, asc: storeSort.asc });
    }
  }, [storeSort]);
  const scroller = useRef<HTMLDivElement>(null);
  const anchor = useRef(0);
  const cursor = useRef(0);
  const collapseOnClick = useRef<string | null>(null);
  const doublePress = useMemo(() => createDoublePressTracker(), []);

  // Results arrive in two parts: what the index knew at once, then batches
  // streamed from folders it does not cover yet. Each search has its own id,
  // so late batches from an older query are ignored.
  const [scanned, setScanned] = useState(0);
  useEffect(() => {
    let alive = true;
    let doneSeen = false;
    const id = ++searchSeq;
    const limit = settings.search.limit;
    const startedAt = performance.now();
    setBusy(true);
    setError(null);
    setScanned(0);
    setSelected(new Set());
    setSelection([]);
    // Initialize result immediately so early streamed `search-hits` batches are never dropped
    // and stale hits from a previous query never bleed into the new query.
    setResult({
      hits: [],
      source: "index",
      complete: false,
      elapsedMs: 0,
      searchedEntries: 0,
      searching: true,
    });
    const sub = on("search-hits", (b) => {
      if (!alive || b.id !== id) return;
      if (b.done) doneSeen = true;
      setResult((cur) => {
        const base: SearchResponse = cur ?? {
          hits: [],
          source: "index",
          complete: false,
          elapsedMs: 0,
          searchedEntries: 0,
          searching: true,
        };
        return {
          ...base,
          hits: mergeHits(base.hits, b.hits, limit),
          searching: !b.done,
          complete: base.complete || b.done,
          ...(b.done ? { elapsedMs: performance.now() - startedAt, searchedEntries: Math.max(base.searchedEntries, b.scanned) } : {}),
        };
      });
      setScanned(b.scanned);
      if (b.done) setBusy(false);
    });
    // One level only: the folder's own listing, matched by name. Instant, and nothing deeper is read.
    if (mode === "level" && scope) {
      void api
        .listDir(scope)
        .then((l) => {
          if (!alive) return;
          doneSeen = true;
          const t0 = performance.now();
          const hits = levelHits(scope, l.entries, query);
          setResult({ hits, source: "live", complete: true, elapsedMs: performance.now() - t0, searchedEntries: l.entries.length, searching: false });
          setBusy(false);
        })
        .catch((e) => alive && (setError(String(e)), setBusy(false)));
      return () => {
        alive = false;
        void sub.then((off) => off());
      };
    }
    // Subscribe before asking, so no early batch can be missed.
    void sub
      .then(() => api.search(query, scope, id))
      .then((r) => {
        if (!alive) return;
        // A batch (including `done: true`) can beat the response here: keep anything already merged
        // and never flip `searching` back to `true` after `doneSeen`.
        setResult((cur) => ({
          ...r,
          hits: cur && cur.hits.length ? mergeHits(r.hits, cur.hits, limit) : r.hits,
          searching: doneSeen ? false : r.searching && cur?.searching !== false,
          complete: doneSeen || r.complete || !!cur?.complete,
          searchedEntries: Math.max(r.searchedEntries, cur?.searchedEntries ?? 0),
        }));
        if (!r.searching || doneSeen) setBusy(false);
      })
      .catch((e) => {
        // "superseded" means a newer query replaced this one.
        if (alive && String(e) !== "superseded") (setError(String(e)), setBusy(false));
      });
    return () => {
      alive = false;
      void sub.then((off) => off());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [query, scope, mode]);

  // Filter with the same panel as a folder (Filter in the command bar) or the
  // strip below, then sort. Entries are matched back to hits by identity, so two
  // files with the same name in different folders stay separate.
  const all = result?.hits ?? EMPTY_HITS;
  const hits = useMemo(() => {
    const entries = all.map((h) => ({ h, e: asEntry(h) }));
    const byEntry = new Map(entries.map((x) => [x.e, x.h]));
    const kept = applyFilter(entries.map((x) => x.e), filter).map((e) => byEntry.get(e)!);
    return sortHits(kept, sort.key, sort.asc, sort.key !== "relevance" && settings.general.foldersFirst !== false);
  }, [all, filter, sort, settings.general]);

  // Publish full type/extension facets so CommandBar FilterPanel works inside Search.
  useEffect(() => {
    const f = computeFacets(all.map(asEntry));
    useStore.setState({ facets: f });
  }, [all]);

  // Keep global selection synced with search selection so CommandBar actions & DetailsPane work.
  useEffect(() => {
    setSelection([...selected]);
  }, [selected, setSelection]);

  // What can be chosen to narrow by, from what was found.
  const kindFacets = useMemo(() => {
    const counts = new Map<string, number>();
    for (const h of all) counts.set(kindOf(h.name, h.isDir), (counts.get(kindOf(h.name, h.isDir)) ?? 0) + 1);
    return [...counts.entries()].sort((a, b) => b[1] - a[1]).slice(0, 12);
  }, [all]);
  const narrowed = isFiltering(filter);

  // Keep the selection to what is still listed.
  useEffect(() => {
    setSelected((cur) => {
      if (!cur.size) return cur;
      const live = new Set(hits.map((h) => h.path));
      const next = new Set([...cur].filter((p) => live.has(p)));
      return next.size === cur.size ? cur : next;
    });
  }, [hits]);

  const ultraCompact = settings.appearance.density === "ultraCompact";
  const rowHeight = ultraCompact ? 21 : settings.appearance.density === "compact" ? 26 : 34;
  const virtualizer = useVirtualizer({
    count: hits.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => rowHeight,
    overscan: 12,
  });

  // Drag over empty space to select what the box touches (see useSelectionBand).
  const { bandVisible, bandClosing, bandRef, startBand } = useSelectionBand({
    scroller,
    geometry: { count: hits.length, details: true, rowHeight, headerHeight: ultraCompact ? 24 : 28, rowsWidth: 1e9, columnsPerRow: 1, tileW: 0, tileH: 0 },
    keys: useMemo(() => hits.map((h) => h.path), [hits]),
    selected,
    commit: setSelected,
    onLast: (i) => {
      cursor.current = i;
      anchor.current = i;
    },
  });

  // Opening a result keeps the results: folders go to a new tab by default.
  const open = (h: Hit) => {
    if (h.isDir) {
      if (settings.general.openSearchResultInNewTab) newTab(h.path);
      else navigate(h.path);
    } else {
      addRecent(h.path, false);
      void openFile(h.path);
    }
  };
  const reveal = (h: Hit) => {
    const dir = parentPath(h.path);
    if (!dir) return;
    if (settings.general.openSearchResultInNewTab) newTab(dir);
    else navigate(dir);
  };

  const chosen = () => hits.filter((h) => selected.has(h.path));
  const pasteTarget = (): string | null => {
    const picked = chosen();
    if (picked.length === 1 && picked[0].isDir) return picked[0].path;
    return scope;
  };
  const paste = () => {
    const dest = pasteTarget();
    if (dest) void pasteInto(dest);
    else showToast("Select a folder in the results to paste into.");
  };

  // ---- Selection: the same rules as a folder -------------------------------
  const select = (i: number, e: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }) => {
    const h = hits[i];
    if (!h) return;
    cursor.current = i;
    if (e.shiftKey) {
      const [lo, hi] = [Math.min(anchor.current, i), Math.max(anchor.current, i)];
      const next = e.ctrlKey || e.metaKey ? new Set(selected) : new Set<string>();
      for (const x of hits.slice(lo, hi + 1)) next.add(x.path);
      setSelected(next);
    } else if (e.ctrlKey || e.metaKey) {
      const next = new Set(selected);
      next.has(h.path) ? next.delete(h.path) : next.add(h.path);
      anchor.current = i;
      setSelected(next);
    } else {
      anchor.current = i;
      setSelected(new Set([h.path]));
    }
  };
  const move = (delta: number, shift: boolean) => {
    const i = Math.max(0, Math.min(hits.length - 1, cursor.current + delta));
    select(i, { ctrlKey: false, metaKey: false, shiftKey: shift });
    virtualizer.scrollToIndex(i);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    const picked = chosen();
    const paths = picked.map((h) => h.path);
    let handled = true;
    const cmds = commandsFor(useStore.getState().settings, e.nativeEvent);
    const is = (id: string) => cmds.includes(id);
    if (is("cursorDown")) move(1, e.shiftKey);
    else if (is("cursorUp")) move(-1, e.shiftKey);
    else if (is("cursorFirst")) move(-hits.length, e.shiftKey);
    else if (is("cursorLast")) move(hits.length, e.shiftKey);
    else if (is("pageDown")) move(15, e.shiftKey);
    else if (is("pageUp")) move(-15, e.shiftKey);
    else if (is("open") && picked.length) picked.forEach(open);
    else if (is("delete") && paths.length) void deletePaths(paths, e.shiftKey);
    else if (is("clearSelection")) setSelected(new Set());
    else if (is("selectAll")) setSelected(new Set(hits.map((h) => h.path)));
    else if (is("invertSelection") || is("invertSelectionAlt")) setSelected(new Set(hits.filter((h) => !selected.has(h.path)).map((h) => h.path)));
    else if (is("copy") && paths.length) setClipboard({ paths, op: "copy" });
    else if (is("cut") && paths.length) setClipboard({ paths, op: "move" });
    else if (is("paste")) paste();
    else if (is("copyPath") && paths.length) void navigator.clipboard.writeText(paths.join("\n"));
    else handled = false;
    if (handled) {
      e.preventDefault();
      e.stopPropagation();
    }
  };

  // ---- Right-click ----------------------------------------------------------
  // The same entries as the menu in a folder (pin, share, send to, compress, rename, terminal,
  // custom actions, the system's own entries...), plus the ones that only make sense here.
  const menuTicket = useRef(0);
  const { fetchFor, peek } = useShellItems();
  const buildMenu = (picked: Hit[], shell: MenuItem[] = []): MenuItem[] => {
    const paths = picked.map((p) => p.path);
    const one = picked.length === 1 ? picked[0] : null;
    const dest = one?.isDir ? one.path : scope;
    const { pins, places, drives, settings: cfg } = useStore.getState();
    const pinned = one ? pins.some((x) => x.path === one.path) : false;
    const startTransfer = useStore.getState().startTransfer;
    const here = new Set(paths.map((x) => parentPath(x)));
    const sendTo: MenuItem[] = [
      ...places.filter((x) => ["Desktop", "Documents", "Downloads"].includes(x.label)).map((x) => ({ label: x.label, path: x.path, icon: "folderOpen" })),
      ...drives.filter((d) => d.online && !d.readOnly && d.mount !== "/").map((d) => ({ label: d.name, path: d.mount, icon: d.media === "network" ? "network" : "drive" })),
    ]
      .filter((d) => !here.has(d.path))
      .map((d) => ({ id: `sendto-${d.path}`, label: d.label, icon: d.icon, run: () => void startTransfer(paths, d.path, "copy") }));
    const custom: MenuItem[] = (cfg?.customActions ?? [])
      .filter((a) => {
        if (!picked.length) return false;
        if (a.appliesTo === "file" && picked.some((e) => e.isDir)) return false;
        if (a.appliesTo === "folder" && picked.some((e) => !e.isDir)) return false;
        const exts = a.extensions.split(",").map((x) => x.trim().toLowerCase().replace(/^\./, "")).filter(Boolean);
        return !exts.length || picked.every((e) => !e.isDir && exts.includes(e.name.split(".").pop()?.toLowerCase() ?? ""));
      })
      .map((a) => ({ id: `custom-${a.id}`, label: a.label, icon: "newItem", run: () => void api.runCustomAction(a.id, paths).catch((err) => showToast(String(err))) }));
    const dirOf = (h: Hit) => (h.isDir ? h.path : (parentPath(h.path) ?? h.path));
    const terminal = (dir: string, mode: "here" | "admin") => api.openTerminal(dir, mode).catch((e) => showToast(String(e)));
    const rename = async (h: Hit) => {
      const name = await promptText("Rename", h.name);
      if (!name || name === h.name) return;
      const made = await renamePath(h.path, name);
      if (!made) return;
      setResult((cur) => (cur ? { ...cur, hits: cur.hits.map((x) => (x.path === h.path ? { ...x, path: made, name } : x)) } : cur));
      setSelected(new Set([made]));
    };
    const items: (MenuItem | false | null | undefined)[] = [
      one && { id: "open", label: "Open", shortcut: sk("open"), run: () => open(one) },
      one?.isDir && { id: "openNewTab", label: "Open in new tab", run: () => newTab(one.path, { background: true }) },
      one && !one.isDir && { id: "openWith", label: "Open with…", run: () => useStore.getState().chooseApp(one.path) },
      one && { id: "reveal", label: "Open containing folder", icon: "folderOpen", run: () => reveal(one) },
      one && { id: "revealNewTab", label: "Open containing folder in new tab", run: () => { const d = parentPath(one.path); if (d) newTab(d, { background: true }); } },
      ...shell.map((m, i) => (i === 0 ? { ...m, separatorBefore: true } : m)),
      ...custom.map((m, i) => (i === 0 ? { ...m, separatorBefore: true } : m)),
      one && { id: "pin", label: pinned ? "Unpin from sidebar" : "Pin to sidebar", icon: "pin", separatorBefore: shell.length === 0 && custom.length === 0, run: () => useStore.getState().togglePin(one.path, !one.isDir) },
      { id: "copyPath", label: "Copy as path", icon: "copy", run: () => void navigator.clipboard.writeText(paths.join("\n")) },
      {
        id: "share",
        label: "Share",
        icon: "share",
        children: [
          { id: "share-link", label: "Temporary download link…", icon: "share", run: () => useStore.setState({ shareFor: paths }) },
          { id: "share-path", separatorBefore: true, label: "Copy as path", run: () => void navigator.clipboard.writeText(paths.join("\n")) },
          { id: "share-name", label: "Copy name", run: () => void navigator.clipboard.writeText(picked.map((x) => x.name).join("\n")) },
        ],
      },
      sendTo.length > 0 && { id: "sendTo", label: "Send to", icon: "forward", children: sendTo },
      { id: "archive-zip", label: "Compress to ZIP", icon: "archive", run: () => void compressPaths(paths) },
      one && !one.isDir && isArchiveName(one.name) && { id: "archive-to", label: `Extract all to "${one.name.replace(/(\.tar)?\.[^.]+$/i, "")}"`, icon: "archive", run: () => void extractArchive(one.path, false) },
      one && !one.isDir && isArchiveName(one.name) && { id: "archive-here", label: "Extract here", icon: "archive", run: () => void extractArchive(one.path, true) },
      !one &&
        picked.filter((x) => !x.isDir && isArchiveName(x.name)).length > 0 && {
          id: "archive-extractMany",
          label: `Extract all (${picked.filter((x) => !x.isDir && isArchiveName(x.name)).length})`,
          icon: "archive",
          run: () => {
            for (const x of picked.filter((item) => !item.isDir && isArchiveName(item.name))) {
              void extractArchive(x.path, false);
            }
          },
        },
      { id: "cut", label: "Cut", icon: "cut", shortcut: sk("cut"), separatorBefore: true, run: () => setClipboard({ paths, op: "move" }) },
      { id: "copy", label: "Copy", icon: "copy", shortcut: sk("copy"), run: () => setClipboard({ paths, op: "copy" }) },
      { id: "paste", label: one?.isDir ? "Paste into this folder" : "Paste", icon: "paste", shortcut: sk("paste"), disabled: !dest, run: () => dest && void pasteInto(dest) },
      one && { id: "createShortcut", label: "Create shortcut", separatorBefore: true, run: () => void api.createShortcut(one.path).then(() => showToast("Shortcut created.")).catch((e) => showToast(String(e))) },
      { id: "delete", label: "Delete", icon: "trash", shortcut: sk("delete"), run: () => void deletePaths(paths) },
      { id: "deletePermanent", label: "Delete permanently", shortcut: skShift("delete"), danger: true, run: () => void deletePaths(paths, true) },
      one && { id: "rename", label: "Rename", shortcut: sk("rename"), icon: "rename", run: () => void rename(one) },
      one && { id: "terminal", label: "Open terminal here", icon: "terminal", separatorBefore: true, run: () => void terminal(dirOf(one), "here") },
      one && { id: "terminalAdmin", label: "Open terminal as administrator", run: () => void terminal(dirOf(one), "admin") },
      one?.isDir && { id: "analyze", label: "Analyze disk usage", icon: "chart", run: () => navigate(analyzeLocation(one.path)) },
      one && !isRemote(one.path) && { id: "permissions", label: "Permissions", icon: "shield", separatorBefore: true, run: () => useStore.getState().showPermissions(one.path) },
      { id: "properties", label: "Properties", icon: "info", separatorBefore: !one || isRemote(one.path), run: () => useStore.setState({ properties: paths }) },
      one?.isDir && { id: "lock", label: "Lock with passcode…", icon: "lock", separatorBefore: true, run: () => useStore.getState().openLockDialog(one.path) },
    ];
    const hidden = new Set(cfg?.contextMenu.hidden ?? []);
    return items.filter((i): i is MenuItem => !!i && !hidden.has(i.id) && !hidden.has(i.id.replace(/-.*/, "")));
  };

  const showMenu = (x: number, y: number, h: Hit) => {
    let picked = chosen();
    if (!selected.has(h.path)) {
      picked = [h];
      setSelected(new Set([h.path]));
    }
    const ticket = ++menuTicket.current;
    const wantsShell = settings.general.shellExtras && !picked.some((p) => isRemote(p.path));
    const remembered = wantsShell ? peek(picked.map((p) => p.path), false) : null;
    openGlobalContextMenu(x, y, buildMenu(picked, remembered ?? undefined));
    // The system's own entries arrive a moment later; the menu never waits for them.
    if (!wantsShell) return;
    void fetchFor(picked.map((p) => p.path), false).then((shell) => {
      if (ticket !== menuTicket.current || shell.length === 0 || sameShell(remembered, shell)) return;
      updateGlobalContextMenu(buildMenu(picked, shell));
    });
  };

  // ---- Dragging: the whole selection travels, like in a folder -----------------
  const dragPayload = (h: Hit): DragPayload => {
    const group = selected.has(h.path) ? hits.filter((x) => selected.has(x.path)) : [h];
    return { paths: group.map((x) => x.path), dirs: group.map((x) => x.isDir), label: group.length === 1 ? group[0].name : `${group.length} items` };
  };

  const cutPaths = clipboard?.op === "move" ? new Set(clipboard.paths) : null;
  const ms = result ? (result.elapsedMs < 10 ? result.elapsedMs.toFixed(1) : Math.round(result.elapsedMs)) : 0;
  const count = `${formatCount(hits.length)}${!narrowed && hits.length >= settings.search.limit ? "+" : ""} result${hits.length === 1 ? "" : "s"}${
    narrowed && all.length !== hits.length ? ` of ${formatCount(all.length)}` : ""
  }`;
  const summary = error
    ? error
    : !result
      ? "Searching…"
      : result.searching
        ? `${hits.length > 0 ? `${count} so far · ` : ""}Searching…${scanned > 0 ? ` (${formatCount(scanned)} items checked)` : ""}`
        : `${count} in ${ms} ms · ${formatCount(result.searchedEntries)} items searched ${
            result.source === "index" ? "from the index" : "by reading the folder"
          }${result.complete ? "" : " (partial)"}`;
  const selectedBytes = chosen().reduce((n, h) => n + (h.isDir ? 0 : h.size), 0);

  const headerCell = (key: HitSortKey, label: string, cls: string) => (
    <div className={`cell ${cls} header-cell`} role="columnheader" aria-sort={sort.key === key ? (sort.asc ? "ascending" : "descending") : undefined}
      onClick={() => setSort({ key, asc: sort.key === key ? !sort.asc : true })}>
      {label}
      {sort.key === key && <span className="sort-arrow">{sort.asc ? "▲" : "▼"}</span>}
    </div>
  );

  return (
    <div className="file-view search-view">
      <div className="search-summary">
        <button className="icon-button search-close" aria-label="Close search" title="Close search and show the folder" onClick={() => useStore.getState().closeSearch()}>
          <Icon name="close" size={12} />
        </button>
        <span>{summary}</span>
        <span className="muted">
          {scope ? `in ${scope}` : "everywhere indexed"}
          {indexStatus?.state === "scanning" ? ` · indexing drives (${indexStatus.drivesReady} of ${indexStatus.drivesTotal} ready)` : ""}
        </span>
      </div>
      <div className="search-controls">
        <label>
          Sort
          <Select
            ariaLabel="Sort"
            value={sort.key}
            options={HIT_SORTS.map(([k, l]) => ({ value: k, label: l }))}
            onChange={(v) => setSort({ key: v as HitSortKey, asc: true })}
          />
        </label>
        <button className="icon-button" aria-label={sort.asc ? "Ascending" : "Descending"} title={sort.asc ? "Ascending (click for descending)" : "Descending (click for ascending)"} onClick={() => setSort({ ...sort, asc: !sort.asc })}>
          {sort.asc ? "▲" : "▼"}
        </button>
        <label>
          Type
          <Select
            ariaLabel="Type"
            value={filter.notKinds[0] ? `!${filter.notKinds[0]}` : filter.kinds[0] ?? ""}
            options={[
              { value: "", label: "All" },
              ...kindFacets.map(([k, n]) => ({ value: k, label: `${k} (${n})`, group: "Is" })),
              ...kindFacets.map(([k, n]) => ({ value: `!${k}`, label: `not ${k} (${all.length - n})`, group: "Is not" })),
            ]}
            onChange={(v) => {
              if (v.startsWith("!")) {
                const k = v.slice(1);
                setFilter({ notKinds: [k], kinds: filter.kinds.filter((x) => x !== k) });
              } else {
                setFilter({ kinds: v ? [v] : [], notKinds: v ? filter.notKinds.filter((x) => x !== v) : [] });
              }
            }}
          />
        </label>
        <label>
          Size
          <Select
            ariaLabel="Size"
            value={filter.notSize !== "any" ? `!${filter.notSize}` : filter.size}
            options={[
              { value: "any", label: "Any" },
              { value: "empty", label: "Empty", group: "Is" },
              { value: "small", label: "Under 1 MB", group: "Is" },
              { value: "medium", label: "1 – 100 MB", group: "Is" },
              { value: "large", label: "Over 100 MB", group: "Is" },
              { value: "!empty", label: "Not empty", group: "Is not" },
              { value: "!small", label: "Not under 1 MB", group: "Is not" },
              { value: "!medium", label: "Not 1 – 100 MB", group: "Is not" },
              { value: "!large", label: "Not over 100 MB", group: "Is not" },
            ]}
            onChange={(v) => {
              if (v.startsWith("!")) setFilter({ size: "any", notSize: v.slice(1) });
              else setFilter({ size: v, notSize: "any" });
            }}
          />
        </label>
        <label>
          Modified
          <Select
            ariaLabel="Modified"
            value={filter.notModified !== "any" ? `!${filter.notModified}` : filter.modified}
            options={[
              { value: "any", label: "Any time" },
              { value: "today", label: "Today", group: "Is" },
              { value: "week", label: "Past week", group: "Is" },
              { value: "month", label: "Past month", group: "Is" },
              { value: "year", label: "Past year", group: "Is" },
              { value: "older", label: "Older than a year", group: "Is" },
              { value: "!today", label: "Not today", group: "Is not" },
              { value: "!week", label: "Not in the past week", group: "Is not" },
              { value: "!month", label: "Not in the past month", group: "Is not" },
              { value: "!year", label: "Not in the past year", group: "Is not" },
              { value: "!older", label: "Not older than a year", group: "Is not" },
            ]}
            onChange={(v) => {
              if (v.startsWith("!")) setFilter({ modified: "any", notModified: v.slice(1) });
              else setFilter({ modified: v, notModified: "any" });
            }}
          />
        </label>
        <label>
          Name is not
          <input className="text-input" value={filter.notText} placeholder="doesn't contain" onChange={(e) => setFilter({ notText: e.target.value })} />
        </label>
        {narrowed && <button className="link-button" onClick={() => setFilter(null)}>Clear filters</button>}
      </div>
      {busy && <div className="loading-bar" />}
      <div ref={scroller} className="file-scroller" tabIndex={0} onKeyDown={onKeyDown} onMouseDown={startBand}>
        {result && hits.length === 0 ? (
          result.searching ? (
            <div className="empty-state">
              <strong>Searching…</strong>
              <span>Checking folders and index…</span>
            </div>
          ) : (
            <div className="empty-state">
              <strong>{narrowed && all.length ? "Nothing matches the filters" : `No matches for "${query}"`}</strong>
              <span>{narrowed && all.length ? `${formatCount(all.length)} found before filtering` : "Filters: ext:pdf · type:folder · size:>10mb · wildcards like *.txt"}</span>
            </div>
          )
        ) : isGridView ? (
          <div className="file-grid" data-view={viewLevel} style={{ gridTemplateColumns: `repeat(auto-fill, minmax(${thumbSize + 36}px, 1fr))` }}>
            {hits.slice(0, 2000).map((h, i) => (
              <div
                key={h.path}
                className="file-tile"
                data-dir={h.isDir || undefined}
                data-selected={selected.has(h.path) || undefined}
                data-cut={cutPaths?.has(h.path) || undefined}
                data-drop={h.isDir ? "folder" : undefined}
                data-drop-path={h.isDir ? h.path : undefined}
                title={h.path}
                onPointerDown={(ev) => {
                  if (ev.ctrlKey || ev.shiftKey || ev.metaKey) return;
                  beginDrag(ev, () => {
                    if (!selected.has(h.path)) setSelected(new Set([h.path]));
                    return dragPayload(h);
                  });
                }}
                onMouseDown={(ev) => {
                  ev.stopPropagation();
                  if (ev.button !== 0) return;
                  select(i, ev);
                  scroller.current?.focus({ preventScroll: true });
                }}
                onDoubleClick={() => open(h)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  showMenu(e.clientX, e.clientY, h);
                }}
              >
                <div className="tile-thumb" style={{ width: thumbSize, height: thumbSize }}>
                  <Thumb
                    path={h.path}
                    name={h.name}
                    isDir={h.isDir}
                    modified={h.modified}
                    size={thumbSize}
                    iconSize={Math.max(24, Math.min(thumbSize, 64))}
                    view={viewLevel as "small" | "medium" | "large" | "xl"}
                    rowIndex={i}
                  />
                </div>
                <span className="file-name">{h.name}</span>
                <span className="muted tile-sub" style={{ fontSize: 11, opacity: 0.65 }}>{parentPath(h.path)}</span>
              </div>
            ))}
          </div>
        ) : (
          <>
            <div className="file-header search-header" role="row" onMouseDown={(e) => e.stopPropagation()}>
              {headerCell("name", "Name", "cell-name")}
              <div className="cell cell-path header-cell">Folder</div>
              {headerCell("modified", "Date modified", "cell-date")}
              {headerCell("size", "Size", "cell-size")}
            </div>
            <div className="file-rows" style={{ height: virtualizer.getTotalSize() }}>
              {virtualizer.getVirtualItems().map((row) => {
                const h = hits[row.index];
                const i = row.index;
                return (
                  <div
                    key={h.path}
                    className="file-row search-row"
                    data-alt={(row.index & 1) === 1 || undefined}
                    data-dir={h.isDir || undefined}
                    style={{ transform: `translateY(${row.start}px)`, height: rowHeight }}
                    data-selected={selected.has(h.path) || undefined}
                    data-cut={cutPaths?.has(h.path) || undefined}
                    data-drop={h.isDir ? "folder" : undefined}
                    data-drop-path={h.isDir ? h.path : undefined}
                    onPointerDown={(ev) => {
                      if (ev.ctrlKey || ev.shiftKey || ev.metaKey) return;
                      beginDrag(ev, () => {
                        if (!selected.has(h.path)) setSelected(new Set([h.path]));
                        return dragPayload(h);
                      });
                    }}
                    onMouseDown={(ev) => {
                      ev.stopPropagation();
                      collapseOnClick.current = null;
                      if (ev.button !== 0) return;
                      const needClicks = h.isDir
                        ? resolveFolderOpenClicks(
                            settings.advanced["files.folderOpenClicks"],
                            adv<boolean>(settings, "files.singleClickFolders"),
                            adv<boolean>(settings, "files.singleClickOpen"),
                            Object.prototype.hasOwnProperty.call(settings.advanced, "files.folderOpenClicks"),
                          )
                        : adv<boolean>(settings, "files.singleClickOpen")
                          ? 1
                          : 2;
                      if (needClicks > 1 && doublePress.onMouseDown(ev, h.path, needClicks)) {
                        cancelPendingDrag();
                        ev.preventDefault();
                        open(h);
                        return;
                      }
                      const plain = !ev.ctrlKey && !ev.shiftKey && !ev.metaKey;
                      if (plain && selected.size > 1 && selected.has(h.path) && adv<boolean>(settings, "files.keepSelectionOnDrag")) {
                        collapseOnClick.current = h.path;
                        cursor.current = i;
                      } else select(i, ev);
                      scroller.current?.focus({ preventScroll: true });
                    }}
                    onClick={(ev) => {
                      if (collapseOnClick.current === h.path) {
                        collapseOnClick.current = null;
                        select(i, { ctrlKey: false, metaKey: false, shiftKey: false });
                      }
                      const single = h.isDir
                        ? resolveFolderOpenClicks(
                            settings.advanced["files.folderOpenClicks"],
                            adv<boolean>(settings, "files.singleClickFolders"),
                            adv<boolean>(settings, "files.singleClickOpen"),
                            Object.prototype.hasOwnProperty.call(settings.advanced, "files.folderOpenClicks"),
                          ) === 1
                        : adv<boolean>(settings, "files.singleClickOpen");
                      if (single && ev.button === 0 && !ev.ctrlKey && !ev.shiftKey && !ev.metaKey) open(h);
                    }}
                    onDoubleClick={() => {
                      const needClicks = h.isDir
                        ? resolveFolderOpenClicks(
                            settings.advanced["files.folderOpenClicks"],
                            adv<boolean>(settings, "files.singleClickFolders"),
                            adv<boolean>(settings, "files.singleClickOpen"),
                            Object.prototype.hasOwnProperty.call(settings.advanced, "files.folderOpenClicks"),
                          )
                        : adv<boolean>(settings, "files.singleClickOpen")
                          ? 1
                          : 2;
                      if (needClicks === 2 && doublePress.shouldRunDoubleClick(h.path)) open(h);
                    }}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      showMenu(e.clientX, e.clientY, h);
                    }}
                  >
                    <div className="cell cell-name">
                      <FileIcon kind={kindOf(h.name, h.isDir)} name={h.name} />
                      <span className="file-name">{h.name}</span>
                    </div>
                    <div className="cell cell-path" title={h.path}>
                      {parentPath(h.path)}
                    </div>
                    <div className="cell cell-date">{formatDate(h.modified)}</div>
                    <div className="cell cell-size">{h.isDir ? "" : formatSize(h.size)}</div>
                  </div>
                );
              })}
            </div>
          </>
        )}
        {bandVisible && <div ref={bandRef} className="select-band" data-closing={bandClosing || undefined} />}
      </div>
      {selected.size > 0 && (
        <div className="search-selection">
          {selected.size} selected{selectedBytes ? ` · ${formatSize(selectedBytes)}` : ""}
        </div>
      )}
    </div>
  );
}
