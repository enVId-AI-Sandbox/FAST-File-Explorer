// The larger settings controls: theme gallery, imports, layout editor,
// storage, shortcuts, custom actions and the raw settings editor.

import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { Fragment, memo, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { api, type AccessProfileSummary, type CopyMethod, type DirectoryStorageProfile, type MethodsReport, type DefaultFmStatus, type ForgetReport, type Asset, type AssetKind, type CacheEntry, type CustomAction, type UserCommand, type HistoryInfo, type CrashLog } from "../api";
import { dropThumbCache } from "./Thumb";
import { clearInstantListingCache } from "../util/instantListingCache";
import { clearSessionSizes } from "../util/sessionFolderSizes";
import { clearFolderFillCache } from "../util/folderFill";
import { forgetSniffed } from "../util/sniffCache";
import { getSettingsCache, invalidateSettingsCache, setSettingsCache } from "../util/settingsCache";
import { baseName, isRemote, joinPath, parentPath } from "../util/path";
import { KEYS_OFF, KEY_COMMANDS, KEY_GROUPS, MOUSE_BINDABLE, PICKER_KEYS, clashesOf, comboFrom, comboOf, commandById, keyFor, mouseComboOf, offList, piecesOf, type KeyCommand, type Pieces } from "../settings/keys";
import { adv } from "../settings/advanced";
import { ask, useStore } from "../store";
import { Select } from "./CustomSelect";
import { saveViews } from "../folderViews";
import { MEMORY_ASPECTS, scopeKey, scopeOf, type MemoryScope } from "../util/folderMemory";
import { formatCount, formatSize } from "../util/format";
import {
  STORAGE_HISTORY_LEN,
  StorageActivityStore,
  describeClearCache,
  formatBytesRate,
  formatColumnRate,
  formatItemsRate,
  formatWritesRate,
  type StorageColumn,
} from "../util/storageActivity";
import { ALL_METHODS, METHOD_NAME, METHOD_NOTE, jobGroup } from "../util/methods";
import { isMobileOs, openAppDefaults, saveTextFileToDevice } from "../util/native";
import { pickFolder } from "../util/pickFile";
import { BugReportModal } from "./BugReportModal";
import { RULES_KEY, cacheRules } from "../util/cacheRules";
import { DOCK_LABEL, PANELS, PRESETS, moveTo, nudge, panelsAt, type Dock } from "../util/layout";
import { THEMES } from "../util/themes";
import { FONTS } from "../useAppearance";
import { FONT_AREAS, fontStack, importedFamily } from "../util/fontAreas";
import { patchPanel, useLayout } from "./Layout";

// ---------------------------------------------------------------------------
// Themes
// ---------------------------------------------------------------------------

export function ThemeGallery() {
  const theme = useStore((s) => s.settings!.appearance.theme);
  const { updateSettings } = useStore.getState();
  const pick = (id: string) => updateSettings((s) => void (s.appearance.theme = id));
  return (
    <div className="theme-gallery" role="radiogroup" aria-label="Color theme">
      <button className="theme-card" role="radio" aria-checked={theme === "system"} data-on={theme === "system" || undefined} onClick={() => pick("system")}>
        <span className="theme-swatch" style={{ background: "linear-gradient(135deg,#1c1c1c 50%,#eef1f5 50%)" }} />
        <strong>Match system</strong>
        <span className="muted">Light or dark with your OS</span>
      </button>
      {THEMES.map((t) => (
        <button key={t.id} className="theme-card" role="radio" aria-checked={theme === t.id} data-on={theme === t.id || undefined} onClick={() => pick(t.id)}>
          <span className="theme-swatch" style={{ background: t.swatch[0] }}>
            <span style={{ background: t.swatch[1] }} />
            <i style={{ background: t.swatch[2] }} />
            <b style={{ background: t.swatch[3] }} />
          </span>
          <strong>{t.name}</strong>
          <span className="muted">{t.dark ? "Dark" : "Light"}</span>
        </button>
      ))}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Imported assets
// ---------------------------------------------------------------------------

function useAssets(kind: AssetKind) {
  const [assets, setAssets] = useState<Asset[]>([]);
  const reload = () => void api.listAssets(kind).then(setAssets).catch(() => {});
  useEffect(reload, [kind]); // eslint-disable-line react-hooks/exhaustive-deps
  return { assets, reload };
}

const FILTERS: Record<AssetKind, { name: string; extensions: string[] }> = {
  font: { name: "Fonts", extensions: ["ttf", "otf", "woff", "woff2"] },
  css: { name: "Style sheets", extensions: ["css"] },
  image: { name: "Pictures", extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp"] },
};

/** The fonts installed on this computer (looked up once). */
let installedFonts: Promise<{ name: string; fixedWidth: boolean }[]> | null = null;
export function useInstalledFonts() {
  const [fonts, setFonts] = useState<{ name: string; fixedWidth: boolean }[]>([]);
  useEffect(() => {
    installedFonts ??= api.listFonts().then((f) => f ?? []).catch(() => []);
    let alive = true;
    void installedFonts.then((f) => alive && setFonts(f));
    return () => {
      alive = false;
    };
  }, []);
  return fonts;
}

export function FontPicker() {
  const font = useStore((s) => s.settings!.appearance.style.font);
  const { assets } = useAssets("font");
  const installed = useInstalledFonts();
  const set = (v: string) => useStore.getState().updateSettings((s) => void (s.appearance.style.font = v));
  const options = [
    ...FONTS.map((f) => ({ value: f.id, label: f.name })),
    ...assets.map((a) => ({ value: `imported:${a.name}`, label: `${a.name} (imported)`, group: "Imported" })),
    ...installed.map((f) => ({ value: `installed:${f.name}`, label: f.name, group: "Installed on this device" })),
    ...(font.startsWith("installed:") && !installed.some((f) => `installed:${f.name}` === font) ? [{ value: font, label: font.slice(10) }] : []),
    ...(font.startsWith("imported:") && !assets.some((a) => `imported:${a.name}` === font) ? [{ value: font, label: `${font.slice(9)} (missing)` }] : []),
  ];
  return <Select ariaLabel="Font" value={font} options={options} onChange={set} />;
}

/** A drop-down of fonts: the default, the installed ones (only fixed-width ones when asked) and the imported ones. */
export function FontSelect({ id, label, value, onChange, fixedWidth, defaultLabel }: { id?: string; label: string; value: string; onChange: (v: string) => void; fixedWidth?: boolean; defaultLabel: string }) {
  const installed = useInstalledFonts();
  const { assets } = useAssets("font");
  const list = installed.filter((f) => !fixedWidth || f.fixedWidth);
  const known = !value || list.some((f) => f.name === value) || assets.some((a) => `imported:${a.name}` === value);
  const options = [
    { value: "", label: defaultLabel },
    ...(!known ? [{ value, label: value.startsWith("imported:") ? `${value.slice(9)} (missing)` : `${value} (not found)` }] : []),
    ...assets.map((a) => ({ value: `imported:${a.name}`, label: a.name, group: "Imported" })),
    ...list.map((f) => ({ value: f.name, label: f.name, group: fixedWidth ? "Fixed-width fonts" : "Installed fonts" })),
  ];
  return <Select id={id} ariaLabel={label} value={value} options={options} onChange={onChange} />;
}

/** A font for each major part of the app, from the installed fonts or the imported ones. */
export function FontAreasPanel() {
  const installed = useInstalledFonts();
  const advanced = useStore((s) => s.settings!.advanced);
  const set = (key: string, value: string) => useStore.getState().updateSettings((s) => void (s.advanced = { ...s.advanced, [key]: value }));
  return (
    <div className="font-areas">
      <p className="muted">Choose from the fonts installed on this computer, or from the fonts you imported. Parts that show paths and code, and the terminal, list only fixed-width fonts, which keep every letter in a cell of the same size.</p>
      {FONT_AREAS.map((a) => {
        const value = String(advanced?.[a.key] ?? "");
        const preview = fontStack(value, a.fallback, value.startsWith("imported:") ? importedFamily(value.slice(9)) : null);
        return (
          <div key={a.id} className="font-area">
            <label htmlFor={`font-${a.id}`}>{a.label}</label>
            <FontSelect id={`font-${a.id}`} label={a.label} value={value} onChange={(v) => set(a.key, v)} fixedWidth={a.fixedWidth} defaultLabel={a.fixedWidth ? "Default fixed-width font" : "Same as the app"} />
            <button className="secondary" disabled={!value} onClick={() => set(a.key, "")}>
              Reset
            </button>
            <div className="font-sample" style={preview ? { fontFamily: preview } : undefined}>
              {a.sample}
            </div>
          </div>
        );
      })}
      {installed.length === 0 && <p className="muted">The list of installed fonts is not available here.</p>}
    </div>
  );
}

function AssetList({ kind, title, hint }: { kind: AssetKind; title: string; hint: string }) {
  const style = useStore((s) => s.settings!.appearance.style);
  const { updateSettings, showToast } = useStore.getState();
  const { assets, reload } = useAssets(kind);

  const add = async () => {
    try {
      const picked = await openDialog({ multiple: true, filters: [FILTERS[kind]], title: `Import ${title.toLowerCase()}` });
      const files = picked == null ? [] : Array.isArray(picked) ? picked : [picked];
      for (const f of files) await api.importAsset(kind, f);
      if (files.length) {
        reload();
        showToast(`Imported ${files.length} file${files.length === 1 ? "" : "s"}.`);
      }
    } catch (e) {
      showToast(String(e));
    }
  };

  const remove = async (name: string) => {
    await api.deleteAsset(kind, name).catch((e) => showToast(String(e)));
    updateSettings((s) => {
      s.appearance.style.enabledSheets = s.appearance.style.enabledSheets.filter((x) => x !== name);
      if (s.appearance.style.font === `imported:${name}`) s.appearance.style.font = "system";
      if (s.appearance.style.backgroundImage === name) {
        s.appearance.style.backgroundImage = "";
        if (s.appearance.style.background === "image") s.appearance.style.background = "gradient";
      }
    });
    reload();
  };

  return (
    <div className="asset-list">
      <div className="section-head">
        <h4 className="grow">{title}</h4>
        <button className="secondary" onClick={() => void add()}>
          Import…
        </button>
      </div>
      <p className="muted">{hint}</p>
      {assets.length === 0 && <p className="muted">Nothing imported yet.</p>}
      {assets.map((a) => (
        <div key={a.name} className="asset-row">
          <span className="grow file-name">{a.name}</span>
          <span className="muted">{formatSize(a.bytes)}</span>
          {kind === "css" && (
            <label className="inline-toggle">
              <input
                type="checkbox"
                checked={style.enabledSheets.includes(a.name)}
                onChange={(e) =>
                  updateSettings((s) => {
                    const list = s.appearance.style.enabledSheets.filter((x) => x !== a.name);
                    s.appearance.style.enabledSheets = e.target.checked ? [...list, a.name] : list;
                  })
                }
              />
              On
            </label>
          )}
          {kind === "font" && (
            <button className="secondary" onClick={() => updateSettings((s) => void (s.appearance.style.font = `imported:${a.name}`))}>
              {style.font === `imported:${a.name}` ? "In use" : "Use"}
            </button>
          )}
          {kind === "image" && (
            <button
              className="secondary"
              onClick={() =>
                updateSettings((s) => {
                  s.appearance.style.backgroundImage = a.name;
                  s.appearance.style.background = "image";
                })
              }
            >
              {style.background === "image" && style.backgroundImage === a.name ? "In use" : "Use as background"}
            </button>
          )}
          <button className="icon-button danger" aria-label={`Remove ${a.name}`} title="Remove" onClick={() => void remove(a.name)}>
            ✕
          </button>
        </div>
      ))}
    </div>
  );
}

export function ImportsManager() {
  return (
    <div className="imports">
      <AssetList kind="font" title="Fonts" hint="TrueType, OpenType or WOFF files." />
      <AssetList kind="css" title="Style sheets" hint="CSS files layered on top of the theme, in the order shown." />
      <AssetList kind="image" title="Background pictures" hint="PNG, JPEG, WebP, GIF or BMP." />
    </div>
  );
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

export function LayoutEditor() {
  const [layout, setLayout] = useLayout();
  const chips = (d: Dock) =>
    panelsAt(layout, d).map((id) => (
      <span key={id} className="layout-chip">
        {PANELS.find((p) => p.id === id)?.label ?? id}
      </span>
    ));
  return (
    <div className="layout-editor">
      <div className="layout-presets">
        {PRESETS.map((p) => (
          <button key={p.id} className="secondary" title={p.description} onClick={() => setLayout(structuredClone(p.layout))}>
            {p.name}
          </button>
        ))}
      </div>

      <div className="layout-diagram" aria-label="Preview of the window layout">
        <div className="ld-top">{chips("top")}</div>
        <div className="ld-middle">
          <div className="ld-left">{chips("left")}</div>
          <div className="ld-center">
            Files
            <div className="ld-float">{chips("float")}</div>
          </div>
          <div className="ld-right">{chips("right")}</div>
        </div>
        <div className="ld-bottom">{chips("bottom")}</div>
      </div>
      <p className="muted">
        Pop-out: {panelsAt(layout, "popout").map((id) => PANELS.find((p) => p.id === id)?.label ?? id).join(", ") || "none"} · Hidden:{" "}
        {panelsAt(layout, "hidden").map((id) => PANELS.find((p) => p.id === id)?.label ?? id).join(", ") || "none"}
      </p>

      <table className="layout-table">
        <tbody>
          {PANELS.map((info) => {
            const st = layout[info.id];
            return (
              <tr key={info.id}>
                <th scope="row">{info.label}</th>
                <td>
                  <Select
                    ariaLabel={`${info.label} position`}
                    value={st.dock}
                    options={info.docks.map((d) => ({ value: d, label: DOCK_LABEL[d] }))}
                    onChange={(v) => setLayout(moveTo(layout, info.id, v as Dock, v === "float" ? { x: 140, y: 140 } : undefined))}
                  />
                </td>
                <td>
                  <button className="icon-button" aria-label={`Move ${info.label} earlier`} title="Earlier" onClick={() => setLayout(nudge(layout, info.id, -1))}>
                    ↑
                  </button>
                  <button className="icon-button" aria-label={`Move ${info.label} later`} title="Later" onClick={() => setLayout(nudge(layout, info.id, 1))}>
                    ↓
                  </button>
                </td>
                <td>
                  <label className="inline-toggle">
                    <input type="checkbox" checked={st.collapsed} disabled={info.id === "sidebar"} onChange={(e) => setLayout(patchPanel(layout, info.id, { collapsed: e.target.checked }))} />
                    Collapsed
                  </label>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>

      <div className="button-row">
        <button
          className="primary"
          onClick={() => {
            // The arranging happens on the main window, so a detached Settings
            // goes back there first and the button is pressed again.
            if (useStore.getState().isSecondary) void api.reattach("settings");
            else useStore.setState({ settingsOpen: false, layoutEdit: true });
          }}
        >
          Arrange on screen
        </button>
        <button className="secondary" onClick={() => setLayout(structuredClone(PRESETS[0].layout))}>
          Reset layout
        </button>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

/** What each kind of job is carried out with, right now and in general. */
const OTHER_OPERATIONS: { label: string; kind?: string; method: string }[] = [
  { label: "Move inside one drive", method: "Rename: nothing is copied" },
  { label: "Delete permanently", kind: "delete", method: "Direct removal, in parallel" },
  { label: "Move to the Recycle Bin / Trash", kind: "trash", method: "The operating system, one item at a time" },
  { label: "Compress to a zip", kind: "compress", method: "Built-in zip writer" },
  { label: "Unpack an archive", kind: "extract", method: "Built-in readers; 7-Zip or bsdtar for rar, cab, iso and the like" },
  { label: "Copy into or out of an archive", method: "Built-in archive reader and writer" },
  { label: "Servers and phones", method: "SFTP over SSH, FTP, WebDAV or MTP, by the kind of server" },
  { label: "Updates", method: "HTTPS download from GitHub" },
];

/** Which way every kind of job is being done, what can be used, and how each has done. */
export function TransferMethodsPanel() {
  const [report, setReport] = useState<MethodsReport | null>(() => getSettingsCache().transferMethods);
  const transfers = useStore((s) => s.transfers);
  const deletes = useStore((s) => s.deletes);
  const last = useStore((s) => s.lastMethods);
  const chosen = useStore((s) => s.settings?.transfer.method ?? "auto");
  useEffect(() => {
    void api.transferMethods().then((r) => {
      setSettingsCache({ transferMethods: r });
      setReport(r);
    }).catch(() => {});
  }, [Object.keys(transfers).length, Object.keys(deletes).length]);
  const live = Object.values(transfers).filter((p) => p.phase === "running" || p.phase === "paused" || p.phase === "scanning");
  const others = Object.values(deletes).filter((p) => p.phase === "running" || p.phase === "scanning");
  const stat = (m: CopyMethod) => report?.stats.find((s) => s.method === m);
  const kindStat = (k?: string) => (k ? report?.jobs.find((j) => j.kind === k) : undefined);
  const lastEntries = Object.entries(last);
  return (
    <div className="methods-panel">
      <dl className="details-list transfer-facts">
        <dt>Copy method setting</dt>
        <dd>{chosen === "auto" ? "Automatic: learns which method is fastest for each pair of drives" : `Always ${METHOD_NAME[chosen as CopyMethod] ?? chosen}, where it can run`}</dd>
        <dt>In use now</dt>
        <dd>
          {live.length + others.length === 0 && <span className="muted">Nothing is running.</span>}
          {live.map((p) => (
            <div key={`t${p.id}`} data-testid="method-live">
              <strong>{p.method ? METHOD_NAME[p.method] : "Choosing…"}</strong>
              <span className="muted"> · {p.op === "move" ? "moving" : "copying"} {formatCount(p.filesTotal)} item{p.filesTotal === 1 ? "" : "s"} to {p.destDir}{p.strategy === "rename" ? " (instant, same drive)" : ""}</span>
            </div>
          ))}
          {others.map((p) => (
            <div key={`d${p.id}`} data-testid="method-live">
              <strong>{p.method || "Working…"}</strong>
              <span className="muted"> · {jobGroup(p.action, p.permanent).toLowerCase()}: {p.selected === 1 && p.firstName ? p.firstName : `${formatCount(p.selected)} items`}</span>
            </div>
          ))}
        </dd>
        <dt>Last used</dt>
        <dd>
          {lastEntries.length === 0 && <span className="muted">Nothing since the app started.</span>}
          {lastEntries.map(([group, l]) => (
            <div key={group}>
              <span className="muted">{group}: </span>
              <strong>{l.method}</strong>
              {l.what && <span className="muted"> · {l.what}</span>}
            </div>
          ))}
        </dd>
      </dl>
      <table className="methods-table">
        <caption>Copying and moving between folders</caption>
        <thead>
          <tr><th>Method</th><th>On this computer</th><th>Copies</th><th>Average speed</th></tr>
        </thead>
        <tbody>
          {ALL_METHODS.map((m) => {
            const ok = report?.installed.includes(m);
            const st = stat(m);
            return (
              <tr key={m} data-available={ok ? "yes" : "no"}>
                <td title={METHOD_NOTE[m]}>{METHOD_NAME[m]}</td>
                <td>{report == null ? "…" : ok ? "Available" : <span className="muted">Not available</span>}</td>
                <td>{st ? formatCount(st.uses) : <span className="muted">0</span>}</td>
                <td>{st && st.avgBytesPerSec > 0 ? `${formatSize(st.avgBytesPerSec)}/s` : <span className="muted">—</span>}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <table className="methods-table">
        <caption>Everything else that moves or removes data</caption>
        <thead>
          <tr><th>Operation</th><th>Carried out by</th><th>Done</th><th>Average speed</th></tr>
        </thead>
        <tbody>
          {OTHER_OPERATIONS.map((o) => {
            const st = kindStat(o.kind);
            const n = o.kind ? (st?.uses ?? 0) : o.label === "Move inside one drive" ? (report?.instantMoves ?? 0) : undefined;
            return (
              <tr key={o.label}>
                <td>{o.label}</td>
                <td>{o.method}</td>
                <td>{n === undefined ? <span className="muted">not counted</span> : n > 0 ? formatCount(n) : <span className="muted">0</span>}</td>
                <td>{st && st.avgItemsPerSec > 0 ? `${st.avgItemsPerSec >= 10 ? formatCount(st.avgItemsPerSec) : st.avgItemsPerSec.toFixed(1)} items/s` : <span className="muted">—</span>}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <p className="muted">Counts and speeds are from the jobs remembered under File transfers. Servers and phones on a cable use their own connection, never one of the copy methods above.</p>
    </div>
  );
}

function StorageSparkline({
  values,
  color = "var(--accent)",
  label,
  width = 84,
  height = 20,
  fluid = false,
}: {
  values: number[];
  color?: string;
  label: string;
  width?: number;
  height?: number;
  fluid?: boolean;
}) {
  const padded =
    values.length < STORAGE_HISTORY_LEN
      ? [...Array<number>(STORAGE_HISTORY_LEN - values.length).fill(0), ...values]
      : values.slice(-STORAGE_HISTORY_LEN);
  const top = Math.max(1, ...padded);
  const pts = padded
    .map((v, i) => `${(i / Math.max(1, STORAGE_HISTORY_LEN - 1)) * width},${height - (Math.max(0, v) / top) * (height - 4) - 2}`)
    .join(" ");
  return (
    <svg
      className="storage-spark"
      style={fluid ? { width: "100%", height } : undefined}
      width={fluid ? undefined : width}
      height={height}
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      role="img"
      aria-label={label}
    >
      <polyline points={pts} fill="none" stroke={color} strokeWidth="1.6" strokeLinejoin="round" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

const StorageMetricCell = memo(function StorageMetricCell({
  id,
  col,
  store,
}: {
  id: string;
  col: StorageColumn;
  store: StorageActivityStore;
}) {
  const subscribe = useCallback((cb: () => void) => store.subscribeCell(id, col, cb), [store, id, col]);
  const getSnapshot = useCallback(() => store.getCellSnapshot(id, col), [store, id, col]);
  const snap = useSyncExternalStore(subscribe, getSnapshot);
  const formatted = snap.value ? (col === "items" ? formatCount(snap.value) : formatSize(snap.value)) : "—";
  return (
    <td data-col={col} data-live={snap.rate > 0 || undefined}>
      <span className="storage-cell-val">{formatted}</span>
      {snap.rate > 0 && <span className="storage-cell-rate">+{formatColumnRate(col, snap.rate)}</span>}
    </td>
  );
});

const StorageRowActivityToggle = memo(function StorageRowActivityToggle({
  id,
  store,
}: {
  id: string;
  store: StorageActivityStore;
}) {
  const subscribe = useCallback((cb: () => void) => store.subscribeActivity(id, cb), [store, id]);
  const getSnapshot = useCallback(() => store.getActivitySnapshot(id), [store, id]);
  const act = useSyncExternalStore(subscribe, getSnapshot);
  if (!act.visible) return null;

  const norm = (arr: number[]) => {
    const peak = Math.max(1, ...arr);
    return arr.map((v) => v / peak);
  };
  const dNorm = norm(act.diskHistory);
  const mNorm = norm(act.memoryHistory);
  const iNorm = norm(act.itemsHistory);
  const len = Math.max(dNorm.length, mNorm.length, iNorm.length, 1);
  const combined = Array.from({ length: len }, (_, k) =>
    Math.max(dNorm[k] ?? 0, mNorm[k] ?? 0, iNorm[k] ?? 0),
  );

  const summaryParts: string[] = [];
  if (act.diskRate > 0) summaryParts.push(`Disk ${formatBytesRate(act.diskRate)}`);
  if (act.memoryRate > 0) summaryParts.push(`RAM ${formatBytesRate(act.memoryRate)}`);
  if (act.itemsRate > 0) summaryParts.push(formatItemsRate(act.itemsRate));
  if (act.writesRate > 0) summaryParts.push(formatWritesRate(act.writesRate));
  if (summaryParts.length === 0) {
    summaryParts.push(act.active ? "Active…" : act.totalWrites > 0 ? `${formatCount(act.totalWrites)} writes` : "Write graph");
  }

  return (
    <div className="storage-activity" data-expanded={act.expanded || undefined}>
      <button
        type="button"
        className="storage-activity-toggle"
        aria-expanded={act.expanded}
        onClick={() => store.toggleExpanded(id)}
        title={act.expanded ? "Hide per-column write graphs" : "Expand per-column write graphs"}
      >
        {act.active && <span className="storage-live-dot" aria-hidden="true" />}
        <StorageSparkline values={combined} label="Write activity sparkline" width={54} height={14} />
        <span className="storage-activity-rate">{summaryParts.join(" · ")}</span>
        <span className="storage-activity-chev" aria-hidden="true">{act.expanded ? "▾" : "▸"}</span>
      </button>
    </div>
  );
});

const StorageRowExpandedDrawer = memo(function StorageRowExpandedDrawer({
  id,
  store,
}: {
  id: string;
  store: StorageActivityStore;
}) {
  const subscribe = useCallback((cb: () => void) => store.subscribeActivity(id, cb), [store, id]);
  const getSnapshot = useCallback(() => store.getActivitySnapshot(id), [store, id]);
  const act = useSyncExternalStore(subscribe, getSnapshot);
  if (!act.visible || !act.expanded) return null;

  return (
    <tr className="storage-graph-row" data-cache-graph={id}>
      <td colSpan={5}>
        <div className="storage-expanded-wrap">
          <div className="storage-expanded-head">
            <span>
              Write frequency: <strong>{formatWritesRate(act.writesRate)}</strong>
              <span className="muted"> · {formatCount(act.totalWrites)} {act.totalWrites === 1 ? "write" : "writes"} this session</span>
            </span>
            <span className="storage-expanded-status" data-active={act.active || undefined}>
              {act.active ? "Live" : "Idle"}
            </span>
          </div>
          <div className="storage-expanded">
            <div className="storage-series-card">
              <div className="storage-series-head">
                <span>On disk</span>
                <strong>{formatBytesRate(act.diskRate)}</strong>
              </div>
              <div className="storage-series-sub muted">Peak {formatBytesRate(act.diskPeak)}</div>
              <StorageSparkline values={act.diskHistory} color="#e5c07b" label="On disk write rate" width={140} height={24} fluid />
            </div>
            <div className="storage-series-card">
              <div className="storage-series-head">
                <span>In memory</span>
                <strong>{formatBytesRate(act.memoryRate)}</strong>
              </div>
              <div className="storage-series-sub muted">Peak {formatBytesRate(act.memoryPeak)}</div>
              <StorageSparkline values={act.memoryHistory} color="#5aa9ff" label="In memory write rate" width={140} height={24} fluid />
            </div>
            <div className="storage-series-card">
              <div className="storage-series-head">
                <span>Items</span>
                <strong>{formatItemsRate(act.itemsRate)}</strong>
              </div>
              <div className="storage-series-sub muted">Peak {formatItemsRate(act.itemsPeak)}</div>
              <StorageSparkline values={act.itemsHistory} color="#3fd08b" label="Items write/scan rate" width={140} height={24} fluid />
            </div>
          </div>
        </div>
      </td>
    </tr>
  );
});

function ClearConfirmBox({
  entry,
  totals,
  busy,
  onConfirm,
  onCancel,
}: {
  entry: CacheEntry | null;
  totals: { diskBytes: number; memoryBytes: number };
  busy: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const info = describeClearCache(entry, totals);
  return (
    <div
      className="storage-confirm"
      role="alertdialog"
      aria-label={info.title}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onCancel();
        }
      }}
    >
      <div className="storage-confirm-text">
        <strong>{info.title}</strong>
        <span className="storage-confirm-target">Cache: {info.target}</span>
        <span className="muted">{info.effect}</span>
      </div>
      <div className="storage-confirm-actions">
        <button type="button" className="secondary" disabled={busy} onClick={onCancel}>
          Cancel
        </button>
        <button type="button" className="primary" autoFocus disabled={busy} onClick={onConfirm}>
          {busy ? "Clearing…" : entry ? `Clear ${entry.label}` : "Clear all"}
        </button>
      </div>
    </div>
  );
}

function AccessProfileDrawer({
  entry,
  onAskClear,
  refreshSignal,
}: {
  entry: CacheEntry;
  onAskClear: (entry: CacheEntry) => void;
  refreshSignal: number;
}) {
  const [profile, setProfile] = useState<AccessProfileSummary | null>(null);
  const [busy, setBusy] = useState(true);

  const loadProfile = useCallback(() => {
    setBusy(true);
    void api
      .accessProfile()
      .then((res) => setProfile(res))
      .catch(() => {})
      .finally(() => setBusy(false));
  }, []);

  useEffect(() => {
    loadProfile();
  }, [loadProfile, refreshSignal]);

  const empty =
    !profile ||
    (profile.topFolders.length === 0 &&
      profile.topFiles.length === 0 &&
      profile.topTransitions.length === 0 &&
      profile.topExtensions.length === 0);

  return (
    <tr className="storage-profile-row" data-cache-profile>
      <td colSpan={5}>
        <div className="storage-profile-drawer">
          <div className="storage-profile-head">
            <div>
              <strong>Learned access profile</strong>
              {profile && (
                <span className="muted">
                  {" "}
                  · {formatCount(profile.totalFolderVisits)} folder opens · {formatCount(profile.totalFileOpens)} file opens ·{" "}
                  {formatCount(profile.trackedFolders)} folders · {formatCount(profile.trackedFiles)} files ·{" "}
                  {formatCount(profile.trackedTransitions)} pathways
                </span>
              )}
            </div>
            <div className="storage-profile-actions">
              <button type="button" className="secondary" disabled={busy} onClick={loadProfile}>
                {busy ? "Refreshing…" : "Refresh"}
              </button>
              <button type="button" className="secondary" onClick={() => onAskClear(entry)}>
                Clear access profile
              </button>
            </div>
          </div>

          {empty ? (
            <p className="muted">
              No access profile recorded yet. Browse folders and open files to build your predictive cache map.
            </p>
          ) : (
            <div className="storage-profile-grid">
              <div className="storage-profile-card">
                <h5>Most likely folders</h5>
                {profile.topFolders.length === 0 ? (
                  <p className="muted">None recorded yet.</p>
                ) : (
                  <ul>
                    {profile.topFolders.slice(0, 6).map((f) => (
                      <li key={f.path} title={f.path}>
                        <span className="profile-item-name">{f.name || f.path}</span>
                        <span className="muted">{f.sharePct.toFixed(0)}%</span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>

              <div className="storage-profile-card">
                <h5>Most likely files</h5>
                {profile.topFiles.length === 0 ? (
                  <p className="muted">None recorded yet.</p>
                ) : (
                  <ul>
                    {profile.topFiles.slice(0, 6).map((f) => (
                      <li key={f.path} title={f.path}>
                        <span className="profile-item-name">{f.name}</span>
                        <span className="muted">{formatCount(f.hits)}×</span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>

              <div className="storage-profile-card">
                <h5>Navigation pathways</h5>
                {profile.topTransitions.length === 0 ? (
                  <p className="muted">None recorded yet.</p>
                ) : (
                  <ul>
                    {profile.topTransitions.slice(0, 6).map((t, i) => (
                      <li key={`${t.from}->${t.to}-${i}`} title={`${t.from} → ${t.to}`}>
                        <span className="profile-item-name">
                          {(t.from.split(/[\\/]/).filter(Boolean).pop() ?? t.from)} → {(t.to.split(/[\\/]/).filter(Boolean).pop() ?? t.to)}
                        </span>
                        <span className="muted">{t.probability.toFixed(0)}%</span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>

              <div className="storage-profile-card">
                <h5>Preferred file types</h5>
                {profile.topExtensions.length === 0 ? (
                  <p className="muted">None recorded yet.</p>
                ) : (
                  <ul>
                    {profile.topExtensions.slice(0, 6).map((x) => (
                      <li key={x.ext}>
                        <span className="profile-item-name">.{x.ext}</span>
                        <span className="muted">{x.sharePct.toFixed(0)}%</span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </div>
          )}
        </div>
      </td>
    </tr>
  );
}

const StorageRow = memo(function StorageRow({
  id,
  store,
  confirming,
  clearingBusy,
  profileOpen,
  profileRefresh,
  onToggleProfile,
  onAskClear,
  onConfirmClear,
  onCancelClear,
}: {
  id: string;
  store: StorageActivityStore;
  confirming: boolean;
  clearingBusy: boolean;
  profileOpen: boolean;
  profileRefresh: number;
  onToggleProfile?: () => void;
  onAskClear: (entry: CacheEntry) => void;
  onConfirmClear: () => void;
  onCancelClear: () => void;
}) {
  const entry = store.getEntry(id);
  if (!entry) return null;
  return (
    <Fragment>
      <tr data-cache={id}>
        <th scope="row">
          {entry.label}
          <span className="muted">{entry.description}</span>
          <div className="storage-row-tools">
            <StorageRowActivityToggle id={id} store={store} />
            {id === "predictions" && onToggleProfile && (
              <button
                type="button"
                className="storage-activity-toggle"
                aria-expanded={profileOpen}
                onClick={onToggleProfile}
              >
                <span>{profileOpen ? "Hide profile" : "View profile"}</span>
                <span className="storage-activity-chev" aria-hidden="true">{profileOpen ? "▾" : "▸"}</span>
              </button>
            )}
          </div>
        </th>
        <StorageMetricCell id={id} col="disk" store={store} />
        <StorageMetricCell id={id} col="memory" store={store} />
        <StorageMetricCell id={id} col="items" store={store} />
        <td>
          <button type="button" className="secondary" onClick={() => onAskClear(entry)}>
            Clear
          </button>
        </td>
      </tr>
      <StorageRowExpandedDrawer id={id} store={store} />
      {id === "predictions" && profileOpen && (
        <AccessProfileDrawer entry={entry} onAskClear={onAskClear} refreshSignal={profileRefresh} />
      )}
      {confirming && (
        <tr className="storage-confirm-row" data-cache-confirm={id}>
          <td colSpan={5}>
            <ClearConfirmBox
              entry={entry}
              totals={store.getTotals()}
              busy={clearingBusy}
              onConfirm={onConfirmClear}
              onCancel={onCancelClear}
            />
          </td>
        </tr>
      )}
    </Fragment>
  );
});

const StorageFooterTotalCell = memo(function StorageFooterTotalCell({
  col,
  store,
}: {
  col: "diskBytes" | "memoryBytes";
  store: StorageActivityStore;
}) {
  const totals = useSyncExternalStore(store.subscribeTotals, store.getTotals);
  return <td>{formatSize(totals[col])}</td>;
});

/** Compact in-app destination & filename modal so saving crash logs stays completely inside FAST File Explorer. */
function InAppSaveCrashModal({
  name,
  initialFolder,
  crashFolder,
  onClose,
  onSaved,
}: {
  name: string;
  initialFolder: string;
  crashFolder: string;
  onClose: () => void;
  onSaved: (destPath: string, folder: string) => void;
}) {
  const sep = useStore((s) => s.info?.separator ?? "\\");
  const { showToast } = useStore.getState();
  const [folder, setFolder] = useState(initialFolder || crashFolder || "");
  const [fileName, setFileName] = useState(name);
  const [known, setKnown] = useState<{ label: string; path: string }[]>([]);
  const [subDirs, setSubDirs] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    void api.knownFolders().then((list) => {
      if (!alive) return;
      setKnown(list);
      if (!folder && list[0]?.path) setFolder(list[0].path);
    }).catch(() => {});
    return () => { alive = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const dir = folder.trim();
    if (!dir) {
      setSubDirs([]);
      return;
    }
    let alive = true;
    void api.listDir(dir).then((res) => {
      if (!alive) return;
      setSubDirs(
        res.entries
          .filter((e) => e.isDir)
          .sort((a, b) => a.name.localeCompare(b.name))
          .slice(0, 40)
          .map((e) => e.name),
      );
    }).catch(() => {
      if (alive) setSubDirs([]);
    });
    return () => { alive = false; };
  }, [folder]);

  const up = parentPath(folder);
  const fullTarget = folder.trim() && fileName.trim() ? joinPath(folder.trim(), fileName.trim()) : "";
  const confirmSave = async () => {
    if (!fullTarget || busy) return;
    setBusy(true);
    try {
      const saved = await api.crashLogSaveTo(name, fullTarget);
      onSaved(saved, parentPath(saved) ?? folder.trim());
    } catch (e) {
      showToast(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" role="presentation" onMouseDown={onClose}>
      <div
        className="dialog crash-save-dialog"
        role="dialog"
        aria-modal="true"
        aria-label="Save crash log"
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.stopPropagation();
            onClose();
          } else if (e.key === "Enter" && (e.target as HTMLElement)?.tagName !== "BUTTON") {
            e.preventDefault();
            void confirmSave();
          }
        }}
      >
        <div className="crash-save-head">
          <h3>Save crash log</h3>
          <button type="button" className="icon-button" aria-label="Close" onClick={onClose}>
            ✕
          </button>
        </div>
        <div className="crash-save-quick">
          {crashFolder && (
            <button type="button" className="secondary" data-active={folder === crashFolder || undefined} onClick={() => setFolder(crashFolder)}>
              Crash logs
            </button>
          )}
          {known.slice(0, 5).map((k) => (
            <button key={k.path} type="button" className="secondary" data-active={folder === k.path || undefined} onClick={() => setFolder(k.path)}>
              {k.label}
            </button>
          ))}
        </div>
        <label className="crash-save-field">
          <span className="muted">Save in folder</span>
          <div className="crash-save-folder-row">
            <input
              type="text"
              className="text-input"
              aria-label="Save in folder"
              value={folder}
              onChange={(e) => setFolder(e.target.value)}
            />
            {up && (
              <button type="button" className="secondary" onClick={() => setFolder(up)} title={`Up to ${baseName(up) || up}`}>
                Up
              </button>
            )}
          </div>
        </label>
        {subDirs.length > 0 && (
          <div className="crash-save-subdirs" aria-label="Subfolders">
            {subDirs.map((sub) => (
              <button
                key={sub}
                type="button"
                className="crash-save-dir-btn"
                onClick={() => setFolder(folder.endsWith(sep) ? `${folder}${sub}` : joinPath(folder, sub))}
              >
                {sub}
              </button>
            ))}
          </div>
        )}
        <label className="crash-save-field">
          <span className="muted">File name</span>
          <input
            type="text"
            className="text-input"
            aria-label="File name"
            value={fileName}
            onChange={(e) => setFileName(e.target.value)}
          />
        </label>
        <div className="button-row crash-save-actions">
          <span className="grow" />
          <button type="button" className="secondary" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="primary" disabled={!fullTarget || busy} onClick={() => void confirmSave()}>
            {busy ? "Saving…" : "Save"}
          </button>
        </div>
      </div>
    </div>
  );
}

export function StoragePanel() {
  const initialCaches = getSettingsCache().cacheUsage;
  const storeRef = useRef<StorageActivityStore | null>(null);
  if (!storeRef.current) {
    storeRef.current = new StorageActivityStore();
    if (initialCaches) storeRef.current.setAll(initialCaches);
  }
  const activityStore = storeRef.current;

  const rowIds = useSyncExternalStore(activityStore.subscribeList, activityStore.getRowMetaList);
  const [loaded, setLoaded] = useState(() => !!initialCaches);
  const [history, setHistory] = useState<HistoryInfo | null>(() => getSettingsCache().historyInfo);
  const [pendingClear, setPendingClear] = useState<CacheEntry | "all" | null>(null);
  const [clearingBusy, setClearingBusy] = useState(false);
  const [profileOpen, setProfileOpen] = useState(false);
  const [profileRefresh, setProfileRefresh] = useState(0);
  const { showToast, navigate } = useStore.getState();

  const [crashes, setCrashes] = useState<CrashLog[]>(() => getSettingsCache().crashLogs ?? []);
  const [crashDir, setCrashDir] = useState(() => getSettingsCache().crashFolder ?? "");
  const [shown, setShown] = useState<Record<string, string>>({});
  const [saveModalFor, setSaveModalFor] = useState<string | null>(null);
  const [deletingLog, setDeletingLog] = useState<string | null>(null);
  const [reviewCrash, setReviewCrash] = useState<string | null>(null);

  const reload = useCallback(() => {
    void api
      .cacheUsage()
      .then((list) => {
        setSettingsCache({ cacheUsage: list });
        activityStore.setAll(list);
        setLoaded(true);
      })
      .catch((e) => showToast(String(e)));
    void api.historyInfo().then((h) => {
      setSettingsCache({ historyInfo: h });
      setHistory(h);
    }).catch(() => {});
    void api.crashLogs().then((logs) => {
      setSettingsCache({ crashLogs: logs });
      setCrashes(logs);
    }).catch(() => {});
    setProfileRefresh((n) => n + 1);
  }, [activityStore, showToast]);

  useEffect(() => {
    reload();
  }, [reload]);

  // Lightweight live poll: only probes active/watched caches in Rust and updates only changed cells.
  useEffect(() => {
    if (!loaded) return;
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const step = () => {
      const watchIds = activityStore.watchIds();
      const delayMs = activityStore.hasActiveRows() || watchIds.length > 0 ? 750 : 1800;
      timer = setTimeout(() => {
        if (!alive) return;
        if (document.hidden) {
          step();
          return;
        }
        void api
          .cacheUsageActive(watchIds)
          .then((updates) => {
            if (!alive) return;
            activityStore.applyUpdates(updates);
          })
          .catch(() => {})
          .finally(() => {
            if (alive) step();
          });
      }, delayMs);
    };
    step();
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [loaded, activityStore]);

  const askClear = useCallback((target: CacheEntry | "all") => {
    setPendingClear((prev) => {
      if (target === "all") return prev === "all" ? null : "all";
      return prev && prev !== "all" && prev.id === target.id ? null : target;
    });
  }, []);

  const executeClear = useCallback(async () => {
    if (!pendingClear) return;
    const id = pendingClear === "all" ? "all" : pendingClear.id;
    setClearingBusy(true);
    try {
      await api.clearCache(id);
      if (id === "thumbnails" || id === "all") dropThumbCache();
      if (id === "listings" || id === "all") {
        clearInstantListingCache();
        clearFolderFillCache();
        useStore.setState({ dirPatch: {} });
      }
      if (id === "sizes" || id === "all") clearSessionSizes();
      if (id === "all") {
        forgetSniffed();
        useStore.getState().trimMemory("all");
      }
      invalidateSettingsCache(["cacheUsage", "crashLogs", "historyInfo"]);
      setPendingClear(null);
      showToast("Cleared.");
      reload();
    } catch (e) {
      showToast(String(e));
    } finally {
      setClearingBusy(false);
    }
  }, [pendingClear, reload, showToast]);

  useEffect(() => {
    void api.crashFolder().then((dir) => {
      setSettingsCache({ crashFolder: dir });
      setCrashDir(dir);
    }).catch(() => {});
    // Opened from the crash notice: show that report right away.
    const want = useStore.getState().crashView;
    if (want) {
      useStore.setState({ crashView: null });
      void api.crashLogRead(want).then((text) => setShown((s) => ({ ...s, [want]: text }))).catch(() => {});
    }
  }, []);
  const toggleLog = async (name: string) => {
    if (name in shown) return setShown(({ [name]: _gone, ...rest }) => rest);
    const text = await api.crashLogRead(name).catch((e) => String(e));
    setShown((s) => ({ ...s, [name]: text }));
  };
  useEffect(() => {
    if (loaded) {
      void api.crashLogs().then((logs) => {
        setSettingsCache({ crashLogs: logs });
        setCrashes(logs);
      }).catch(() => {});
    }
  }, [loaded]);
  const copyLog = async (name: string) => {
    const text = shown[name] ?? (await api.crashLogRead(name).catch((e) => {
      showToast(String(e));
      return "";
    }));
    if (text) await navigator.clipboard.writeText(text).then(() => showToast("Crash report copied. Paste it where you need it."), (e) => showToast(String(e)));
  };
  const openCrashFolderInApp = async () => {
    try {
      const dir = crashDir || (await api.crashFolder());
      if (!dir) return;
      if (useStore.getState().isSecondary) {
        await api.reattach("settings", { navigate: dir });
      } else {
        navigate(dir);
        useStore.setState({ settingsOpen: false });
      }
    } catch (e) {
      showToast(String(e));
    }
  };
  const saveLog = async (name: string) => {
    try {
      const text = await api.crashLogRead(name).catch(() => "");
      if (!text) return;
      const nativeRes = saveTextFileToDevice(name, text);
      if (nativeRes.handled) {
        showToast(`Saved to ${nativeRes.path}`);
        return;
      }
      setSaveModalFor(name);
    } catch (e) {
      showToast(String(e instanceof Error ? e.message : e));
    }
  };
  const deleteLog = async (name: string) => {
    if (deletingLog) return;
    setDeletingLog(name);
    try {
      const remaining = await api.crashLogDelete(name);
      setCrashes(remaining);
      setSettingsCache({ crashLogs: remaining });
      setShown(({ [name]: _gone, ...rest }) => rest);
      if (reviewCrash === name) setReviewCrash(null);
      showToast("Crash log deleted.");
      reload();
    } catch (e) {
      showToast(String(e));
    } finally {
      setDeletingLog(null);
    }
  };
  const activeTabLoc = useStore((s) => s.tabs.find((t) => t.id === s.activeTab)?.location ?? "");
  const initialSaveDir = activeTabLoc && !isRemote(activeTabLoc) && /^[a-zA-Z]:|^\/|^\\\\/.test(activeTabLoc) ? activeTabLoc : crashDir;

  if (!loaded) return <p className="muted">Measuring…</p>;
  return (
    <div className="storage">
      <table className="storage-table">
        <colgroup>
          <col className="storage-col-feature" />
          <col className="storage-col-num" />
          <col className="storage-col-num" />
          <col className="storage-col-num" />
          <col className="storage-col-act" />
        </colgroup>
        <thead>
          <tr>
            <th>Feature</th>
            <th>On disk</th>
            <th>In memory</th>
            <th>Items</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {rowIds.map((id) => (
            <StorageRow
              key={id}
              id={id}
              store={activityStore}
              confirming={!!pendingClear && pendingClear !== "all" && pendingClear.id === id}
              clearingBusy={clearingBusy}
              profileOpen={id === "predictions" && profileOpen}
              profileRefresh={profileRefresh}
              onToggleProfile={id === "predictions" ? () => setProfileOpen((v) => !v) : undefined}
              onAskClear={(entry) => askClear(entry)}
              onConfirmClear={() => void executeClear()}
              onCancelClear={() => setPendingClear(null)}
            />
          ))}
        </tbody>
        <tfoot>
          <tr>
            <th scope="row">Total</th>
            <StorageFooterTotalCell col="diskBytes" store={activityStore} />
            <StorageFooterTotalCell col="memoryBytes" store={activityStore} />
            <td />
            <td>
              <button type="button" className="secondary" onClick={() => askClear("all")}>
                Clear all
              </button>
            </td>
          </tr>
          {pendingClear === "all" && (
            <tr className="storage-confirm-row" data-cache-confirm="all">
              <td colSpan={5}>
                <ClearConfirmBox
                  entry={null}
                  totals={activityStore.getTotals()}
                  busy={clearingBusy}
                  onConfirm={() => void executeClear()}
                  onCancel={() => setPendingClear(null)}
                />
              </td>
            </tr>
          )}
        </tfoot>
      </table>
      {history && history.records > 0 && (
        <p className="muted">
          Transfer history: {formatCount(history.records)} {history.records === 1 ? "transfer" : "transfers"} across {formatCount(history.routes)} {history.routes === 1 ? "route" : "routes"} in {formatSize(history.bytes)}.
        </p>
      )}
      <div className="crash-logs" data-testid="crash-logs">
        <h4>Crash logs</h4>
        <p className="muted crash-folder">
          Saved in <code>{crashDir}</code>
        </p>
        <div className="button-row">
          <button type="button" className="secondary" onClick={() => void openCrashFolderInApp()}>
            Open crash log folder
          </button>
        </div>
        {crashes.length === 0 && <p className="muted">No crash logs. Nothing has stopped unexpectedly.</p>}
        {crashes.length > 0 && (
          <>
          <p className="muted">Each one lists the computer, what the app was doing and the last things you did. View one here, save a copy, copy it, or delete old logs.</p>
          <ul>
            {crashes.map((c) => {
              const isOpen = c.name in shown;
              return (
              <li key={c.name} data-open={isOpen || undefined}>
                <div className="crash-row-head">
                  <span className="crash-row-meta">
                    {new Date(c.modified * 1000).toLocaleString()} · {formatSize(c.bytes)}
                    {c.sent ? " · sent" : ""}
                  </span>
                  <div className="crash-row-actions">
                    <button type="button" className="secondary" onClick={() => void toggleLog(c.name)}>
                      {isOpen ? "Close" : "View"}
                    </button>
                    <button type="button" className="secondary" onClick={() => void copyLog(c.name)}>
                      Copy
                    </button>
                    <button type="button" className="secondary" onClick={() => void saveLog(c.name)}>
                      Save as text file
                    </button>
                    {!c.sent && (
                      <button type="button" className="secondary" onClick={() => setReviewCrash(c.name)}>
                        Send to the developer…
                      </button>
                    )}
                    <button
                      type="button"
                      className="secondary crash-delete-btn"
                      disabled={deletingLog === c.name}
                      onClick={() => void deleteLog(c.name)}
                    >
                      {deletingLog === c.name ? "Deleting…" : "Delete"}
                    </button>
                  </div>
                </div>
                {isOpen && (
                  <div className="crash-viewer">
                    <div className="crash-viewer-bar">
                      <code className="crash-viewer-name">{c.name}</code>
                      <button type="button" className="secondary" onClick={() => void copyLog(c.name)}>
                        Copy
                      </button>
                      <button type="button" className="secondary" onClick={() => void saveLog(c.name)}>
                        Save as text file
                      </button>
                      <button type="button" className="secondary crash-delete-btn" disabled={deletingLog === c.name} onClick={() => void deleteLog(c.name)}>
                        Delete
                      </button>
                      <button type="button" className="secondary" onClick={() => void toggleLog(c.name)}>
                        Close
                      </button>
                    </div>
                    <pre className="crash-text">{shown[c.name]}</pre>
                  </div>
                )}
              </li>
              );
            })}
          </ul>
          </>
        )}
      </div>
      {saveModalFor && (
        <InAppSaveCrashModal
          name={saveModalFor}
          initialFolder={initialSaveDir}
          crashFolder={crashDir}
          onClose={() => setSaveModalFor(null)}
          onSaved={(savedPath) => {
            setSaveModalFor(null);
            showToast(`Saved to ${savedPath}`);
          }}
        />
      )}
      {reviewCrash && (
        <BugReportModal
          name={reviewCrash}
          onClose={() => setReviewCrash(null)}
          onSent={() => void api.crashLogs().then((logs) => {
            setSettingsCache({ crashLogs: logs });
            setCrashes(logs);
          }).catch(() => {})}
        />
      )}
      <div className="button-row">
        <button className="secondary" onClick={reload}>
          Refresh sizes
        </button>
      </div>
      <CacheLocations onChanged={reload} />
    </div>
  );
}

function describeForget(r: ForgetReport): string {
  const parts: string[] = [];
  const add = (n: number, one: string, many: string) => n > 0 && parts.push(`${formatCount(n)} ${n === 1 ? one : many}`);
  add(r.listings, "folder listing", "folder listings");
  add(r.sizes, "folder size", "folder sizes");
  add(r.thumbnails, "thumbnail", "thumbnails");
  add(r.snapshots, "disk usage snapshot", "disk usage snapshots");
  add(r.predictions, "prediction", "predictions");
  add(r.indexEntries, "search entry", "search entries");
  return parts.length ? `Cleared ${parts.join(", ")}.` : "Nothing was saved for that place.";
}

/** Clear what is saved for one folder or drive, or switch saving off for it. */
function CacheLocations({ onChanged }: { onChanged: () => void }) {
  const settings = useStore((s) => s.settings)!;
  const drives = useStore((s) => s.drives);
  const { updateSettings, showToast } = useStore.getState();
  const [target, setTarget] = useState("");
  const [profile, setProfile] = useState<DirectoryStorageProfile | null>(null);
  const [profileBusy, setProfileBusy] = useState(false);
  const [profileNonce, setProfileNonce] = useState(0);
  const rules = cacheRules(settings);
  const detached = (window as unknown as { __VIEW__?: string }).__VIEW__ === "settings";
  const place = target.trim();
  const covered = !!place && rules.some((r) => samePlace(r, place));

  useEffect(() => {
    if (!place) {
      setProfile(null);
      setProfileBusy(false);
      return;
    }
    let alive = true;
    setProfileBusy(true);
    const t = setTimeout(() => {
      void api
        .directoryStorageProfile(place)
        .then((p) => {
          if (alive) setProfile(p);
        })
        .catch(() => {
          if (alive) setProfile(null);
        })
        .finally(() => {
          if (alive) setProfileBusy(false);
        });
    }, 180);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [place, profileNonce]);

  const setRules = (next: string[]) =>
    updateSettings((s) => {
      if (next.length) s.advanced[RULES_KEY] = next;
      else delete s.advanced[RULES_KEY];
    });
  const forget = async (path: string, quiet = false) => {
    try {
      const r = await api.clearCacheFor(path);
      if (!quiet) showToast(describeForget(r));
      setProfileNonce((n) => n + 1);
      onChanged();
    } catch (e) {
      showToast(String(e));
    }
  };
  const browse = async () => {
    if (detached) {
      const r = await openDialog({ directory: true, multiple: false, title: "Choose a folder or drive" });
      if (typeof r === "string") setTarget(r);
      return;
    }
    const r = await pickFolder("Choose a folder or drive", place || undefined);
    if (r) setTarget(r);
  };
  const turnOff = async () => {
    if (!place || covered) return;
    setRules([...rules, place]);
    await forget(place, true);
    showToast(`Nothing will be saved for ${place} from now on. What was saved has been cleared.`);
    setTarget("");
  };

  return (
    <section className="cache-locations" aria-label="Caching for specific folders and drives">
      <h3>Folders and drives</h3>
      <p className="muted">
        Clear what is saved about one place, inspect its storage profile across every feature, or stop saving anything about it. A folder covers everything inside it. Searching still works there; it just reads the folder each time.
      </p>
      <div className="loc-pick">
        <Select
          ariaLabel="Pick a drive"
          value={drives.some((d) => samePlace(d.mount, place)) ? drives.find((d) => samePlace(d.mount, place))!.mount : ""}
          options={[
            { value: "", label: "Pick a drive…" },
            ...drives.map((d) => ({ value: d.mount, label: d.name && d.name !== d.mount ? `${d.name} (${d.mount})` : d.mount })),
          ]}
          onChange={(v) => v && setTarget(v)}
        />
        <button className="secondary" onClick={() => void browse()}>
          Choose folder…
        </button>
        <input
          className="text-input"
          value={target}
          placeholder="…or type a full path"
          spellCheck={false}
          onChange={(e) => setTarget(e.target.value)}
          aria-label="Folder or drive"
        />
      </div>
      <div className="button-row">
        <button className="secondary" disabled={!place} onClick={() => void forget(place)}>
          Clear what is saved here
        </button>
        <button className="secondary" disabled={!place || covered} onClick={() => void turnOff()}>
          {covered ? "Saving is already off here" : "Stop saving for this place"}
        </button>
      </div>
      {place && (
        <div className="dir-profile-card" aria-label="Directory storage profile">
          <div className="dir-profile-head">
            <div>
              <strong>Storage profile for <code>{place}</code></strong>
              {profile && (
                <div className="muted dir-profile-summary">
                  {profile.totalItems.toLocaleString()} item{profile.totalItems === 1 ? "" : "s"} tied here
                  {" · "}
                  {profile.memoryPercent.toFixed(1)}% in memory ({profile.inMemoryItems.toLocaleString()} items, {formatSize(profile.totalMemoryBytes)})
                  {" · "}
                  {formatSize(profile.totalDiskBytes)} on disk
                  {" · "}
                  Predicted coverage ~{profile.predictedOverallPercent.toFixed(0)}% of ~{profile.estimatedPossibleItems.toLocaleString()} estimated items
                  {profile.excluded && " · Caching excluded"}
                </div>
              )}
            </div>
            {profileBusy && <span className="muted">Reading…</span>}
          </div>
          {profile && (
            <table className="smart-table dir-profile-table">
              <thead>
                <tr>
                  <th>Section</th>
                  <th className="num">Items here</th>
                  <th className="num">In memory</th>
                  <th className="num">Share of dir</th>
                  <th className="num">Share of feature</th>
                  <th className="num">Est. cached</th>
                </tr>
              </thead>
              <tbody>
                {profile.sections.map((sec) => (
                  <tr key={sec.id}>
                    <td>
                      <strong>{sec.label}</strong>
                      {(sec.diskBytes > 0 || sec.memoryBytes > 0) && (
                        <div className="muted dir-profile-sub">
                          {sec.diskBytes > 0 ? `${formatSize(sec.diskBytes)} disk` : "no disk file"}
                          {sec.memoryBytes > 0 ? ` · ${formatSize(sec.memoryBytes)} RAM` : ""}
                        </div>
                      )}
                    </td>
                    <td className="num">
                      {sec.items.toLocaleString()}
                      {sec.featureTotalItems > 0 && <span className="muted"> / {sec.featureTotalItems.toLocaleString()}</span>}
                    </td>
                    <td className="num">{sec.items > 0 ? `${sec.memoryPercent.toFixed(0)}%` : "0%"}</td>
                    <td className="num">{sec.shareOfDirectoryPercent.toFixed(1)}%</td>
                    <td className="num">{sec.shareOfFeaturePercent.toFixed(1)}%</td>
                    <td className="num">{sec.predictedPossiblePercent.toFixed(0)}%</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      )}
      {rules.length > 0 && (
        <ul className="loc-rules" aria-label="Places where nothing is saved">
          {rules.map((r) => (
            <li key={r}>
              <code title={r}>{r}</code>
              <span className="muted">not saved</span>
              <button className="secondary" onClick={() => void forget(r)}>
                Clear
              </button>
              <button className="secondary" onClick={() => setRules(rules.filter((x) => x !== r))}>
                Save again
              </button>
            </li>
          ))}
        </ul>
      )}
      {rules.length === 0 && <p className="muted">Saving is on everywhere.</p>}
    </section>
  );
}

function samePlace(a: string, b: string): boolean {
  const n = (x: string) => x.replace(/[\\/]+$/, "").toLowerCase();
  return n(a) === n(b);
}

// ---------------------------------------------------------------------------
// Advanced extras: shortcuts, custom actions, raw settings, maintenance
// ---------------------------------------------------------------------------

/** Folder views: set all four choices at once, take the open folder's sort as the default, forget what folders remember. */
export function FolderViewsPanel() {
  const settings = useStore((s) => s.settings)!;
  const sort = useStore((s) => s.sort);
  const count = useStore((s) => Object.keys(s.folderViews).length);
  const { updateSettings } = useStore.getState();
  const all = (v: MemoryScope) =>
    updateSettings((s) => {
      s.advanced = { ...s.advanced };
      for (const a of MEMORY_ASPECTS) s.advanced[scopeKey(a)] = v;
    });
  const states = MEMORY_ASPECTS.map((a) => scopeOf(settings, a));
  const perFolder = states.includes("folder");
  const defaultsHere = adv<string>(settings, "files.sortKey") === sort.key && adv<boolean>(settings, "files.sortAsc") === sort.asc;
  return (
    <div className="setting" data-wide data-setting="folderViews.panel">
      <div className="setting-text">
        <span className="setting-label">All at once</span>
        <span className="muted">
          {perFolder
            ? "A folder you have never opened starts with the defaults above (and the columns and view you have now); change them there and the folder remembers it."
            : "Everything is the same in every folder."}
        </span>
      </div>
      <div className="setting-buttons">
        <button className="secondary" disabled={states.every((x) => x === "shared")} onClick={() => all("shared")}>
          Same in every folder
        </button>
        <button className="secondary" disabled={states.every((x) => x === "folder")} onClick={() => all("folder")}>
          Remembered for each folder
        </button>
        <button
          className="secondary"
          disabled={defaultsHere}
          title="Make the sort of the folder that is open the default for folders you have never opened"
          onClick={() => updateSettings((s) => void (s.advanced = { ...s.advanced, "files.sortKey": sort.key, "files.sortAsc": sort.asc }))}
        >
          Use the open folder's sort as the default
        </button>
        <button
          className="secondary"
          disabled={count === 0}
          title="Every folder goes back to the defaults. Files are not touched."
          onClick={() => {
            useStore.setState({ folderViews: {}, folderView: null });
            saveViews({});
            useStore.getState().showToast("Folders no longer remember their own order, filter, columns or view.");
          }}
        >
          Forget what {count} {count === 1 ? "folder remembers" : "folders remember"}
        </button>
      </div>
    </div>
  );
}

export function KeysPanel() {
  const settings = useStore((s) => s.settings)!;
  const { updateSettings } = useStore.getState();
  const [recording, setRecording] = useState<string | null>(null);
  const [picking, setPicking] = useState<string | null>(null);
  const [find, setFind] = useState("");
  const off = offList(settings);

  const setBinding = (id: string, combo: string) =>
    updateSettings((s) => {
      const keys = { ...s.keys };
      if (combo === commandById(id)!.default) delete keys[id];
      else keys[id] = combo;
      s.keys = keys;
    });
  const setOn = (id: string, on: boolean) =>
    updateSettings((s) => {
      const list = offList(s);
      if (on) list.delete(id);
      else list.add(id);
      if (list.size) s.advanced[KEYS_OFF] = [...list].join(",");
      else delete s.advanced[KEYS_OFF];
    });
  const reset = (id: string) => {
    setBinding(id, commandById(id)!.default);
    setOn(id, true);
  };
  const changed = (id: string) => keyFor(settings, id) !== commandById(id)!.default || off.has(id);
  const anyChanged = KEY_COMMANDS.some((k) => changed(k.id));
  const resetAll = async () => {
    const r = await ask({
      title: "Reset every shortcut?",
      message: "All keys and mouse buttons go back to their defaults and every shortcut is turned on again.",
      buttons: [
        { id: "ok", label: "Reset all shortcuts", primary: true, danger: true },
        { id: "cancel", label: "Cancel" },
      ],
    });
    if (r?.button !== "ok") return;
    updateSettings((s) => {
      s.keys = {};
      delete s.advanced[KEYS_OFF];
    });
  };

  const words = find.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const shown = (k: KeyCommand) => !words.length || words.every((w) => `${k.label} ${k.group} ${keyFor(settings, k.id)}`.toLowerCase().includes(w));

  return (
    <div className="keys-panel">
      <p className="muted">
        Every key and mouse button of the app is here. Click a key and press the keys you want (or a side button of your mouse), or choose them from a list with <b>Choose…</b>. Each shortcut can be set to nothing with <b>Clear</b>, or turned off for good with its switch (or <b>Turn off</b>) while keeping its key for later; <b>Reset</b> brings back its own key and turns it on. The side buttons of a mouse (Mouse4 goes back, Mouse5 goes forward) work like keys, and can be given to other commands too.
      </p>
      <div className="keys-tools">
        <input className="text-input" placeholder="Find a shortcut or a key…" aria-label="Find a shortcut" value={find} onChange={(e) => setFind(e.target.value)} />
        <button className="secondary" disabled={!anyChanged} onClick={() => void resetAll()}>
          Reset all
        </button>
      </div>
      {KEY_GROUPS.map((group) => {
        const rows = KEY_COMMANDS.filter((k) => k.group === group && shown(k));
        if (!rows.length) return null;
        return (
          <section key={group} className="keys-group">
            <h4>{group}</h4>
            {rows.map((k) => {
              const current = keyFor(settings, k.id);
              const on = !off.has(k.id);
              const clash = clashesOf(settings, k.id);
              const canMouse = MOUSE_BINDABLE(k);
              return (
                <div key={k.id} className="setting key-row" data-off={on ? undefined : true}>
                  <button role="switch" aria-checked={on} aria-label={`${k.label}: on or off`} title={on ? "On: click to turn this shortcut off" : "Off: click to turn this shortcut on"} className="switch" data-on={on ? true : undefined} onClick={() => setOn(k.id, !on)}>
                    <span />
                  </button>
                  <div className="setting-text">
                    <span className="setting-label">{k.label}</span>
                    {clash.length > 0 && <span className="muted warn">Also used for “{clash.map((o) => o.label).join("”, “")}”.</span>}
                  </div>
                  <span className="key-controls">
                    <button
                      className="secondary key-capture"
                      data-capture-key
                      aria-label={`Key for ${k.label}`}
                      onClick={() => setRecording(k.id)}
                      onBlur={() => setRecording((r) => (r === k.id ? null : r))}
                      onMouseDown={(e) => {
                        if (recording !== k.id || (e.button !== 3 && e.button !== 4)) return;
                        e.preventDefault();
                        e.stopPropagation();
                        if (!canMouse) return void useStore.getState().showToast("A mouse button can only be used for commands that go somewhere or change the app.");
                        setBinding(k.id, mouseComboOf(e.nativeEvent));
                        setRecording(null);
                      }}
                      onKeyDown={(e) => {
                        if (recording !== k.id) return;
                        e.preventDefault();
                        e.stopPropagation();
                        if (e.key === "Escape") return setRecording(null);
                        const combo = comboOf(e.nativeEvent);
                        if (combo) {
                          setBinding(k.id, combo);
                          setRecording(null);
                        }
                      }}
                    >
                      {recording === k.id ? (canMouse ? "Press the keys or a mouse button…" : "Press the keys…") : current || "Not set"}
                    </button>
                    <button className="secondary" aria-expanded={picking === k.id} onClick={() => setPicking(picking === k.id ? null : k.id)}>
                      Choose…
                    </button>
                    <button className="link-button" disabled={!current} title="Leave this shortcut without any key (it does nothing until a key is chosen)" onClick={() => setBinding(k.id, "")}>
                      Clear
                    </button>
                    <button className="link-button" title={on ? "Stop this shortcut from working, but remember its key" : "Let this shortcut work again"} onClick={() => setOn(k.id, !on)}>
                      {on ? "Turn off" : "Turn on"}
                    </button>
                    <button className="link-button" disabled={!changed(k.id)} onClick={() => reset(k.id)}>
                      Reset
                    </button>
                  </span>
                  {picking === k.id && <KeyPicker value={current} mouse={canMouse} onChange={(c) => setBinding(k.id, c)} />}
                </div>
              );
            })}
          </section>
        );
      })}
      {words.length > 0 && !KEY_COMMANDS.some(shown) && <p className="muted">No shortcut matches.</p>}
    </div>
  );
}

/** Choose a key from lists: the modifier keys, then the key. */
function KeyPicker({ value, mouse, onChange }: { value: string; mouse: boolean; onChange: (combo: string) => void }) {
  const p = piecesOf(value);
  const set = (patch: Partial<Pieces>) => onChange(comboFrom({ ...p, ...patch }));
  const isMouse = p.key.startsWith("Mouse");
  return (
    <div className="key-picker" role="group" aria-label="Choose a key">
      {(["ctrl", "alt", "shift"] as const).map((m) => (
        <label key={m} className="key-mod">
          <input type="checkbox" checked={p[m]} onChange={(e) => set({ [m]: e.target.checked })} /> {m === "ctrl" ? "Ctrl" : m === "alt" ? "Alt" : "Shift"}
        </label>
      ))}
      <Select
        ariaLabel="Key"
        value={p.key}
        options={[
          { value: "", label: "(none)" },
          ...PICKER_KEYS.filter((g) => mouse || g.group !== "Mouse side buttons").flatMap((g) => g.keys.map((k) => ({ value: k, label: k, group: g.group }))),
          ...(p.key && !PICKER_KEYS.some((g) => g.keys.includes(p.key)) ? [{ value: p.key, label: p.key }] : []),
        ]}
        onChange={(v) => set({ key: v })}
      />
      {isMouse && <span className="muted">A mouse button.</span>}
    </div>
  );
}

const blankAction = (): CustomAction => ({ id: Math.random().toString(36).slice(2, 9), label: "Open with…", program: "", args: "{path}", appliesTo: "any", extensions: "", allAtOnce: false });

export function CustomActionsPanel() {
  const actions = useStore((s) => s.settings!.customActions);
  const { updateSettings } = useStore.getState();
  const change = (id: string, patch: Partial<CustomAction>) => updateSettings((s) => void (s.customActions = s.customActions.map((a) => (a.id === id ? { ...a, ...patch } : a))));
  return (
    <div className="custom-actions">
      <p className="muted">Add your own programs to the right-click menu. Arguments can use {"{path}"} (each selected item) and {"{dir}"} (its folder). Programs are started directly, never through a shell.</p>
      {actions.map((a) => (
        <div key={a.id} className="action-card">
          <div className="action-grid">
            <label>
              <span className="muted">Menu text</span>
              <input className="text-input" value={a.label} onChange={(e) => change(a.id, { label: e.target.value })} />
            </label>
            <label>
              <span className="muted">Program</span>
              <input className="text-input" value={a.program} placeholder="code, notepad.exe, /usr/bin/vlc…" onChange={(e) => change(a.id, { program: e.target.value })} />
            </label>
            <label>
              <span className="muted">Arguments</span>
              <input className="text-input" value={a.args} onChange={(e) => change(a.id, { args: e.target.value })} />
            </label>
            <label>
              <span className="muted">Shows for</span>
              <Select
                ariaLabel="Shows for"
                value={a.appliesTo}
                options={[
                  { value: "any", label: "Files and folders" },
                  { value: "file", label: "Files only" },
                  { value: "folder", label: "Folders only" },
                ]}
                onChange={(v) => change(a.id, { appliesTo: v as CustomAction["appliesTo"] })}
              />
            </label>
            <label>
              <span className="muted">Only these extensions</span>
              <input className="text-input" value={a.extensions} placeholder="png, jpg (empty = all)" onChange={(e) => change(a.id, { extensions: e.target.value })} />
            </label>
            <label className="inline-toggle">
              <input type="checkbox" checked={a.allAtOnce} onChange={(e) => change(a.id, { allAtOnce: e.target.checked })} />
              Run once with all selected items
            </label>
          </div>
          <button className="secondary" onClick={() => updateSettings((s) => void (s.customActions = s.customActions.filter((x) => x.id !== a.id)))}>
            Remove
          </button>
        </div>
      ))}
      <button className="secondary" onClick={() => updateSettings((s) => void (s.customActions = [...s.customActions, blankAction()]))}>
        Add an action
      </button>
    </div>
  );
}

const NO_COMMANDS: UserCommand[] = [];
const blankCommand = (): UserCommand => ({ id: Math.random().toString(36).slice(2, 9), label: "New command", icon: "", program: "", params: "%N", startDir: "", runIn: "program", onButtonBar: true, inMenu: true });

/** Commands for the button bar and the Commands menu, with Total Commander style placeholders. */
export function UserCommandsPanel() {
  const commands = useStore((s) => s.settings!.userCommands) ?? NO_COMMANDS;
  const { updateSettings } = useStore.getState();
  const change = (id: string, patch: Partial<UserCommand>) => updateSettings((s) => void (s.userCommands = (s.userCommands ?? []).map((a) => (a.id === id ? { ...a, ...patch } : a))));
  const move = (i: number, by: number) =>
    updateSettings((s) => {
      const list = [...(s.userCommands ?? [])];
      const j = i + by;
      if (j < 0 || j >= list.length) return;
      [list[i], list[j]] = [list[j], list[i]];
      s.userCommands = list;
    });
  return (
    <div className="custom-actions">
      <p className="muted">
        Commands for the button bar above the file list and the Commands menu. In the program, parameters and start folder: <code>%P</code> the folder you are viewing (with a closing slash), <code>%p</code> without it, <code>%N</code> the item under the cursor, <code>%n</code> its name without extension, <code>%E</code> its extension, <code>%F</code> its full path, <code>%S</code> the names of the selected items, <code>%L</code> their full paths, <code>%D</code> the name of the folder, <code>%%</code> a percent sign. Names with spaces are quoted for you. Programs are started directly, never through a shell, unless you choose to run them in a terminal tab.
      </p>
      {commands.map((a, i) => (
        <div key={a.id} className="action-card">
          <div className="action-grid">
            <label><span className="muted">Name</span><input className="text-input" value={a.label} onChange={(e) => change(a.id, { label: e.target.value })} /></label>
            <label><span className="muted">Button symbol</span><input className="text-input" maxLength={2} value={a.icon} placeholder="a letter or emoji" onChange={(e) => change(a.id, { icon: e.target.value })} /></label>
            <label><span className="muted">Program</span><input className="text-input" value={a.program} placeholder="code, notepad.exe, /usr/bin/vlc…" onChange={(e) => change(a.id, { program: e.target.value })} /></label>
            <label><span className="muted">Parameters</span><input className="text-input" value={a.params} onChange={(e) => change(a.id, { params: e.target.value })} /></label>
            <label><span className="muted">Start in</span><input className="text-input" value={a.startDir} placeholder="(the folder you are viewing)" onChange={(e) => change(a.id, { startDir: e.target.value })} /></label>
            <label>
              <span className="muted">Run</span>
              <Select
                ariaLabel="Run"
                value={a.runIn}
                options={[
                  { value: "program", label: "Start the program" },
                  { value: "terminal", label: "In a new terminal tab (for console programs)" },
                ]}
                onChange={(v) => change(a.id, { runIn: v as UserCommand["runIn"] })}
              />
            </label>
            <label className="inline-toggle"><input type="checkbox" checked={a.onButtonBar} onChange={(e) => change(a.id, { onButtonBar: e.target.checked })} /> On the button bar</label>
            <label className="inline-toggle"><input type="checkbox" checked={a.inMenu} onChange={(e) => change(a.id, { inMenu: e.target.checked })} /> In the Commands menu</label>
          </div>
          <div className="action-buttons">
            <button className="secondary" disabled={i === 0} onClick={() => move(i, -1)}>Move up</button>
            <button className="secondary" disabled={i === commands.length - 1} onClick={() => move(i, 1)}>Move down</button>
            <button className="secondary" onClick={() => updateSettings((s) => void (s.userCommands = (s.userCommands ?? []).filter((x) => x.id !== a.id)))}>Remove</button>
          </div>
        </div>
      ))}
      <button className="secondary" onClick={() => updateSettings((s) => void (s.userCommands = [...(s.userCommands ?? []), blankCommand()]))}>Add a command</button>
    </div>
  );
}

export function MaintenancePanel() {
  const settings = useStore((s) => s.settings)!;
  const { showToast } = useStore.getState();
  const [raw, setRaw] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const apply = async () => {
    try {
      const next = await api.importSettings(raw ?? "");
      useStore.setState({ settings: next });
      setError(null);
      showToast("Settings applied.");
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <div className="maintenance">
      <div className="button-row">
        <button className="secondary" onClick={() => void navigator.clipboard.writeText(JSON.stringify(settings, null, 2)).then(() => showToast("Settings copied."), (e) => showToast(String(e)))}>
          Copy all settings
        </button>
        <button className="secondary" onClick={() => setRaw(raw == null ? JSON.stringify(settings, null, 2) : null)}>
          {raw == null ? "Edit settings as text…" : "Close the text editor"}
        </button>
        <button className="secondary" onClick={() => useStore.getState().openSetup()}>
          Open setup wizard…
        </button>
        <button className="secondary" onClick={() => void api.configFolder().then((p) => { if (p) return api.openItem(p); }).catch((e) => showToast(String(e)))}>
          Open the settings folder
        </button>
        <button
          className="secondary"
          data-danger
          onClick={async () => {
            const r = await ask({
              title: "Reset every setting?",
              message: "All options return to their defaults, including theme, layout, shortcuts and custom actions. Files you imported stay in the settings folder.",
              buttons: [
                { id: "ok", label: "Reset everything", primary: true, danger: true },
                { id: "cancel", label: "Cancel" },
              ],
            });
            if (r?.button !== "ok") return;
            try {
              useStore.setState({ settings: await api.importSettings("{}") });
              showToast("Settings reset.");
            } catch (e) {
              showToast(String(e));
            }
          }}
        >
          Reset all settings
        </button>
      </div>
      {raw != null && (
        <>
          <textarea className="css-editor" spellCheck={false} aria-label="Settings as JSON" value={raw} onChange={(e) => setRaw(e.target.value)} />
          {error && <p className="muted warn">{error}</p>}
          <div className="button-row">
            <button className="primary" onClick={() => void apply()}>
              Apply
            </button>
          </div>
        </>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Default file manager
// ---------------------------------------------------------------------------

/** What the system's own file manager is called, for the wording here. */
const SYSTEM_FM: Record<string, string> = { windows: "File Explorer", macos: "Finder", linux: "the system's file manager" };

/** The switch that makes the app what the system starts for folders, and puts things back. */
export function DefaultFileManagerPanel() {
  const os = useStore((s) => s.info?.os) ?? "";
  const { showToast } = useStore.getState();
  const [status, setStatus] = useState<DefaultFmStatus | null>(() => getSettingsCache().defaultFmStatus);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!isMobileOs(os)) void api.defaultFmStatus().then((st) => {
      setSettingsCache({ defaultFmStatus: st });
      setStatus(st);
    }).catch(() => setStatus(null));
  }, [os]);

  // Phones have no single switch: the system asks which app to use, and remembers "Always".
  if (os === "android") {
    return (
      <div className="default-fm">
        <p className="muted">
          Android has no setting that names one file manager. Instead, the app is offered whenever another app opens a folder, taps "Open downloads", or opens a file with "Open with". Choose
          FAST File Explorer there and tap "Always" to make it the default for that kind of thing.
        </p>
        <div className="button-row">
          <button className="secondary" onClick={() => void (openAppDefaults() || showToast("This device has no such page."))}>
            Open this app's "Open by default" page
          </button>
        </div>
        <p className="muted">That page is also where a choice of "Always" is cleared again. The system's own Files app stays installed.</p>
      </div>
    );
  }
  if (os === "ios") {
    return (
      <div className="default-fm">
        <p className="muted">
          iPhone and iPad do not let any app take the place of Files. The app is listed under Share &gt; "Open in" for files other apps hand over, and its own folder appears inside Files.
        </p>
      </div>
    );
  }
  if (!status) return <p className="muted">Checking…</p>;
  const system = SYSTEM_FM[os] ?? "the system's file manager";

  const change = async (on: boolean) => {
    setBusy(true);
    try {
      const next = await api.defaultFmSet(on);
      setStatus(next);
      if (on && !next.active) showToast("The system did not take the change. Nothing was altered.");
      else showToast(on ? "Folders now open here." : `Folders open in ${system} again.`);
    } catch (e) {
      showToast(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="default-fm">
      <p className="muted" data-on={status.active || undefined}>
        {status.active ? "On. " : status.supported ? "Off. " : ""}
        {status.detail}
      </p>
      {status.supported && (
        <div className="button-row">
          {status.active ? (
            <button className="secondary" disabled={busy} onClick={() => void change(false)}>
              Give folders back to {status.previous ? "what was set before" : system}
            </button>
          ) : (
            <button className="primary" disabled={busy} onClick={() => void change(true)}>
              Make this the default file manager
            </button>
          )}
        </div>
      )}
      {status.limits.length > 0 && (
        <>
          <p className="muted">What stays with {system}:</p>
          <ul className="muted default-fm-limits">
            {status.limits.map((l) => (
              <li key={l}>{l}</li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}

/** Pick specific folders whose thumbnails can be scraped quietly in the background. */
export function ThumbBgDirsPanel() {
  const settings = useStore((s) => s.settings)!;
  const { updateSettings } = useStore.getState();
  const [draft, setDraft] = useState("");
  const raw = settings.advanced["thumbs.bgCacheDirs"];
  const dirs: string[] = Array.isArray(raw) ? raw.filter((x): x is string => typeof x === "string") : [];
  const detached = (window as unknown as { __VIEW__?: string }).__VIEW__ === "settings";

  const saveDirs = (next: string[]) =>
    updateSettings((s) => {
      if (next.length) s.advanced = { ...s.advanced, "thumbs.bgCacheDirs": next };
      else {
        const copy = { ...s.advanced };
        delete copy["thumbs.bgCacheDirs"];
        s.advanced = copy;
      }
    });

  const addDir = (p: string) => {
    const clean = p.trim();
    if (!clean) return;
    if (dirs.some((d) => samePlace(d, clean))) return;
    saveDirs([...dirs, clean]);
    setDraft("");
  };

  const browse = async () => {
    if (detached) {
      const r = await openDialog({ directory: true, multiple: false, title: "Choose folder for background thumbnails" });
      if (typeof r === "string") addDir(r);
      return;
    }
    const r = await pickFolder("Choose folder for background thumbnails", draft.trim() || undefined);
    if (r) addDir(r);
  };

  return (
    <div className="thumb-bg-dirs">
      <div className="loc-pick">
        <button type="button" className="secondary" onClick={() => void browse()}>
          Choose folder…
        </button>
        <input
          className="text-input"
          value={draft}
          placeholder="…or paste a folder path"
          spellCheck={false}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              addDir(draft);
            }
          }}
        />
        <button type="button" className="secondary" disabled={!draft.trim()} onClick={() => addDir(draft)}>
          Add
        </button>
      </div>
      {dirs.length > 0 ? (
        <ul className="loc-rules" aria-label="Folders selected for background thumbnail scraping">
          {dirs.map((d) => (
            <li key={d}>
              <code title={d}>{d}</code>
              <button type="button" className="secondary" onClick={() => saveDirs(dirs.filter((x) => x !== d))}>
                Remove
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="muted">No specific folders added yet.</p>
      )}
    </div>
  );
}

export function MediaToolsPanel() {
  const info = useStore((s) => s.info);
  const { showToast } = useStore.getState();
  const [installing, setInstalling] = useState<"ffmpeg" | "mediainfo" | null>(null);
  const [checking, setChecking] = useState(false);

  const tools = info?.mediaTools ?? { ffprobe: false, ffmpeg: false, mediainfo: false, preferred: null };
  const isMobile = info?.os === "android" || info?.os === "ios";

  const applyTools = (next: NonNullable<typeof info>["mediaTools"]) => {
    useStore.setState((s) => (s.info ? { info: { ...s.info, mediaTools: next } } : {}));
  };

  useEffect(() => {
    if (isMobile) return;
    let alive = true;
    void api
      .refreshMediaTools()
      .then((next) => {
        if (alive) applyTools(next);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [isMobile]);

  const recheck = async () => {
    setChecking(true);
    try {
      const next = await api.refreshMediaTools();
      applyTools(next);
      showToast(
        next.preferred
          ? `Detected ${next.preferred} for video metadata.`
          : "No external video metadata tools found yet.",
      );
    } catch (e) {
      showToast(String(e));
    } finally {
      setChecking(false);
    }
  };

  const install = async (tool: "ffmpeg" | "mediainfo", label: string) => {
    setInstalling(tool);
    try {
      const next = await api.installMediaTool(tool);
      applyTools(next);
      showToast(`Installed ${label}. Video metadata will now use ${next.preferred ?? label}.`);
    } catch (e) {
      showToast(String(e));
    } finally {
      setInstalling(null);
    }
  };

  return (
    <div className="media-tools-panel">
      <p className="muted">
        FAST File Explorer is licensed under <strong>GPL-3.0-or-later</strong>. These optional tools are downloaded
        separately via your system package manager (<code>winget</code>, Homebrew, or your Linux package manager) and
        are never bundled inside the app.
      </p>
      <div className="disk-card">
        <div className="disk-head">
          <strong>FFmpeg &amp; ffprobe</strong>
          <span className="muted">
            {tools.ffprobe || tools.ffmpeg
              ? [tools.ffprobe && "ffprobe", tools.ffmpeg && "ffmpeg"].filter(Boolean).join(" + ") + " installed"
              : "Not installed"}
          </span>
        </div>
        <p className="muted">
          Fast header-only codecs, HDR / Dolby Vision, bit depth, pixel format, audio/subtitle languages, chapters,
          accurate thumbnail seeking, and <em>Save frame as PNG</em>.
        </p>
        <p className="muted">
          <strong>License:</strong> LGPL-2.1-or-later / GPL-2.0-or-later (standard builds with x264/x265 such as{" "}
          <code>Gyan.FFmpeg</code> are GPL — compatible with GPL-3.0-or-later, invoked externally).
        </p>
        {!isMobile && (
          <div className="button-row">
            <button
              type="button"
              className="secondary"
              disabled={installing !== null || (tools.ffprobe && tools.ffmpeg)}
              onClick={() => void install("ffmpeg", "FFmpeg & ffprobe")}
            >
              {tools.ffprobe && tools.ffmpeg
                ? "Installed"
                : installing === "ffmpeg"
                  ? "Installing…"
                  : "Install FFmpeg & ffprobe"}
            </button>
          </div>
        )}
      </div>
      <div className="disk-card">
        <div className="disk-head">
          <strong>MediaInfo CLI</strong>
          <span className="muted">{tools.mediainfo ? "Installed" : "Not installed"}</span>
        </div>
        <p className="muted">
          Fallback inspection engine for container format, codec profiles, bit rate, HDR format, audio tracks, and
          subtitles when <code>ffprobe</code> is not installed.
        </p>
        <p className="muted">
          <strong>License:</strong> BSD-2-Clause (different, permissive license — compatible with GPL-3.0-or-later,
          invoked externally).
        </p>
        {!isMobile && (
          <div className="button-row">
            <button
              type="button"
              className="secondary"
              disabled={installing !== null || tools.mediainfo}
              onClick={() => void install("mediainfo", "MediaInfo CLI")}
            >
              {tools.mediainfo ? "Installed" : installing === "mediainfo" ? "Installing…" : "Install MediaInfo CLI"}
            </button>
          </div>
        )}
      </div>
      <div className="button-row">
        <button type="button" className="secondary" disabled={checking || installing !== null} onClick={() => void recheck()}>
          {checking ? "Checking…" : "Re-check installed tools"}
        </button>
      </div>
    </div>
  );
}

export function DataLimitsPanel() {
  const settings = useStore((s) => s.settings)!;
  const { updateSettings, showToast } = useStore.getState();
  const [status, setStatus] = useState<{
    window: { enabled: boolean; capBytes: number; windowSecs: number; pauseWhenFull: boolean; usedBytes: number; remainingBytes: number };
    maxSpeedKb: number;
    targetSpeedKb: number;
    bgReadLimitKb: number;
  } | null>(null);

  const load = useCallback(() => {
    void api.getDataLimitsStatus().then(setStatus).catch(() => {});
  }, []);

  useEffect(() => {
    load();
    const timer = window.setInterval(load, 1500);
    return () => window.clearInterval(timer);
  }, [load, settings.transfer, settings.advanced]);

  const w = status?.window;
  const capMb = settings.transfer.periodCapMb ?? 0;
  const maxKb = settings.transfer.maxSpeedKb ?? 0;
  const bgKb = adv<number>(settings, "perf.bgReadLimitKb");
  const pct = w && w.enabled && w.capBytes > 0 ? Math.min(100, Math.round((w.usedBytes / w.capBytes) * 100)) : 0;

  const applyPreset = (patch: { maxSpeedKb: number; targetSpeedKb: number; periodCapMb: number; periodMinutes: number; bgReadLimitKb: number }, label: string) => {
    updateSettings((s) => {
      s.transfer.maxSpeedKb = patch.maxSpeedKb;
      s.transfer.targetSpeedKb = patch.targetSpeedKb;
      s.transfer.periodCapMb = patch.periodCapMb;
      s.transfer.periodMinutes = patch.periodMinutes;
      s.advanced = { ...s.advanced, "perf.bgReadLimitKb": patch.bgReadLimitKb };
    });
    showToast(`Applied data limit preset: ${label}`);
  };

  return (
    <div className="storage-panel">
      <div className="rendering-status-bar">
        <span>
          <strong>Rolling period usage:</strong>{" "}
          {w?.enabled && w.capBytes > 0
            ? `${formatSize(w.usedBytes)} / ${formatSize(w.capBytes)} (${pct}% used over ${Math.round(w.windowSecs / 60)} min)`
            : `${formatSize(w?.usedBytes ?? 0)} tracked (unlimited)`}
        </span>
        <span className="muted">
          Total speed: {maxKb > 0 ? `${formatSize(maxKb * 1024)}/s` : "Unlimited"} · Background SSD reads: {bgKb > 0 ? `${formatSize(bgKb * 1024)}/s` : "Unlimited"}
        </span>
      </div>
      {w?.enabled && w.capBytes > 0 && (
        <div className="meter" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
          <div className="meter-fill" style={{ width: `${pct}%` }} />
        </div>
      )}
      <div className="button-row">
        <button
          type="button"
          className="secondary"
          disabled={capMb === 0 && maxKb === 0 && bgKb === 0}
          onClick={() => applyPreset({ maxSpeedKb: 0, targetSpeedKb: 0, periodCapMb: 0, periodMinutes: 60, bgReadLimitKb: 0 }, "Unlimited")}
        >
          Unlimited (off)
        </button>
        <button
          type="button"
          className="secondary"
          onClick={() => applyPreset({ maxSpeedKb: 51200, targetSpeedKb: 0, periodCapMb: 10240, periodMinutes: 60, bgReadLimitKb: 16384 }, "50 MB/s · 10 GB/hr")}
        >
          Gentle (50 MB/s · 10 GB/hr)
        </button>
        <button
          type="button"
          className="secondary"
          onClick={() => applyPreset({ maxSpeedKb: 10240, targetSpeedKb: 0, periodCapMb: 2048, periodMinutes: 60, bgReadLimitKb: 4096 }, "10 MB/s · 2 GB/hr")}
        >
          Strict SSD guard (10 MB/s · 2 GB/hr)
        </button>
        <button
          type="button"
          className="secondary"
          onClick={() =>
            void api
              .resetDataLimitWindow()
              .then((win) => {
                setStatus((cur) => (cur ? { ...cur, window: win } : cur));
                showToast("Rolling transfer budget reset to 0.");
              })
              .catch(() => {})
          }
        >
          Reset window counter
        </button>
      </div>
    </div>
  );
}
