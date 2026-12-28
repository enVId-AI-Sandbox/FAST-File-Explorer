import { useT } from "./i18n";
import { onSuspendChange, isSuspended, startUnloader, rememberScrolls, restoreScrolls, keepSelection } from "./util/unload";
import { dropThumbCache, trimThumbCache } from "./components/Thumb";
import { clearFolderFillCache, trimFolderFillCache } from "./util/folderFill";
import { forgetSniffed, trimSniffed } from "./util/sniffCache";
import { clearOpenerCache, trimOpenerCache } from "./util/opener";
import { Component, Suspense, lazy, type ReactNode, useEffect, useState, useSyncExternalStore } from "react";
import { adoptJobs, api, on } from "./api";
import { isTrayDormant, setTrayDormant } from "./util/crashTrail";
import { adv } from "./settings/advanced";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { CaptionStrip, CommandBar, FilterPanel, Sidebar, TabBar, Toolbar } from "./components/Chrome";
import { isWindowsChrome, useChrome } from "./util/chrome";
import { DetailsPane } from "./components/DetailsPane";
import { clearSessionSizes, FileView, trimSessionSizes } from "./components/FileView";
import { Shell, useLayout } from "./components/Layout";
import { Dialog, DragOverlay, OpenWithDialog, PropertiesDialog, Toast } from "./components/Overlays";
import { PermissionsDialog } from "./components/PermissionsDialog";
import { LockDialog } from "./components/Locks";
import { MacAccessPrompt } from "./components/MacAccess";
import { IconContextMenu, IconPickerDialog } from "./components/IconPicker";
import { GlobalContextMenu } from "./components/ContextMenu";
import { ChooseDetails } from "./components/ChooseDetails";
import { openTools } from "./components/toolsOpen";
import { MillerColumns, PaneNavBar } from "./components/Panes";
import { SplitArea } from "./components/Split";
import { MergeOffer } from "./components/MergeOffer";
import { handOver, useMerge } from "./util/mergeWindows";
import { paneCommand, plainFolder, useSplit } from "./split/state";
import { leaves as splitLeaves } from "./util/splitLayout";
import { startTaskbarProgress } from "./util/taskbarWire";
import { ButtonBar, CommandLine } from "./components/UserCommands";
import { isMobileOs, saveTextFileToDevice } from "./util/native";
import { toggleTerminalPanel, useTerminal } from "./terminal/state";
import { PickBar } from "./components/PickBar";
import { latestLabel } from "./components/UpdatesPanel";
import { Notices } from "./components/Notices";
import { DetachedTransfers, Transfers } from "./components/Transfers";
import { BugReportModal } from "./components/BugReportModal";
import { DrivesView, HomeView, SearchView } from "./components/Views";
import { commandById, commandsFor, commandsForSequence, comboOf, hasSequencePrefix, mouseComboOf } from "./settings/keys";
import { noteFsActivity, startLiveTracker, useLive } from "./util/liveFiles";
import { barAtElement, stepBarScale, type ZoomableBar } from "./util/barZoom";
import { wheelSteps } from "./util/zoomKeys";
import { ask, deletePaths, onJobFinished, redoLast, showProperties, tabTitle, undoLast, useStore } from "./store";
import { useAppearance } from "./useAppearance";
import { HOME, THIS_PC, archiveDisplay, isAppLocation, isArchiveLoc, isRemote, isSshLoc, parentPath, parseLocation, searchLocation } from "./util/path";
import { Tooltips } from "./components/Tooltip";
import { listenForExternalDrops } from "./externalDrop";
import { panelsAt, type PanelId } from "./util/layout";
import { useMobile } from "./util/device";
import { shortVersion } from "./util/format";
import { crumb, installTrail } from "./util/crashTrail";
import { whenIdle } from "./util/idle";

// Parts that most sessions never open are loaded when first needed, so the first screen has less to read.
const Tools = lazy(() => import("./components/Tools").then((m) => ({ default: m.Tools })));
const TodoDialog = lazy(() => import("./components/Todo").then((m) => ({ default: m.TodoDialog })));
const TasksView = lazy(() => import("./components/Tasks").then((m) => ({ default: m.TasksView })));
const Viewer = lazy(() => import("./components/Viewer").then((m) => ({ default: m.Viewer })));
const Setup = lazy(() => import("./components/Setup").then((m) => ({ default: m.Setup })));
const SettingsView = lazy(() => import("./components/SettingsView").then((m) => ({ default: m.SettingsView })));
const MetricsModal = lazy(() => import("./components/Metrics").then((m) => ({ default: m.MetricsModal })));
const DetachedMetrics = lazy(() => import("./components/Metrics").then((m) => ({ default: m.DetachedMetrics })));
const TerminalPanel = lazy(() => import("./components/Terminal").then((m) => ({ default: m.TerminalPanel })));
const DetachedTerminal = lazy(() => import("./components/Terminal").then((m) => ({ default: m.DetachedTerminal })));
const BatchRename = lazy(() => import("./components/BatchRename").then((m) => ({ default: m.BatchRename })));
const GoToDialog = lazy(() => import("./components/GoToDialog").then((m) => ({ default: m.GoToDialog })));
const CommandPalette = lazy(() => import("./components/CommandPalette").then((m) => ({ default: m.CommandPalette })));
const QuickSearchModal = lazy(() => import("./components/QuickSearchModal").then((m) => ({ default: m.QuickSearchModal })));
const NetworkSignIn = lazy(() => import("./components/NetworkSignIn").then((m) => ({ default: m.NetworkSignIn })));
const ConnectServer = lazy(() => import("./components/ConnectServer").then((m) => ({ default: m.ConnectServer })));
const ShareDialog = lazy(() => import("./components/Share").then((m) => ({ default: m.ShareDialog })));
const AnalyzerView = lazy(() => import("./components/Analyzer").then((m) => ({ default: m.AnalyzerView })));
const TrashView = lazy(() => import("./components/Trash").then((m) => ({ default: m.TrashView })));
const SmartClearView = lazy(() => import("./components/SmartClear").then((m) => ({ default: m.SmartClearView })));
const MobileApp = lazy(() => import("./components/Mobile").then((m) => ({ default: m.MobileApp })));

/**
 * Parts that load their code on demand. Each has its own boundary, so the window never waits for them: without it
 * the first screen stays blank until every one of these files has been read. `later` holds back the ones that
 * draw nothing until opened, so their files are read after the first screen is up.
 */
function Part({ children, later }: { children: React.ReactNode; later?: boolean }) {
  const [on, setOn] = useState(!later);
  useEffect(() => (later ? whenIdle(() => setOn(true), 300) : undefined), [later]);
  return on ? <Suspense fallback={null}>{children}</Suspense> : null;
}

function AppInner() {
  // Follows files that are being written, so their size and speed stay current.
  // Progress on the icon in the taskbar while something is copying, deleting or running.
  useEffect(() => startTaskbarProgress(), []);

  useEffect(() => {
    let stop: (() => void) | undefined;
    const cancel = whenIdle(() => (stop = startLiveTracker()), 1000);
    return () => {
      cancel();
      stop?.();
    };
  }, []);
  useT(); // keeps the page language (and every label) in step with the language setting
  const ready = useStore((s) => s.ready);
  const mainTab = useStore((s) => s.tabs.find((t) => t.id === s.activeTab));
  const location = mainTab?.location;
  const settingsOpen = useStore((s) => s.settingsOpen);
  const setupOpen = useStore((s) => s.setupOpen);
  const metricsOpen = useStore((s) => s.metricsOpen);
  const tasksOpen = useStore((s) => s.tasksOpen);
  const goToOpen = useStore((s) => s.goToOpen);
  const paletteOpen = useStore((s) => s.paletteOpen);
  const quickSearchOpen = useStore((s) => s.quickSearchOpen);
  const quickSearchScope = useStore((s) => s.quickSearchScope);
  const quickSearchMode = useStore((s) => s.quickSearchMode);
  const settings = useStore((s) => s.settings);
  const showDetails = useStore((s) => s.settings?.appearance.showDetailsPane);
  const terminalOpen = useTerminal((s) => s.open);
  const splitCount = useSplit((s) => (s.allowed ? splitLeaves(s.tree).length : 1));
  const info = useStore((s) => s.info);
  // The crash log's trail: clicks, keys, commands, and a one-line picture of the window.
  useEffect(() => {
    let stop: (() => void) | undefined;
    const cancel = whenIdle(() => {
    stop = installTrail(
      () => {
        const s = useStore.getState();
        const tab = s.tabs.find((t) => t.id === s.activeTab);
        const where = tab?.location ?? "";
        const kind = /^[a-z][a-z0-9+.-]+:\/\//i.test(where) ? where.split("://")[0] : where.startsWith("\\\\") ? "network share (UNC)" : "local";
        return [
          `window ${window.innerWidth}x${window.innerHeight} @${window.devicePixelRatio}x`,
          `tabs ${s.tabs.length}, active folder: ${where} (${kind})`,
          `selected items ${s.selection.length}`,
          `performance tier ${s.budget?.tier ?? "?"}`,
          `transfers running ${Object.keys(s.transfers).length}`,
          `second pane ${s.settings?.advanced["pane.second"] ? "on" : "off"}`,
        ].join("\n");
      },
      (kind, message) => void api.crashReport(kind, message).catch(() => {}),
      () => useStore.getState().settings?.advanced["crash.trail"] !== false,
    );
    }, 1000);
    return () => {
      cancel();
      stop?.();
    };
  }, []);
  // Selected text (Ctrl+A in the Details pane, say) goes away when you click anywhere that is not text you can select.
  useEffect(() => {
    const down = (e: PointerEvent) => {
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed) return;
      const el = e.target instanceof Element ? e.target : null;
      if (el && getComputedStyle(el).userSelect === "text") return;
      sel.removeAllRanges();
    };
    const esc = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      const a = document.activeElement;
      if (a instanceof HTMLInputElement || a instanceof HTMLTextAreaElement) return;
      window.getSelection()?.removeAllRanges();
    };
    window.addEventListener("pointerdown", down, true);
    window.addEventListener("keydown", esc);
    return () => {
      window.removeEventListener("pointerdown", down, true);
      window.removeEventListener("keydown", esc);
    };
  }, []);
  const [reviewBugName, setReviewBugName] = useState<string | null>(null);
  // Tell the person when the last run stopped unexpectedly, and where the report is.
  useEffect(() => {
    if (!ready) return;
    return whenIdle(() => void api.crashPrevious().then((name) => {
      if (!name) return;
      crumb("startup: the previous run ended unexpectedly");
      const { notify, showToast } = useStore.getState();
      notify("error", "The app closed unexpectedly last time", "A crash report was saved on this computer.", {
        important: true,
        seconds: 90,
        actions: [
          {
            label: "Send to developer…",
            run: () => setReviewBugName(name),
          },
          {
            label: "View crash log",
            run: () => {
              useStore.setState({ settingsSection: "Storage", crashView: name });
              useStore.getState().openSettings();
            },
          },
          {
            label: "Save crash log",
            run: () =>
              void api
                .crashLogRead(name)
                .then((text) => {
                  const res = saveTextFileToDevice(name, text);
                  if (res.handled) {
                    showToast(`Saved to ${res.path}`);
                    return null;
                  }
                  return api.crashLogSave(name).then((to) => to && showToast(`Saved to ${to}`));
                })
                .catch((e) => showToast(String(e))),
          },
        ],
      });
    }).catch(() => {}), 2000);
  }, [ready]);

  // "Start with the computer" is an operating-system setting: keep it in step with the choice made in Settings.
  const startWithComputer = useStore((s) => (s.unsaved ? null : s.settings?.advanced["tasks.startWithComputer"] === true));
  useEffect(() => {
    if (startWithComputer === null || !useStore.getState().ready) return;
    return whenIdle(() => void api.autostartGet().then((now) => (now === startWithComputer ? undefined : api.autostartSet(startWithComputer))).catch((e) => {
      if (startWithComputer) useStore.getState().showToast(String(e));
    }), 3000);
  }, [startWithComputer]);
  const os = useStore((s) => s.info?.os);
  const [fatal, setFatal] = useState<string | null>(null);
  const [filterAnchor, setFilterAnchor] = useState<DOMRect | null>(null);
  const [layout] = useLayout();
  const chrome = useChrome();
  const tabCount = useStore((s) => s.tabs.length);
  const mobile = useMobile();

  useAppearance();

  // Out of sight (minimized, covered, another desktop) for long enough: the heavy interface comes down and returns
  // when the window shows again. How long depends on the performance level, or the choice in Settings > Performance.
  const suspended = useSyncExternalStore(onSuspendChange, isSuspended);
  useEffect(
    () =>
      startUnloader({
        settings: () => useStore.getState().settings,
        mobile: () => isMobileOs(useStore.getState().info?.os),
        onBattery: () => {
          const st = useStore.getState();
          return Boolean(st.settings?.performance.reduceOnBattery && (st.budget?.tier === "saver" || (st.budget?.intensity ?? 50) <= 35));
        },
        before: () => {
          rememberScrolls();
          keepSelection(useStore.getState().selection);
        },
        after: () => {
          document.documentElement.removeAttribute("data-background");
          restoreScrolls();
        },
        onUnload: (plan) => {
          if (plan.dropPictures) {
            if (plan.keepPictures === 0) dropThumbCache();
            else trimThumbCache(plan.keepPictures);
          }
          if (plan.clearJsCaches === "all") {
            clearFolderFillCache();
            forgetSniffed();
            clearOpenerCache();
            clearSessionSizes();
            useStore.getState().trimMemory("all");
          } else if (plan.clearJsCaches === "trim") {
            trimFolderFillCache(250);
            trimSniffed(250);
            trimOpenerCache(100);
            trimSessionSizes(60);
            useStore.getState().trimMemory("trim");
          }
          void api.webviewMemoryHint(plan.lowMemoryTarget, plan.suspendWebview, plan.trimBackendRam).catch(() => {});
        },
        onRestore: () => {
          document.documentElement.removeAttribute("data-background");
          const low = (useStore.getState().budget?.intensity ?? 50) <= 20;
          void api.webviewMemoryHint(low, false, "none").catch(() => {});
        },
      }),
    [],
  );

  const budgetIntensity = useStore((s) => s.budget?.intensity ?? 50);
  useEffect(() => {
    document.documentElement.toggleAttribute("data-low-fx", budgetIntensity <= 20);
  }, [budgetIntensity]);

  // Entering or switching to an already-connected SSH folder opens the terminal routed there.
  useEffect(() => {
    if (!ready || !location || !isSshLoc(location)) return;
    let alive = true;
    void api
      .remoteIsConnected(location)
      .then((ok) => {
        if (alive && ok) return useTerminal.getState().openForSsh(location);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [ready, location]);

  // Tell the backend which folders are open, so it can watch them and refresh
  // the listing when another program changes one. The key is a string so the
  // effect only runs when the set of folders really changes.
  const inspectedFolder = useLive((s) => s.meta.inspectedFolder);
  const openFolders = useStore((s) => {
    if (!s.ready || !s.settings?.general.liveRefresh) return "";
    const dirs = s.tabs.map((t) => t.location).filter((l) => !isAppLocation(l) && !isRemote(l) && !isArchiveLoc(l));
    if (inspectedFolder && s.settings.appearance.showDetailsPane && adv<boolean>(s.settings, "live.enabled") && adv<boolean>(s.settings, "live.details")) {
      if (!isRemote(inspectedFolder) && !isArchiveLoc(inspectedFolder)) dirs.push(inspectedFolder);
    }
    return [...new Set(dirs)].sort().join("\n");
  });
  useEffect(() => {
    const timer = window.setTimeout(() => void api.watchDirs(openFolders ? openFolders.split("\n") : []).catch(() => {}), 150);
    return () => window.clearTimeout(timer);
  }, [openFolders]);

  useEffect(() => {
    const s = useStore.getState();
    s.init().catch((e) => setFatal(String(e)));
    const firstLink = whenIdle(() => useStore.getState().refreshLink(), 1500);
    // A cable plugged in or Wi-Fi taking over changes what thumbnails of network shares do in automatic mode.
    const onNetChange = () => {
      if (!document.hidden && !isSuspended() && !isTrayDormant()) useStore.getState().refreshLink();
    };
    window.addEventListener("online", onNetChange);
    window.addEventListener("offline", onNetChange);
    const navConn = (navigator as Navigator & { connection?: { addEventListener?: (type: string, fn: () => void) => void; removeEventListener?: (type: string, fn: () => void) => void } }).connection;
    navConn?.addEventListener?.("change", onNetChange);
    let linkTick = 0;
    const linkTimer = setInterval(() => {
      if (document.hidden || isSuspended() || isTrayDormant()) return;
      const intensity = useStore.getState().budget?.intensity ?? 50;
      if (intensity <= 20 && linkTick++ % 3 !== 0) return;
      useStore.getState().refreshLink();
    }, 30_000);
    const subscriptions = [
      on("transfer-progress", (p) => useStore.getState().onProgress(p)),
      on("delete-progress", (p) => useStore.getState().onDeleteProgress(p)),
      on("job-adopted", (ids) => adoptJobs(ids)),
      on("job-finished", onJobFinished),
      on("fs-changed", (dirs) => useStore.getState().bumpDirs(dirs, { refresh: true })),
      on("fs-activity", ({ dirs, files }) => noteFsActivity(dirs, files)),
      on("dir-updated", (l) => useStore.getState().applyDirUpdate(l)),
      on("index-status", (indexStatus) => useStore.setState({ indexStatus })),
      on("update-available", (u) =>
        useStore.getState().notify("info", "A new version is out", `${latestLabel(u.latest)} is ready to download`, {
          facts: [["Your build", u.sha?.slice(0, 7) ?? shortVersion(u.version)], ["New version", latestLabel(u.latest)], ["Where", "Settings > Updates"]],
        }),
      ),
      on("update-ready", () => void askToRestart()),
      on("update-failed", (i) => void tellUpdateFailed(i.failed?.note ?? "")),
      on("budget-changed", (budget) => {
        document.documentElement.toggleAttribute("data-background", !!budget.background);
        document.documentElement.toggleAttribute("data-low-fx", budget.intensity <= 20);
        useStore.setState({ budget });
      }),
      on("tray-dormant", (dormant) => {
        setTrayDormant(dormant);
      }),
      on("rendering-changed", (rendering) => {
        useStore.setState((s) => (s.info ? { info: { ...s.info, rendering } } : {}));
      }),
      on("drives-changed", (p) => useStore.getState().onDrivesChanged(p)),
      on("detached", ({ kind, open }) => {
        const s = useStore.getState();
        if (kind !== "settings" && kind !== "transfers") return;
        useStore.setState({ detached: { ...s.detached, [kind]: open } });
        // The main window notes what is detached, for "remember detached windows".
        if (!s.isSecondary) rememberDetached({ ...s.detached, [kind]: open });
      }),
      // Another app (or a second start of this one) asked for a folder.
      on("task-notice", (m) => useStore.getState().showToast(m)),
      on("launch", () => void api.takeLaunch().then((l) => useStore.getState().showLaunches(l)).catch(() => {})),
      on("reattach", ({ kind, payload }) => {
        if (kind === "terminal") {
          const sid = (payload as { sid?: string } | undefined)?.sid;
          if (sid) void useTerminal.getState().adopt(sid);
        } else if (kind === "settings") {
          const nav = (payload as { navigate?: string } | undefined)?.navigate;
          if (nav) {
            useStore.getState().navigate(nav);
            useStore.setState({ settingsOpen: false });
          } else {
            useStore.setState({ settingsOpen: true });
          }
        } else if (kind === "transfers") useStore.setState({ transfersOpen: true });
      }),
      on("open-setup", () => useStore.getState().openSetup()),
      // A tab was dragged here from another window: slot it in under the pointer.
      on("tab-drop", ({ location, x }) => {
        const slots = [...document.querySelectorAll<HTMLElement>(".tab-bar .tab[data-tab-id]")];
        const index = slots.filter((el) => {
          const b = el.getBoundingClientRect();
          return x > b.left + b.width / 2;
        }).length;
        useStore.setState({ incomingTab: null });
        useStore.getState().insertTabs([location], index);
      }),
      // Another window is dragging a tab over our tab strip: outline where it would land.
      on("tab-hover", ({ x, w }) => {
        if (x == null) {
          if (useStore.getState().incomingTab) useStore.setState({ incomingTab: null });
          return;
        }
        const slots = [...document.querySelectorAll<HTMLElement>(".tab-bar .tab[data-tab-id]")];
        const index = slots.filter((el) => {
          const b = el.getBoundingClientRect();
          return x > b.left + b.width / 2;
        }).length;
        const cur = useStore.getState().incomingTab;
        if (!cur || cur.index !== index || cur.w !== w) useStore.setState({ incomingTab: { index, w } });
      }),
      // This window was held over another one: say what tabs it has (it minimizes), so that one can offer to take them.
      on("merge-offer-request", ({ target }) => {
        const tabs = useStore.getState().tabs.map((t) => ({ id: t.id, location: t.location }));
        void handOver(target, tabs).catch((e) => useStore.getState().showToast(String(e)));
      }),
      // A window is held over this one, or was moved away.
      on("merge-hover", ({ on: over }) => useMerge.setState({ hover: over })),
      // Another window was dropped here: offer its tabs.
      on("merge-offer", (offer) => useMerge.setState({ offer, hover: false })),
      // The window that was dropped here was taken in: let go of what moved, and tidy up the emptied window.
      on("merge-release", ({ ids }) => {
        const left = useStore.getState().releaseTabs(ids);
        const win = getCurrentWindow();
        if (left > 0) void win.unminimize().catch(() => {});
        else if (adv<string>(useStore.getState().settings, "windows.afterMerge") === "close") void win.close();
      }),
      // Files dragged in from other programs.
      listenForExternalDrops(),
      // Settings changed in another window: follow it.
      on("settings-changed", (next) => {
        const cur = useStore.getState().settings;
        if (JSON.stringify(cur) !== JSON.stringify(next)) useStore.setState({ settings: next });
      }),
    ];
    return () => {
      firstLink();
      clearInterval(linkTimer);
      window.removeEventListener("online", onNetChange);
      window.removeEventListener("offline", onNetChange);
      navConn?.removeEventListener?.("change", onNetChange);
      subscriptions.forEach((p) => void p.then((off) => off()));
    };
  }, []);

  // Bring back panels that were detached last time, only if asked to.
  useEffect(() => {
    if (!ready) return;
    const s = useStore.getState();
    if (s.isSecondary || !adv<boolean>(s.settings, "windows.rememberDetached")) return;
    const was = recalledDetached();
    if (was.settings) void api.openSettingsWindow().catch(() => {});
    if (was.transfers) void api.openTransfersWindow().catch(() => {});
  }, [ready]);

  // Give memory back a couple of minutes after the window goes to the background.
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const away = () => {
      clearTimeout(timer);
      if (!adv<boolean>(useStore.getState().settings, "perf.compactWhenIdle")) return;
      timer = setTimeout(() => void api.compactMemory().catch(() => {}), 120_000);
    };
    const back = () => clearTimeout(timer);
    window.addEventListener("blur", away);
    window.addEventListener("focus", back);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("blur", away);
      window.removeEventListener("focus", back);
    };
  }, []);

  useEffect(() => {
    let pendingSeq: { combo: string; at: number } | null = null;
    const isBrowserAccelerator = (e: KeyboardEvent) => {
      if (/^F(?:[1-9]|1[0-2])$/.test(e.key)) return true;
      if (!(e.ctrlKey || e.metaKey) || e.altKey) return false;
      const k = e.key.toLowerCase();
      if (e.shiftKey) return k === "i" || k === "j" || k === "g" || k === "c" || k === "r";
      return k === "g" || k === "p" || k === "s" || k === "u" || k === "j" || k === "d" || k === "o" || k === "r" || k === "f";
    };
    const onCapture = (e: KeyboardEvent) => {
      if (isBrowserAccelerator(e)) e.preventDefault();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      const s = useStore.getState();
      if (s.dialog || document.querySelector('[role="dialog"]')) return;
      // While a shortcut is being recorded in Settings or the Command Palette, leave the keys alone.
      if ((e.target as HTMLElement | null)?.closest?.("[data-capture-key]")) return;
      const typing = !!(e.target as HTMLElement | null)?.closest?.("input, textarea, select, [contenteditable]");
      const combo = comboOf(e);
      if (pendingSeq && Date.now() - pendingSeq.at < 700 && combo) {
        const first = pendingSeq.combo;
        pendingSeq = null;
        const seqCmd = commandsForSequence(s.settings, first, combo)[0];
        if (seqCmd && (!typing || !!(e.ctrlKey || e.metaKey || e.altKey))) {
          if (dispatchCommandById(seqCmd, { typing, target: e.target as HTMLElement | null })) {
            e.preventDefault();
            return;
          }
        }
      }
      if (combo && hasSequencePrefix(s.settings, combo) && (!typing || !!(e.ctrlKey || e.metaKey || e.altKey))) {
        pendingSeq = { combo, at: Date.now() };
        e.preventDefault();
        return;
      }
      pendingSeq = null;
      // When split view uses per-pane navigation bars, the top Toolbar is unmounted; handle nav shortcuts here.
      const splitPerPane = splitLeaves(useSplit.getState().tree).length > 1 && useSplit.getState().allowed && adv<string>(s.settings, "split.navBarMode") === "perPane";
      const navCmd = splitPerPane ? commandsFor(s.settings, e).find((id) => commandById(id)?.scope === "nav") ?? null : null;
      if (navCmd && !(e.target as HTMLElement | null)?.closest?.(".term-body, .xterm")) {
        if (navCmd === "focusAddress" || navCmd === "focusAddressAlt" || navCmd === "focusAddressF4") {
          if (!(typing && e.key === "F4")) {
            e.preventDefault();
            if (!paneCommand(navCmd)) {
              if (document.querySelector('[data-pane-nav="0"]')) {
                window.dispatchEvent(new CustomEvent("fast:focus-pane-address", { detail: 0 }));
              } else {
                const el = document.querySelector<HTMLInputElement>('[data-pane-path="0"]');
                el?.focus();
                el?.select();
              }
            }
            return;
          }
        } else if (navCmd === "back" && !(typing && !e.altKey && !e.ctrlKey && !e.metaKey)) {
          e.preventDefault();
          if (!paneCommand("back")) s.back();
          return;
        } else if (navCmd === "forward" && !(typing && !e.altKey && !e.ctrlKey && !e.metaKey)) {
          e.preventDefault();
          if (!paneCommand("forward")) s.forward();
          return;
        } else if (navCmd === "goUp" && !(typing && !e.altKey && !e.ctrlKey && !e.metaKey)) {
          e.preventDefault();
          if (!paneCommand("goUp")) {
            const locNow = parseLocation(s.tabs.find((t) => t.id === s.activeTab)?.location ?? HOME);
            const up = locNow.kind === "folder" ? (parentPath(locNow.path) ?? THIS_PC) : null;
            if (up) s.navigate(up);
          }
          return;
        }
      }
      // Undo and Redo work wherever the focus is (a dialog that just closed leaves none), except while typing,
      // where the text box has its own undo. Their keys are the ones set in Settings > Advanced > Keyboard.
      const command = commandsFor(s.settings, e).find((id) => commandById(id)?.scope === "app") ?? null;
      if (!command) return;
      // In the built-in terminal these are the shell's own keys (Ctrl+R searches its history, Ctrl+Y pastes what was cut).
      if (["undo", "redo", "redoAlt", "refresh", "refreshAlt"].includes(command) && (e.target as HTMLElement | null)?.closest?.(".term-body, .xterm")) return;
      // With an extra pane of the split view in focus, the tab keys act on its tabs.
      // (Also while typing: with the cursor in a pane's address box, Ctrl+W used to close the main window's tab instead.)
      if (
        (!typing || ["closeTab", "newTab", "nextTab", "prevTab", "back", "forward", "goUp"].includes(command)) &&
        !(e.target as HTMLElement | null)?.closest?.(".term-body, .xterm") &&
        paneCommand(command)
      ) {
        e.preventDefault();
        return;
      }
      if (typing && ["zoomIn", "zoomInNum", "zoomOut", "zoomOutNum", "zoomReset"].includes(command)) return;
      if (runAppCommand(command, { typing: !!typing, target: e.target as HTMLElement | null })) e.preventDefault();
    };
    // The extra mouse buttons (the side ones that go back and forward). The page must never go "back" itself.
    const stopNative = (e: MouseEvent) => {
      if (e.button === 3 || e.button === 4) e.preventDefault();
    };
    const onMouse = (e: MouseEvent) => {
      if (e.button !== 3 && e.button !== 4) return;
      e.preventDefault();
      const s = useStore.getState();
      if (s.dialog || !mouseComboOf(e)) return;
      if ((e.target as HTMLElement | null)?.closest?.("[data-capture-key]")) return;
      const command = commandsFor(s.settings, e)[0];
      if (command && !paneCommand(command)) runAppCommand(command, { typing: false, target: e.target as HTMLElement | null });
    };
    // The webview's own right-click menu (Reload, Inspect…) is not part of the app.
    const onContext = (e: MouseEvent) => {
      const el = e.target as HTMLElement;
      if (!["INPUT", "TEXTAREA"].includes(el.tagName)) e.preventDefault();
    };
    const cursor = lastPointer;
    let barWheelCarry = 0;
    const onPointer = (e: PointerEvent) => {
      cursor.x = e.clientX;
      cursor.y = e.clientY;
    };
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey || e.defaultPrevented) return;
      const bar = barAtElement(e.target);
      if (!bar) return;
      e.preventDefault();
      const r = wheelSteps(barWheelCarry, e.deltaY);
      barWheelCarry = r.carry;
      if (r.steps) applyBarZoom(bar, r.steps);
    };
    window.addEventListener("keydown", onCapture, true);
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointermove", onPointer, { passive: true });
    window.addEventListener("pointerdown", onPointer, { passive: true });
    window.addEventListener("wheel", onWheel, { passive: false });
    window.addEventListener("contextmenu", onContext);
    window.addEventListener("mousedown", stopNative, true);
    window.addEventListener("mouseup", onMouse, true);
    window.addEventListener("auxclick", stopNative, true);
    return () => {
      window.removeEventListener("keydown", onCapture, true);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointermove", onPointer);
      window.removeEventListener("pointerdown", onPointer);
      window.removeEventListener("wheel", onWheel);
      window.removeEventListener("contextmenu", onContext);
      window.removeEventListener("mousedown", stopNative, true);
      window.removeEventListener("mouseup", onMouse, true);
      window.removeEventListener("auxclick", stopNative, true);
    };
  }, []);

  if (fatal) return <div className="empty-state" data-error>{fatal}</div>;
  if (!ready || !location) return <div className="app-loading" />;

  if ((window as unknown as { __VIEW__?: string }).__VIEW__ === "transfers") return <DetachedTransfers />;

  if ((window as unknown as { __VIEW__?: string }).__VIEW__ === "terminal") {
    const sid = (window as unknown as { __SID__?: string }).__SID__ ?? "";
    return <Part><DetachedTerminal sid={sid} /></Part>;
  }

  if ((window as unknown as { __VIEW__?: string }).__VIEW__ === "settings") return <Part><SettingsView detached /></Part>;
  if ((window as unknown as { __VIEW__?: string }).__VIEW__ === "metrics") return <Part><DetachedMetrics /></Part>;

  // Phones and tablets: the same pages and dialogs in a one-column touch layout.
  if (mobile)
    return (
      <MobileApp
        location={location}
        overlays={
          <>
            <PickBar />
            <Transfers />
            <Notices />
            {settings && (!settings.setupDone || setupOpen) && <Part><Setup /></Part>}
            {settingsOpen && <Part><SettingsView /></Part>}
            {metricsOpen && <Part><MetricsModal /></Part>}
            <PropertiesDialog />
            <PermissionsDialog />
            <OpenWithDialog />
            <LockDialog />
            <IconPickerDialog />
            <IconContextMenu />
            <ChooseDetails />
            <Part later><Viewer /></Part>
            <Part later><Tools /></Part>
            <Part later><TodoDialog /></Part>
            <Part later><ShareDialog /></Part>
            <Part later><BatchRename /></Part>
            <Part later><ConnectServer /></Part>
            <Part later><NetworkSignIn /></Part>
            <Part later><MacAccessPrompt /></Part>
            {goToOpen && <Part><GoToDialog onClose={() => useStore.getState().openGoTo(false)} /></Part>}
            {paletteOpen && (
              <Part>
                <CommandPalette
                  onClose={() => useStore.getState().openPalette(false)}
                  onDispatchKeyCommand={(id) => void dispatchCommandById(id, { typing: false, target: null })}
                />
              </Part>
            )}
            {quickSearchOpen && (
              <Part>
                <QuickSearchModal
                  initialScope={quickSearchScope}
                  initialMode={quickSearchMode}
                  onClose={() => useStore.getState().openQuickSearch(false)}
                />
              </Part>
            )}
            {reviewBugName && <BugReportModal name={reviewBugName} onClose={() => setReviewBugName(null)} />}
            <Dialog />
            <Toast />
          </>
        }
      />
    );

  const loc = parseLocation(location);
  const splitNavMode = adv<string>(settings, "split.navBarMode");
  const hideAddress = splitCount > 1 && splitNavMode === "perPane";
  const mainUp = loc.kind === "folder" ? (parentPath(loc.path) ?? THIS_PC) : null;
  const winChrome = isWindowsChrome(chrome);
  const hideSingleTab = !winChrome && chrome !== "simplified";
  // When split is active, slot 0 renders its own tab bar inside its split leaf (matching slots 1..7),
  // so the global top bar yields to CaptionStrip for window controls.
  const topFirst = panelsAt(layout, "top").filter(
    (id) => !(id === "tabs" && ((hideSingleTab && tabCount < 2) || splitCount > 1)) && !(id === "address" && hideAddress)
  )[0];
  const tabsOwnWindowButtons = topFirst === "tabs";
  // The Finder-like and GNOME-like windows put the window buttons in the header row.
  const headerOwnsControls = !winChrome && topFirst === "address" && !layout.address.collapsed;

  const renderLive = (id: PanelId, dock: string) => {
    const vertical = dock === "left" || dock === "right";
    switch (id) {
      case "tabs":
        if (splitCount > 1) return null;
        // Finder and GNOME Files show the tab strip only once there is more than one tab.
        if (hideSingleTab && tabCount < 2) return null;
        return <TabBar controls={tabsOwnWindowButtons && dock === "top"} vertical={vertical} />;
      case "address":
        if (hideAddress) return null;
        if (chrome === "macos" || chrome === "mac-glass" || chrome === "mac-classic")
          return <Toolbar parts={["nav", "title", "search"]} controls={headerOwnsControls} extra={<CommandBar onFilter={setFilterAnchor} only={["view", "sort", "share", "settings", "more"]} iconOnly />} />;
        if (chrome === "linux")
          return <Toolbar parts={["nav", "address", "search"]} controls={headerOwnsControls} extra={<CommandBar onFilter={setFilterAnchor} only={["view", "sort", "settings", "more"]} iconOnly />} />;
        if (chrome === "simplified")
          return <Toolbar parts={["nav", "address"]} controls={headerOwnsControls} showSettings />;
        return <Toolbar showSettings={layout.commands.dock === "hidden" || layout.commands.dock === "popout" || layout.commands.collapsed} />;
      case "commands":
        return <CommandBar vertical={vertical} onFilter={setFilterAnchor} />;
      case "sidebar":
        return <Sidebar horizontal={dock === "top" || dock === "bottom"} />;
      case "details":
        return showDetails && (loc.kind === "folder" || loc.kind === "search") ? <DetailsPane /> : null;
      case "terminal":
        return terminalOpen && !isMobileOs(info?.os) ? <Part><TerminalPanel dock={dock} /></Part> : null;
    }
  };

  // Keep lightweight window chrome (tabs, address bar, commands, sidebar) mounted while
  // suspended so restoring from background never drops dock compositor surfaces or layout panels.
  const render = suspended
    ? (id: PanelId, dock: string) =>
        id === "tabs" || id === "address" || id === "commands" || id === "sidebar" ? renderLive(id, dock) : null
    : renderLive;

  return (
    <div className="app" data-os={os} data-suspended={suspended || undefined}>
      {!(tabsOwnWindowButtons && layout.tabs.dock === "top" && !layout.tabs.collapsed) && !headerOwnsControls && <CaptionStrip />}
      <PickBar />
      <Shell
        render={render}
        content={
          suspended ? (
            <div className="content-inner" key="suspended" />
          ) : (
          <div className="content-inner">
            {loc.kind === "folder" && <ButtonBar />}
            <SplitArea
              folder={loc.kind === "folder" ? loc.path : plainFolder(location)}
              allowed={loc.kind !== "folder" || (!isRemote(loc.path) && !isArchiveLoc(loc.path))}
              mainTabs={splitCount > 1 ? <div className="pane-tabs split-main-tabs" data-pane-tabs={0}><TabBar controls={false} vertical={false} /></div> : null}
              mainNavBar={
                splitCount > 1 && splitNavMode === "perPane" ? (
                  <PaneNavBar
                    slot={0}
                    resetKey={mainTab?.id}
                    path={loc.kind === "folder" ? loc.path : location}
                    displayPath={loc.kind === "folder" ? archiveDisplay(loc.path) : tabTitle(location)}
                    canBack={!!mainTab && mainTab.historyIndex > 0}
                    canForward={!!mainTab && mainTab.historyIndex < mainTab.history.length - 1}
                    canUp={!!mainUp}
                    onBack={() => useStore.getState().back()}
                    onForward={() => useStore.getState().forward()}
                    onUp={() => mainUp && useStore.getState().navigate(mainUp)}
                    onNavigate={(p) => useStore.getState().navigate(p)}
                  />
                ) : null
              }
              main={
                <ViewErrorBoundary
                  resetKey={`${location}|${adv<boolean>(settings, "view.miller") ? "m" : "s"}`}
                  onReset={() =>
                    useStore.getState().updateSettings((s) => {
                      s.advanced = { ...(s.advanced ?? {}), ["view.miller"]: false };
                    })
                  }
                >
                  {loc.kind === "home" && <HomeView />}
                  {loc.kind === "thispc" && <DrivesView />}
                  {loc.kind === "trash" && <Part><TrashView /></Part>}
                  {loc.kind === "search" && <SearchView query={loc.query} scope={loc.scope} mode={loc.mode} />}
                  {loc.kind === "analyze" && <Part><AnalyzerView path={loc.path} /></Part>}
                  {loc.kind === "clear" && <Part><SmartClearView drive={loc.drive} /></Part>}
                  {loc.kind === "folder" && (adv<boolean>(settings, "view.miller") ? <MillerColumns path={loc.path} /> : <FileView path={loc.path} />)}
                </ViewErrorBoundary>
              }
            />
            {loc.kind === "folder" && <CommandLine />}
            {/* Finder shows the path of the folder along the bottom, under the item count. */}
            {(chrome === "macos" || chrome === "mac-glass") && loc.kind === "folder" && <Toolbar parts={["address"]} />}
          </div>
          )
        }
      />
      <Transfers />
      <Notices />
      {settings && (!settings.setupDone || setupOpen) && <Part><Setup /></Part>}
      {filterAnchor && <FilterPanel anchor={filterAnchor} onClose={() => setFilterAnchor(null)} />}
      {settingsOpen && <Part><SettingsView /></Part>}
      {metricsOpen && <Part><MetricsModal /></Part>}
      {tasksOpen && <Part><TasksView /></Part>}
      <PropertiesDialog />
      <PermissionsDialog />
      <OpenWithDialog />
      <LockDialog />
      {reviewBugName && <BugReportModal name={reviewBugName} onClose={() => setReviewBugName(null)} />}
      <IconPickerDialog />
      <IconContextMenu />
      <GlobalContextMenu />
      <ChooseDetails />
      <Part later><Viewer /></Part>
      <Part later><Tools /></Part>
      <Part later><TodoDialog /></Part>
      <Part later><ShareDialog /></Part>
      <Part later><BatchRename /></Part>
      <Part later><ConnectServer /></Part>
      <Part later><NetworkSignIn /></Part>
      <Part later><MacAccessPrompt /></Part>
      {goToOpen && <Part><GoToDialog onClose={() => useStore.getState().openGoTo(false)} /></Part>}
      {paletteOpen && (
        <Part>
          <CommandPalette
            onClose={() => useStore.getState().openPalette(false)}
            onDispatchKeyCommand={(id) => void dispatchCommandById(id, { typing: false, target: null })}
          />
        </Part>
      )}
      {quickSearchOpen && (
        <Part>
          <QuickSearchModal
            initialScope={quickSearchScope}
            initialMode={quickSearchMode}
            onClose={() => useStore.getState().openQuickSearch(false)}
          />
        </Part>
      )}
      <DragOverlay />
      <Tooltips />
      <Dialog />
      <Toast />
      <MergeOffer />
    </div>
  );
}

const DETACHED_KEY = "fast.detached";

function rememberDetached(flags: { settings: boolean; transfers: boolean }) {
  try {
    localStorage.setItem(DETACHED_KEY, JSON.stringify(flags));
  } catch {
    /* storage unavailable: the panels simply come back docked */
  }
}

function recalledDetached(): { settings: boolean; transfers: boolean } {
  try {
    return { settings: false, transfers: false, ...JSON.parse(localStorage.getItem(DETACHED_KEY) ?? "{}") };
  } catch {
    return { settings: false, transfers: false };
  }
}

let asking = false;
/** An update has been downloaded: restart now (the new version is installed and opens again) or wait. */
async function askToRestart() {
  if (asking) return;
  asking = true;
  try {
    const r = await ask({
      title: "The update is ready",
      message: "The new version has been downloaded. Restart FAST File Explorer to finish installing it. It reopens on its own, and transfers still running are stopped, so you may want to wait for them.",
      buttons: [
        { id: "restart", label: "Restart now", primary: true },
        { id: "later", label: "Later" },
      ],
    });
    if (r?.button === "restart") await api.updateInstall().catch((e) => useStore.getState().notify("error", "Could not install the update", String(e)));
    else useStore.getState().notify("info", "Update waiting", "Restart from Settings > Updates when you are ready");
  } finally {
    asking = false;
  }
}

const lastPointer = { x: -1, y: -1 };

function applyBarZoom(bar: ZoomableBar, steps: number) {
  const key = bar === "top" ? "ui.topBarScale" : "ui.leftBarScale";
  useStore.getState().updateSettings((s) => {
    const current = adv<number>(s, key);
    s.advanced = { ...s.advanced, [key]: stepBarScale(current, steps) };
  });
}

/** Do what a shortcut says, whether it came from a key or a mouse button. Says whether it was one of ours. */
function runAppCommand(command: string, ctx: { typing: boolean; target: HTMLElement | null }): boolean {
  const s = useStore.getState();
  const { typing, target } = ctx;
  const inTerminal = !!target?.closest?.(".term-body, .xterm");
  // In the built-in terminal these are the shell's own keys (Ctrl+R searches its history, Ctrl+Y pastes what was cut).
  if (["undo", "redo", "redoAlt", "refresh", "refreshAlt"].includes(command) && inTerminal) return false;
  const place = s.tabs.find((t) => t.id === s.activeTab)?.location ?? "";
  const i = s.tabs.findIndex((t) => t.id === s.activeTab);
  const n = s.tabs.length;
  const tabAt = (k: number) => s.tabs[Math.min(Math.max(k, 0), n - 1)];
  switch (command) {
    case "zoomIn":
    case "zoomInNum":
    case "zoomOut":
    case "zoomOutNum":
    case "zoomReset": {
      if (inTerminal) return false;
      const underCursor = lastPointer.x >= 0 && lastPointer.y >= 0 ? document.elementFromPoint(lastPointer.x, lastPointer.y) : target;
      const bar = barAtElement(underCursor);
      if (bar) {
        applyBarZoom(bar, command === "zoomReset" ? 0 : command.startsWith("zoomIn") ? 1 : -1);
        return true;
      }
      // Ctrl + and Ctrl - resize the folder view, as Ctrl + scroll does. (The built-in terminal sizes its own text.)
      if (isAppLocation(place) || !adv<boolean>(s.settings, "files.wheelZoom")) return false;
      s.zoomView(command === "zoomReset" ? 0 : command.startsWith("zoomIn") ? 1 : -1);
      return true;
    }
    case "back":
    case "backMouse": s.back(); return true;
    case "forward":
    case "forwardMouse": s.forward(); return true;
    case "goUp": {
      const here = parseLocation(place);
      if (here.kind !== "folder") return false;
      s.navigate(parentPath(place) ?? THIS_PC);
      return true;
    }
    case "undo": if (typing) return false; void undoLast(); return true;
    case "redo":
    case "redoAlt": if (typing) return false; void redoLast(); return true;
    case "refresh":
    case "refreshAlt": s.refreshTab(); return true;
    case "newTab": s.newTab(); return true;
    case "closeTab": s.closeTab(s.activeTab); return true;
    case "reopenTab": s.reopenTab(); return true;
    case "duplicateTab": s.duplicateTab(s.activeTab); return true;
    case "settings": s.openSettings(); return true;
    case "goTo": s.openGoTo(true); return true;
    case "commandPalette": s.openPalette(true); return true;
    case "nextTab": s.activate(s.tabs[(i + 1) % n].id); return true;
    case "prevTab": s.activate(s.tabs[(i + n - 1) % n].id); return true;
    case "tabLast": s.activate(tabAt(n - 1).id); return true;
    case "toggleSidebar": s.updateSettings((x) => void (x.appearance.sidebarCollapsed = !x.appearance.sidebarCollapsed)); return true;
    case "toggleDetails": s.updateSettings((x) => void (x.appearance.showDetailsPane = !x.appearance.showDetailsPane)); return true;
    case "toggleTypeFind": s.updateSettings((x) => void (x.advanced["files.typeFind"] = !adv<boolean>(x, "files.typeFind"))); s.showToast(adv<boolean>(useStore.getState().settings, "files.typeFind") ? "Type to find is on." : "Type to find is off."); return true;
    case "editLayout": useStore.setState({ layoutEdit: !s.layoutEdit }); return true;
    case "toggleTerminal": toggleTerminalPanel(); return true;
    case "searchInFiles": openTools("grep"); return true;
    case "focusCommandLine": {
      if (!adv<boolean>(s.settings!, "ui.commandLine")) s.updateSettings((x) => void (x.advanced["ui.commandLine"] = true));
      setTimeout(() => document.querySelector<HTMLInputElement>(".command-line-input")?.focus(), 50);
      return true;
    }
    case "thisPc": s.navigate(THIS_PC); return true;
    case "home": s.navigate(HOME); return true;
    case "toggleHidden": s.updateSettings((x) => void (x.general.showHidden = !x.general.showHidden)); return true;
    case "fullscreen": void toggleFullscreen(); return true;
    default: {
      const m = /^tab([1-8])$/.exec(command);
      if (m) {
        s.activate(tabAt(Number(m[1]) - 1).id);
        return true;
      }
      return false;
    }
  }
}

/** Dispatch any command id (including nav/list/pane actions from the Command Palette or multi-key sequences). */
function dispatchCommandById(command: string, ctx: { typing: boolean; target: HTMLElement | null }): boolean {
  if (paneCommand(command)) return true;
  if (runAppCommand(command, ctx)) return true;
  const s = useStore.getState();
  const place = s.tabs.find((t) => t.id === s.activeTab)?.location ?? "";
  const loc = parseLocation(place);
  const folder = loc.kind === "folder" ? loc.path : null;
  switch (command) {
    case "goUpList":
      if (!folder) return false;
      s.navigate(parentPath(folder) ?? THIS_PC);
      return true;
    case "focusAddress":
    case "focusAddressAlt":
    case "focusAddressF4":
      s.openGoTo(true);
      return true;
    case "focusSearch":
    case "searchGlobal": {
      const mode = command === "searchGlobal" ? "global" : "level";
      const scope = mode === "global" ? null : folder;
      if (adv<boolean>(s.settings, "search.centeredModal")) {
        s.openQuickSearch({ scope, mode });
        return true;
      }
      const box = document.querySelector<HTMLInputElement>(".search-box input");
      if (box) {
        box.focus();
        box.select();
        return true;
      }
      s.navigate(searchLocation("", scope, mode));
      return true;
    }
    case "selectAll": s.runCommand("selectAll"); return true;
    case "selectGroup": s.runCommand("selectGroup"); return true;
    case "deselectGroup": s.runCommand("deselectGroup"); return true;
    case "invertSelection":
    case "invertSelectionAlt": s.runCommand("invert"); return true;
    case "restoreSelection": s.runCommand("restoreSelection"); return true;
    case "open": s.runCommand("open"); return true;
    case "view":
    case "quickLook": s.runCommand("quickLook"); return true;
    case "rename": s.runCommand("rename"); return true;
    case "newFolder": s.runCommand("newFolder"); return true;
    case "newFile": s.runCommand("newFile"); return true;
    case "paste": s.runCommand("paste"); return true;
    case "copy":
    case "cut": {
      if (!s.selection.length) return false;
      s.setClipboard({ op: command === "cut" ? "move" : "copy", paths: s.selection });
      s.showToast(command === "cut" ? `Cut ${s.selection.length}` : `Copied ${s.selection.length}`);
      return true;
    }
    case "copyPath": {
      const targets = s.selection.length ? s.selection : folder ? [folder] : [];
      if (!targets.length) return false;
      void navigator.clipboard.writeText(targets.join("\n")).then(() => s.showToast("Path copied."));
      return true;
    }
    case "delete":
      if (!s.selection.length) return false;
      void deletePaths(s.selection);
      return true;
    case "properties": {
      const targets = s.selection.length ? s.selection : folder ? [folder] : [];
      if (!targets.length) return false;
      void showProperties(targets);
      return true;
    }
    default:
      return false;
  }
}

async function toggleFullscreen() {
  try {
    const w = getCurrentWindow();
    await w.setFullscreen(!(await w.isFullscreen()));
  } catch {
    /* no window to change (the browser preview, a phone) */
  }
}

class ViewErrorBoundary extends Component<{ children: ReactNode; resetKey: string; onReset?: () => void }, { error: Error | null }> {
  state: { error: Error | null } = { error: null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  componentDidUpdate(prevProps: { resetKey: string }) {
    if (this.state.error && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ error: null });
    }
  }
  render() {
    if (this.state.error) {
      return (
        <div className="empty-state" data-error>
          <strong>View failed to render</strong>
          <span>{this.state.error.message}</span>
          <button
            className="primary"
            onClick={() => {
              this.props.onReset?.();
              this.setState({ error: null });
            }}
          >
            Reload view
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

class RootErrorBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  state: { error: Error | null } = { error: null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  componentDidCatch(error: Error, info: { componentStack?: string | null }) {
    const msg = `${error.message}\n${error.stack ?? ""}\n${info.componentStack ?? ""}`.trim();
    void api.crashReport("Page error", msg).catch(() => {});
  }
  render() {
    if (this.state.error) {
      return (
        <div className="empty-state" data-error>
          <strong>FAST File Explorer ran into a display error</strong>
          <span>{this.state.error.message}</span>
          <button className="primary" onClick={() => window.location.reload()}>
            Reload window
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

export default function App() {
  return (
    <RootErrorBoundary>
      <Suspense fallback={null}>
        <AppInner />
      </Suspense>
    </RootErrorBoundary>
  );
}

/** The app came back as the same build after an update: say why, and offer to run the installer by hand. */
async function tellUpdateFailed(note: string) {
  const r = await ask({
    title: "The update did not install",
    message: `${note} It will not be downloaded again by itself.`,
    buttons: [
      { id: "manual", label: "Run the installer myself", primary: true },
      { id: "close", label: "Close" },
    ],
  });
  if (r?.button === "manual") await api.updateInstallManual().catch((e) => useStore.getState().notify("error", "Could not start the installer", String(e)));
}
