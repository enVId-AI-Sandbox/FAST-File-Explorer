// Settings: one searchable screen, divided into sections, generated from
// src/settings/schema.ts. Changes apply and save immediately.

import { isMobileNow, useMobile } from "../util/device";
import { Select } from "./CustomSelect";
import { usePhoneChrome } from "../util/chrome";
import { applyUiPreset, UI_PRESETS } from "../settings/presets";
import { useT } from "../i18n";
import { About } from "./About";
import { Docs } from "./Docs";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type IndexMemoryEstimate } from "../api";
import { getSettingsCache, prefetchSettingsData, setSettingsCache } from "../util/settingsCache";
import { useEffect, useMemo, useRef, useState } from "react";
import { formatCount, formatSize } from "../util/format";
import { IconsPanel } from "./IconPicker";
import { isSettingLocked, PRESET_CONTROLLED_KEYS, RENDERING_LOCKED_KEYS, toggleSettingLock } from "../settings/presets";
import { SECTIONS, SETTINGS, getSetting, setSetting, type SettingDef } from "../settings/schema";
import { groupSettingsBySection, sectionHasSettings } from "../settings/search";
import { useStore } from "../store";
import { adv } from "../settings/advanced";
import { MENU_CATALOG } from "./ContextMenu";
import { Icon } from "./Icons";
import { DeleteGuardPanel, LocksPanel, SshLoginsPanel } from "./Locks";
import { MacAccessPanel } from "./MacAccess";
import { UpdatesPanel } from "./UpdatesPanel";
import { getAppZoom } from "../util/appZoom";
import { FeatureRequestBox } from "./FeatureRequestBox";
import { PerfPresetsPanel, ProfilesPanel, ResourcesPanel, UiPresetsPanel } from "./PresetPanels";
import { shouldShowBatteryWarning, useBatteryStatus } from "../util/battery";
import { ActivityLogPanel } from "./ActivityLogPanel";
import { MetricsSettingsSection } from "./Metrics";
import { DataLimitsPanel, FolderViewsPanel, CustomActionsPanel, UserCommandsPanel, TransferMethodsPanel, DefaultFileManagerPanel, FontAreasPanel, FontPicker, FontSelect, ImportsManager, KeysPanel, LayoutEditor, MaintenancePanel, MediaToolsPanel, StoragePanel, ThemeGallery, ThumbBgDirsPanel } from "./SettingsPanels";

function CacheEverythingWarning({ enabled }: { enabled: boolean }) {
  const [est, setEst] = useState<IndexMemoryEstimate | null>(() => getSettingsCache().indexMemoryEstimate);
  useEffect(() => {
    let alive = true;
    void api.indexMemoryEstimate().then((r) => {
      setSettingsCache({ indexMemoryEstimate: r });
      if (alive) setEst(r);
    }).catch(() => {});
    return () => {
      alive = false;
    };
  }, [enabled]);
  const estText = est && est.estimatedFullRamBytes > 0
    ? ` Estimated RAM impact based on what has been indexed so far (${formatCount(est.totalEntries)} items): ~${formatSize(est.estimatedFullRamBytes)} (${est.systemPercent.toFixed(1)}% of installed memory), right into RAM${enabled ? ` — ${formatSize(est.inMemoryBytes)} currently in memory` : ""}.`
    : " No full drive index has been saved yet; once indexing completes, enabling this will load the entire index straight into RAM.";
  return (
    <span className="setting-warning" role="note">
      ⚠ WARNING: Enabling this may eat up a significant chunk of system memory.{estText}
    </span>
  );
}

function ControlFor({ def }: { def: SettingDef }) {
  const t = useT();
  const settings = useStore((s) => s.settings)!;
  const { updateSettings } = useStore.getState();
  const value = getSetting(settings, def.key);
  const set = (v: unknown) =>
    updateSettings((s) => {
      setSetting(s, def.key, v);
      // A hand-made choice is kept when a performance preset is applied.
      if (def.key === "performance.backgroundMode") s.performance.backgroundLocked = true;
      if (RENDERING_LOCKED_KEYS.has(def.key)) s.performance.renderingLocked = true;
    });
  const c = def.control;

  // Text-like fields save when editing stops, not on every keystroke.
  const [draft, setDraft] = useState(String(value ?? ""));
  useEffect(() => setDraft(String(value ?? "")), [value]);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const setLater = (text: string, convert: (t: string) => unknown = (t) => t) => {
    setDraft(text);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => set(convert(text)), 350);
  };

  switch (c.type) {
    case "toggle": {
      const on = c.invert ? !value : !!value;
      return (
        <button
          role="switch"
          aria-checked={on}
          aria-label={def.label}
          className="switch"
          data-on={on ? true : undefined}
          onClick={() => set(c.invert ? on : !on)}
        >
          <span />
        </button>
      );
    }
    case "select":
      return (
        <Select
          ariaLabel={t(def.label)}
          value={String(value)}
          options={c.options.map((o) => ({ value: o.value, label: t(o.label) }))}
          onChange={(v) => set(v)}
        />
      );
    case "number": {
      const clamped = (raw: string) => Math.max(c.min, Math.min(c.max, Math.round(Number(raw) || 0)));
      const showSlider = c.unit === "%" && c.min >= 10 && c.max <= 250;
      return (
        <span className="number-field">
          {showSlider && (
            <input
              type="range"
              className="zoom-range"
              aria-label={`${def.label} slider`}
              min={c.min}
              max={c.max}
              step={c.step ?? 5}
              value={Math.max(c.min, Math.min(c.max, Number(value) || c.min))}
              onChange={(e) => {
                const n = clamped(e.target.value);
                setDraft(String(n));
                set(n);
              }}
            />
          )}
          <input
            type="number"
            aria-label={def.label}
            min={c.min}
            max={c.max}
            step={c.step ?? 1}
            value={draft}
            onChange={(e) => setLater(e.target.value, clamped)}
          />
          {c.unit && <span className="muted">{c.unit}</span>}
        </span>
      );
    }
    case "text":
      return (
        <input
          className="text-input"
          type={c.secret ? "password" : "text"}
          autoComplete="off"
          aria-label={def.label}
          value={draft}
          placeholder={c.placeholder}
          onChange={(e) => setLater(e.target.value)}
        />
      );
    case "color":
      return <input type="color" aria-label={def.label} value={String(value)} onChange={(e) => setLater(e.target.value)} />;
    case "css":
      return (
        <textarea
          className="css-editor"
          aria-label={def.label}
          spellCheck={false}
          value={draft}
          placeholder={c.placeholder ?? ":root {\n  --accent: #ff8a3d;\n  --radius: 4px;\n}\n\n.file-row[data-kind=\"folder\"] .file-name {\n  font-weight: 600;\n}"}
          onChange={(e) => setLater(e.target.value)}
        />
      );
    case "themes":
      return <ThemeGallery />;
    case "font":
      return <FontPicker />;
    case "imports":
      return <ImportsManager />;
    case "layout":
      return <LayoutEditor />;
    case "storage":
      return <StoragePanel />;
    case "activityLog":
      return <ActivityLogPanel />;
    case "perfPresets":
      return <PerfPresetsPanel />;
    case "uiPresets":
      return <UiPresetsPanel />;
    case "profiles":
      return <ProfilesPanel />;
    case "resources":
      return <ResourcesPanel />;
    case "locks":
      return <LocksPanel />;
    case "sshLogins":
      return <SshLoginsPanel />;
    case "deleteGuard":
      return <DeleteGuardPanel />;
    case "macAccess":
      return <MacAccessPanel />;
    case "defaultFm":
      return <DefaultFileManagerPanel />;
    case "setupWizard":
      return (
        <button type="button" className="secondary setting-action-btn" onClick={() => useStore.getState().openSetup()}>
          {t("Open setup wizard…")}
        </button>
      );
    case "updates":
      return <UpdatesPanel />;
    case "icons":
      return <IconsPanel />;
    case "fontAreas":
      return <FontAreasPanel />;
    case "fontFamily":
      return <FontSelect label={def.label} value={String(value ?? "")} onChange={set} fixedWidth={c.fixedWidth} defaultLabel={c.fixedWidth ? "Default fixed-width font" : "Same as the app"} />;
    case "methods":
      return <TransferMethodsPanel />;
    case "dataLimits":
      return <DataLimitsPanel />;
    case "metrics":
      return <MetricsSettingsSection />;
    case "thumbBgDirs":
      return <ThumbBgDirsPanel />;
    case "mediaTools":
      return <MediaToolsPanel />;
    case "featureRequest":
      return <FeatureRequestBox />;
    case "menuItems": {
      const hidden = new Set(value as string[]);
      return (
        <div className="check-grid">
          {MENU_CATALOG.map((m) => (
            <label key={m.id}>
              <input
                type="checkbox"
                checked={!hidden.has(m.id)}
                onChange={(e) => {
                  const next = new Set(hidden);
                  e.target.checked ? next.delete(m.id) : next.add(m.id);
                  set([...next]);
                }}
              />
              {m.label}
            </label>
          ))}
        </div>
      );
    }
  }
}

/** Keep a dragged panel at least partly on screen (coordinates in zoomed CSS px). */
function clampOffset(x: number, y: number, w: number, h: number, z = getAppZoom()) {
  const vw = window.innerWidth / z;
  const vh = window.innerHeight / z;
  const maxX = vw / 2 + w / 2 - 80;
  const maxY = vh / 2 + h / 2 - 40;
  return { x: Math.max(-maxX, Math.min(maxX, x)), y: Math.max(-(vh / 2 - h / 2), Math.min(maxY, y)) };
}

/** Always at the bottom of Settings: save, discard, and whether changes save by themselves. */
function SaveBar() {
  const unsaved = useStore((s) => s.unsaved);
  const auto = useStore((s) => adv<boolean>(s.settings, "ui.autoSave"));
  const undoDepth = useStore((s) => s.settingsUndoDepth);
  const redoDepth = useStore((s) => s.settingsRedoDepth);
  const { saveSettings, discardSettings, updateSettings, undoSettings, redoSettings, undoAllSettings } = useStore.getState();
  return (
    <div className="save-bar" data-unsaved={unsaved || undefined}>
      <span className="save-undo">
        <button className="secondary" disabled={!undoDepth} onClick={undoSettings} title="Undo the last change (Ctrl+Z). You can undo until you close Settings.">
          Undo
        </button>
        <button className="secondary" disabled={!redoDepth} onClick={redoSettings} title="Redo (Ctrl+Shift+Z)">
          Redo
        </button>
        <button className="secondary" disabled={!undoDepth} onClick={undoAllSettings} title="Put every setting back to what it was when you opened Settings">
          Undo all{undoDepth ? ` (${undoDepth})` : ""}
        </button>
      </span>
      <label className="save-auto">
        <input type="checkbox" checked={auto} onChange={(e) => updateSettings((s) => void (s.advanced["ui.autoSave"] = e.target.checked))} /> Save changes automatically
      </label>
      <span className="muted grow">{unsaved ? "You have changes that are applied but not saved." : auto ? "Saved as you go. Undo works until you close Settings." : "Everything is saved."}</span>
      <button className="secondary" disabled={!unsaved} onClick={discardSettings}>Discard</button>
      <button className="primary" onClick={saveSettings}>Save</button>
    </div>
  );
}

export interface MobileSectionGroup {
  title: string;
  items: { id: string; icon: string; subtitle: string }[];
}

const MOBILE_SECTION_GROUPS: MobileSectionGroup[] = [
  {
    title: "Personalize",
    items: [
      { id: "Appearance", icon: "star", subtitle: "Density, row spacing, fonts & style" },
      { id: "Themes", icon: "grid", subtitle: "Dark mode, colors & accent palettes" },
      { id: "Presets and profiles", icon: "preset", subtitle: "Google, Samsung, Apple looks & speed" },
      { id: "Folder views", icon: "list", subtitle: "List, grid, columns & sort defaults" },
    ],
  },
  {
    title: "Files & Performance",
    items: [
      { id: "General", icon: "home", subtitle: "Start page, hidden files & delete rules" },
      { id: "Thumbnails", icon: "camera", subtitle: "Image & video preview quality and cache" },
      { id: "Performance", icon: "cpu", subtitle: "Worker threads, memory caps & smoothness" },
      { id: "File transfers", icon: "forward", subtitle: "Copy speed, verification & conflicts" },
      { id: "Data & speed limits", icon: "speed", subtitle: "Transfer speed caps, rolling data budget & SSD read limits" },
      { id: "Search", icon: "search", subtitle: "Search index & folder scope defaults" },
    ],
  },
  {
    title: "System & Safety",
    items: [
      { id: "Storage", icon: "drive", subtitle: "Caches, disk footprint & storage paths" },
      { id: "Privacy and locks", icon: "lock", subtitle: "Saved logins, delete guard & telemetry" },
      { id: "Notifications", icon: "info", subtitle: "Alerts & completion notices" },
      { id: "Updates", icon: "download", subtitle: "Release checks & mobile download link" },
      { id: "Right-click menu", icon: "more", subtitle: "Customize context & sheet actions" },
      { id: "Terminal", icon: "terminal", subtitle: "Shell options & SSH terminal styling" },
    ],
  },
  {
    title: "Diagnostics & Info",
    items: [
      { id: "Metrics", icon: "chart", subtitle: "Live timings & telemetry viewer" },
      { id: "Logs", icon: "clock", subtitle: "Recent activity & problem logs" },
      { id: "Advanced", icon: "settings", subtitle: "Custom commands & maintenance" },
      { id: "Documentation", icon: "folderOpen", subtitle: "User guide & troubleshooting" },
      { id: "About", icon: "info", subtitle: "Version, build info & license" },
    ],
  },
];

export function mobileSectionGroupsFor(
  available: SettingDef[],
  os: string | undefined,
): MobileSectionGroup[] {
  const alwaysShown = new Set<string>(["Folder views", "Advanced", "Documentation", "About"]);
  const allowed = new Set<string>(
    SECTIONS.filter(
      (s) =>
        (s !== "macOS permissions" || os === "macos") &&
        s !== "Layout" &&
        s !== "Navigation pane" &&
        (sectionHasSettings(available, s) || alwaysShown.has(s)),
    ),
  );
  return MOBILE_SECTION_GROUPS.map((g) => ({
    title: g.title,
    items: g.items.filter((i) => allowed.has(i.id)),
  })).filter((g) => g.items.length > 0);
}

export function SettingsView({ detached = false }: { detached?: boolean }) {
  const t = useT();
  const mobile = useMobile();
  const phoneChrome = usePhoneChrome();
  const os = useStore((s) => s.info?.os);
  const settings = useStore((s) => s.settings);
  const initialQuery = useRef(useStore.getState().settingsQuery);
  const initialSection = useRef(useStore.getState().settingsSection);
  const [query, setQuery] = useState(() => {
    const q = initialQuery.current;
    if (q) useStore.setState({ settingsQuery: "" });
    return q;
  });
  const [section, setSection] = useState<string>(() => {
    const want = initialSection.current;
    return (SECTIONS as readonly string[]).includes(want) ? want : SECTIONS[0];
  });
  const [mobilePage, setMobilePage] = useState<"index" | "detail">(() =>
    initialQuery.current || (SECTIONS as readonly string[]).includes(initialSection.current) ? "detail" : "index",
  );
  useEffect(() => {
    void prefetchSettingsData({ os });
  }, [os]);
  useEffect(() => {
    if (useStore.getState().settingsSection) useStore.setState({ settingsSection: "" });
  }, []);
  // Changes can be undone until Settings is closed; closing makes them final.
  useEffect(() => {
    useStore.getState().beginSettingsSession();
    // Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y undo and redo settings changes, wherever focus is inside the window (a button
    // that was just pressed may have lost it), except while typing in a box, which keeps its own undo.
    const onKey = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
      const k = e.key.toLowerCase();
      if (k !== "z" && k !== "y") return;
      const t = e.target as HTMLElement | null;
      const typing = !!t && (t.tagName === "TEXTAREA" || (t.tagName === "INPUT" && /^(text|search|number|email|url|password)?$/.test((t as HTMLInputElement).type)) || t.isContentEditable);
      if (typing) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      const st = useStore.getState();
      if (k === "y" || e.shiftKey) st.redoSettings();
      else st.undoSettings();
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      useStore.getState().endSettingsSession();
    };
  }, []);
  const pos = useStore((s) => s.settingsPos);
  const panel = useRef<HTMLDivElement>(null);
  const picking = useStore((s) => !detached && !!s.picker);
  const close = () => (detached ? void getCurrentWindow().close() : useStore.setState({ settingsOpen: false }));

  // Drag the panel by its title. Where it was left is kept for next time.
  const stopDragRef = useRef<(() => void) | null>(null);
  useEffect(() => () => stopDragRef.current?.(), []);
  const startDrag = (e: React.PointerEvent) => {
    if (detached || e.button !== 0 || !panel.current) return;
    const start = { px: e.clientX, py: e.clientY, x: pos.x, y: pos.y };
    const z = getAppZoom();
    const box = panel.current.getBoundingClientRect();
    const move = (ev: PointerEvent) =>
      useStore.setState({ settingsPos: clampOffset(start.x + (ev.clientX - start.px) / z, start.y + (ev.clientY - start.py) / z, box.width / z, box.height / z, z) });
    const up = () => {
      if (stopDragRef.current === up) stopDragRef.current = null;
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      window.removeEventListener("blur", up);
    };
    stopDragRef.current?.();
    stopDragRef.current = up;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
    window.addEventListener("blur", up);
    e.preventDefault();
  };
  const detach = () => {
    void api
      .openSettingsWindow()
      .then(() => useStore.setState({ settingsOpen: false }))
      .catch((err) => useStore.getState().showToast(String(err)));
  };

  const available = useMemo(() => SETTINGS.filter((d) => !d.os || (os && d.os.includes(os))), [os]);
  const mobileGroups = useMemo(() => mobileSectionGroupsFor(available, os), [available, os]);
  const battery = useBatteryStatus();
  const q = query.trim().toLowerCase();
  const bySection = useMemo(
    () => groupSettingsBySection(available, SECTIONS, section, q),
    [available, q, section],
  );
  const showMobileIndex = mobile && !q && mobilePage === "index";
  const mobilePresets = useMemo(() => UI_PRESETS.filter((p) => p.mobile), []);
  const density = settings?.appearance.density ?? "comfortable";

  const dialog = (
      <div
        ref={panel}
        className="settings"
        data-detached={detached || undefined}
        data-mobile={mobile || undefined}
        data-mobile-page={mobile ? (showMobileIndex ? "index" : "detail") : undefined}
        style={detached || mobile ? undefined : { transform: `translate(${pos.x}px, ${pos.y}px)` }}
        role="dialog"
        aria-modal="true"
        aria-label="Settings"
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === "Escape") close();
          e.stopPropagation();
        }}
      >
        {mobile ? (
          <header className="m-settings-head">
            <div className="m-settings-top">
              {!showMobileIndex ? (
                <button
                  type="button"
                  className="m-back m-settings-back"
                  aria-label="Back to settings categories"
                  onClick={() => {
                    if (q) setQuery("");
                    else setMobilePage("index");
                  }}
                >
                  <Icon name={phoneChrome === "google" ? "back" : "chevron"} size={phoneChrome === "google" ? 20 : 18} />
                  {phoneChrome === "apple" && <span>Settings</span>}
                </button>
              ) : (
                <span className="m-settings-spacer" aria-hidden="true" />
              )}
              <h2 className="m-settings-title">{showMobileIndex ? t("Settings") : q ? t("Results") : t(section)}</h2>
              <button type="button" className="m-text-button m-settings-done" aria-label="Close settings" onClick={close}>
                {phoneChrome === "apple" ? t("Done") : <Icon name="close" size={20} />}
              </button>
            </div>
            {(showMobileIndex || q) && (
              <div className="m-settings-search-wrap">
                <div className="m-search m-settings-search">
                  <Icon name="search" size={17} />
                  <input
                    value={query}
                    placeholder={t("Search all settings…")}
                    aria-label={t("Search settings")}
                    onChange={(e) => setQuery(e.target.value)}
                  />
                  {query && (
                    <button type="button" className="m-icon-button" aria-label="Clear search" onClick={() => setQuery("")}>
                      <Icon name="close" size={15} />
                    </button>
                  )}
                </div>
              </div>
            )}
          </header>
        ) : (
          <aside className="settings-nav">
            <h2
              className="settings-drag"
              data-draggable={!detached || undefined}
              title={detached ? undefined : "Drag to move. Double-click to put it back in the middle."}
              onPointerDown={startDrag}
              onDoubleClick={() => useStore.setState({ settingsPos: { x: 0, y: 0 } })}
            >
              Settings
            </h2>
            <div className="search-box">
              <Icon name="search" size={14} />
              <input autoFocus={!isMobileNow()} value={query} placeholder="Search settings" aria-label="Search settings" onChange={(e) => setQuery(e.target.value)} />
            </div>
            {SECTIONS.filter((s) => sectionHasSettings(available, s) || ["Folder views", "Advanced", "Documentation", "About"].includes(s)).map((s) => (
              <button
                key={s}
                className="side-item"
                data-active={(!q && section === s) || undefined}
                onClick={() => {
                  setQuery("");
                  setSection(s);
                }}
              >
                {s}
              </button>
            ))}
          </aside>
        )}
        <div className="settings-body">
          <div className="settings-scroll">
          {!mobile && (
            <div className="settings-close">
              {detached ? (
                <button className="secondary reattach" title="Put Settings back inside the main window" onClick={() => void api.reattach("settings").catch((err) => useStore.getState().showToast(String(err)))}>
                  <Icon name="popin" size={13} /> Reattach to window
                </button>
              ) : (
                <button className="icon-button" aria-label="Open in its own window" title="Open in its own window: move it anywhere and resize it" onClick={detach}>
                  <Icon name="popout" />
                </button>
              )}
              <button className="icon-button" aria-label="Close settings" onClick={close}>
                <Icon name="close" />
              </button>
            </div>
          )}
          {showMobileIndex ? (
            <div className="m-settings-home">
              <section className="m-settings-quick">
                <div className="m-quick-card">
                  <div className="m-quick-head">
                    <strong>Device Look</strong>
                    <span className="muted">Switch interface theme & layout</span>
                  </div>
                  <div className="m-quick-pills" role="group" aria-label="Mobile look preset">
                    {mobilePresets.map((p) => (
                      <button
                        key={p.id}
                        type="button"
                        className="m-quick-pill"
                        data-on={phoneChrome === p.id || undefined}
                        onClick={() => {
                          const dark = typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: dark)").matches;
                          useStore.getState().updateSettings((s) => applyUiPreset(s, p, !!dark));
                        }}
                      >
                        {p.name}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="m-quick-card">
                  <div className="m-quick-head">
                    <strong>Folder Spacing</strong>
                    <span className="muted">Expanded Samsung cards vs compact rows</span>
                  </div>
                  <div className="m-quick-pills" role="group" aria-label="Folder spacing">
                    {(
                      [
                        ["comfortable", "Expanded"],
                        ["compact", "Compact"],
                        ["ultraCompact", "Dense"],
                      ] as const
                    ).map(([id, label]) => (
                      <button
                        key={id}
                        type="button"
                        className="m-quick-pill"
                        data-on={density === id || undefined}
                        onClick={() => useStore.getState().updateSettings((s) => void (s.appearance.density = id))}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                </div>
              </section>
              {mobileGroups.map((group) => (
                <section key={group.title} className="m-settings-group">
                  <h3>{group.title}</h3>
                  <div className="m-settings-card">
                    {group.items.map((item) => (
                      <button
                        key={item.id}
                        type="button"
                        className="m-settings-row"
                        onClick={() => {
                          setQuery("");
                          setSection(item.id);
                          setMobilePage("detail");
                        }}
                      >
                        <span className="m-settings-row-icon"><Icon name={item.icon} size={18} /></span>
                        <span className="m-settings-row-text">
                          <strong>{t(item.id)}</strong>
                          <span>{item.subtitle}</span>
                        </span>
                        <Icon name="chevron" size={15} />
                      </button>
                    ))}
                  </div>
                </section>
              ))}
            </div>
          ) : (
            <div className="settings-section-stage" key={q ? "__search__" : section}>
              {q && bySection.length === 0 && <p className="muted">No settings match "{query}".</p>}
              {bySection.map(([name, defs]) => (
            <section key={name}>
              <h3>{t(name)}</h3>
              {defs.map((d) => {
                const wide = ["css", "menuItems", "themes", "imports", "layout", "storage", "activityLog", "perfPresets", "uiPresets", "profiles", "resources", "locks", "deleteGuard", "macAccess", "methods", "dataLimits", "metrics", "icons", "fontAreas", "thumbBgDirs", "updates", "featureRequest"].includes(d.control.type);
                const lockable = PRESET_CONTROLLED_KEYS.has(d.key);
                const locked = lockable && !!settings && isSettingLocked(settings, d.key);
                return (
                  <div key={d.key} className="setting" data-wide={wide || undefined} data-setting={d.key}>
                    <div className="setting-text">
                      <span className="setting-label">
                        {t(d.label)}
                        {lockable && (
                          <button
                            type="button"
                            className="preset-lock-pill"
                            data-locked={locked || undefined}
                            title={locked ? "Kept unchanged when you switch performance presets (click to let presets change it again)" : "Click to keep this setting when switching performance presets"}
                            onClick={() => useStore.getState().updateSettings((s) => toggleSettingLock(s, d.key))}
                          >
                            <Icon name="lock" size={11} />
                            {locked ? "Locked from presets" : "Lock"}
                          </button>
                        )}
                      </span>
                      {d.description && <span className="muted">{t(d.description)}</span>}
                      {d.key === "advanced.cache.everythingInMemory" && (
                        <CacheEverythingWarning enabled={!!settings && getSetting(settings, d.key) === true} />
                      )}
                      {d.warning && <span className="setting-warning" role="note">⚠ {t(d.warning)}</span>}
                      {d.batteryWarning && shouldShowBatteryWarning(battery.onBattery, d.batteryWarnAlways, !!settings && getSetting(settings, d.key) === true) && (
                        <span className="setting-warning" role="note">⚠ {t(d.batteryWarning)}</span>
                      )}
                    </div>
                    <ControlFor def={d} />
                  </div>
                );
              })}
            </section>
          ))}
          {!q && section === "Folder views" && <FolderViewsPanel />}
          {!q && section === "Advanced" && (
            <>
              <section>
                <h3>Keyboard and mouse</h3>
                <KeysPanel />
              </section>
              <section>
                <h3>Your own right-click actions</h3>
                <CustomActionsPanel />
              </section>
              <section>
                <h3>User commands (button bar and Commands menu)</h3>
                <UserCommandsPanel />
              </section>
              <section>
                <h3>Maintenance</h3>
                <MaintenancePanel />
              </section>
            </>
          )}
          {!q && section === "Documentation" && <Docs />}
          {!q && section === "About" && (
            <section>
              <h3>About</h3>
              <About />
            </section>
          )}
            </div>
          )}
          </div>
          {!mobile && <SaveBar />}
        </div>
      </div>
  );
  // Out of the way while a folder is chosen, but still mounted so what was typed and the scroll position are kept.
  return detached ? dialog : (
    <div className="modal-backdrop" onMouseDown={close} hidden={picking} style={picking ? { display: "none" } : undefined}>
      {dialog}
    </div>
  );
}
