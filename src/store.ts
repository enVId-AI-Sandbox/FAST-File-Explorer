// Global UI state. Components subscribe to the slices they need, so a
// transfer progress tick does not re-render the file list.
import { isTooBig, stageRemote } from "./util/stageRemote";
import { isMobileOs, openOutside } from "./util/native";
import { clearInstantListingCache, evictInstantListing, evictInstantSubtrees, hydrateBootListing, patchInstantListing, putInstantListing, trimInstantListingCache } from "./util/instantListingCache";
import { forgetTabScrolls, shiftTabScrolls, truncateTabScrollsAfter } from "./util/scrollMemory";
import { clearSessionSizes } from "./util/sessionFolderSizes";
import { clearFolderFillCache } from "./util/folderFill";
import { forgetSniffed } from "./util/sniffCache";
import { create } from "zustand";
import { emit } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  api,
  on,
  onJobClaimed,
  ownsJob,
  type AppInfo,
  type Budget,
  type ConnectionState,
  type Conflict,
  type ConflictInfo,
  type DeleteProgress,
  type Device,
  type Drive,
  type IndexStatus,
  type Job,
  type JobFinished,
  type Launch,
  type Listing,
  type Pin,
  type Progress,
  type Recent,
  type SavedServer,
  type Session,
  type Settings,
  type Tab,
  type TabGroup,
  type TransferOp,
  type TransferSpec,
} from "./api";
import { METHOD_NAME, jobGroup, noteMethod } from "./util/methods";
import { thinSeries } from "./util/graphScale";
import { failedGroups } from "./util/retryFailed";
import { DEFAULT_SET, normalizeSet, setFromLegacyWidths, type ColumnSet } from "./util/columns";
import { isPerFolder, scopesSignature } from "./util/folderMemory";
import { columnsPerFolder, loadViews, saveViews, withView, withoutColumns, type FolderViews } from "./folderViews";
import { capPopupNotices, describeItems, itemFacts, noticeTimeoutMs, toastTimeoutMs, transferNotice, type Notice, type NoticeKind } from "./util/notices";
import { adv, frequentPolicy } from "./settings/advanced";
import type { IconTarget } from "./util/iconTarget";
import { metricOn } from "./settings/transferMetrics";
import { syncDetailsPane } from "./util/layout";
import { orderRenames, type RenameInput, type RenamePlan } from "./util/batchRename";
import { formatDate, formatDuration, formatSize, sizeDiffLabel, steadyFraction } from "./util/format";
import { flushBoot, readBoot, writeBoot, type Boot } from "./util/bootCache";
import { HOME, THIS_PC, trashLabel, splitArchive, baseName, dirKey, insideArchive, isInside, isAppLocation, isArchiveFile, isArchiveLoc, isRemote, isSshLoc, joinPath, parentPath, parseLocation } from "./util/path";
import { patchListingAdd, patchListingRemove, patchListingRename, patchListingRenames } from "./util/listingPatch";
import { classifyRemoteFile } from "./util/remoteFileKind";
import { moveGroupBlock } from "./util/tabs";
import { resetSize, zoomBy, type ZoomState } from "./util/viewZoom";
import { viewLevelOf } from "./util/viewLevel";
import { setAddressPrivacy, setDeviceNames } from "./util/path";
import { snapshotOf } from "./settings/presets";
import { isFiltering } from "./util/filter";
import {
  clearFolderSelections,
  getAllSelectedPaths,
  getFolderSelection,
  rememberFolderSelection,
  removeSelectedPaths,
  renameSelectedPath,
} from "./util/folderSelection";
import { looksLikeError } from "./util/errorText";
import { pausableTransfers } from "./util/bulkJobs";
import {
  attributeDeviceError,
  didPathReconnect,
  disconnectedDeviceForPath,
  looksLikeDisconnectErrorText,
  markPathLive,
  rememberDevicesAndDrives,
  type DeviceSnapshot,
} from "./util/deviceConnection";
import { navigatorConnectionHints } from "./util/network";

let lastSentNetworkHintKey: string | undefined;

/** The columns shown by default: what was chosen last, or the widths saved before columns could be chosen. */
function loadColumnSet(): ColumnSet {
  try {
    const raw = localStorage.getItem("fast.columnSet");
    if (raw) return normalizeSet(JSON.parse(raw));
    const old = localStorage.getItem("fast.columns");
    if (old) return setFromLegacyWidths(JSON.parse(old));
  } catch {
    /* fall through to the defaults */
  }
  return DEFAULT_SET;
}
function saveColumnSet(set: ColumnSet) {
  try {
    localStorage.setItem("fast.columnSet", JSON.stringify(set));
  } catch {
    /* kept until the app closes */
  }
}

const uid = () => Math.random().toString(36).slice(2, 10);

export const GROUP_COLORS = ["#4cc2ff", "#6ccb5f", "#ffb347", "#ff7b72", "#c38fff", "#f778ba", "#3ec7b0", "#9aa0a6"];

/** A column's id (see util/columns.ts): the folder can be ordered by any column it shows. */
export type SortKey = string;

/** Narrowing applied to the folder being viewed (reset when you leave it). */
export interface FilterState {
  /** Case-insensitive text the name must contain. */
  text: string;
  /** Categories to keep (from kindOf, plus "folder"); empty keeps all. */
  kinds: string[];
  /** Extensions to keep (lowercase, no dot); empty keeps all. */
  extensions: string[];
  /** "any", "today", "week", "month", "year" or "older". */
  modified: string;
  /** "any", "empty", "small" (<1 MB), "medium" (<100 MB) or "large". */
  size: string;
  /** Look in subfolders too (switches to a search of this folder). */
  subfolders: boolean;
  // The same questions the other way round: what must NOT match.
  /** Case-insensitive text the name must not contain. */
  notText: string;
  /** Categories to leave out. */
  notKinds: string[];
  /** Extensions to leave out. */
  notExtensions: string[];
  /** Leave out files modified in this range ("any" leaves out nothing). */
  notModified: string;
  /** Leave out files of this size class ("any" leaves out nothing). */
  notSize: string;
  /** Keep only items whose value in a column is one of these (from the column's own filter). */
  cols: Record<string, string[]>;
}

export const NO_FILTER: FilterState = {
  text: "", kinds: [], extensions: [], modified: "any", size: "any", subfolders: false,
  notText: "", notKinds: [], notExtensions: [], notModified: "any", notSize: "any", cols: {},
};

/** One speed sample for the transfer graphs. */
export interface Sample {
  /** Seconds since the job began. */
  t: number;
  filesPerSec: number;
  bytesPerSec: number;
}

/** Something Undo can reverse. */
export type UndoAction =
  | { kind: "rename"; from: string; to: string }
  /** Several items renamed at once, by full path before and after. */
  | { kind: "renameMany"; pairs: { from: string; to: string }[] }
  | { kind: "create"; path: string }
  | { kind: "move"; pairs: { from: string; to: string }[] }
  | { kind: "copy"; created: string[] }
  /** Items moved to the Trash, by the path they had. */
  | { kind: "trash"; paths: string[] };

export interface Clipboard {
  paths: string[];
  op: TransferOp;
}

export interface DialogRequest {
  title: string;
  message?: string;
  /** Present for text prompts. */
  input?: string;
  /** What the text box is for (shown above it), when it is not obvious from the message. */
  inputLabel?: string;
  /** A second box under the text box for a password (what is typed is hidden). */
  secret?: { label: string };
  /** An extra drop-down under the text box. */
  select?: { label: string; options: { value: string; label: string }[] };
  buttons: { id: string; label: string; primary?: boolean; danger?: boolean }[];
  /** Two files shown side by side with a picture of each (the "already exists" question). */
  compare?: { name: string; here: { path: string; size: number; modified: number | null }; incoming: { path: string; size: number; modified: number | null } };
  resolve: (result: { button: string; input: string; selected: string; secret: string } | null) => void;
}

/** Asks for the Connect to server dialog, optionally with fields filled in. */
/** A request to choose a local file, answered with its path or null when cancelled. */
export interface PickRequest {
  title: string;
  /** A file (default) or a folder. */
  kind?: "file" | "folder";
  done: (path: string | null) => void;
}

export interface ConnectRequest {
  /** A server address to log in to (the saved login was lost, say). */
  url?: string;
  /** Fields from a saved server. */
  saved?: SavedServer;
  /** Something to tell the person first. */
  message?: string;
}

interface State {
  ready: boolean;
  info: AppInfo | null;
  settings: Settings | null;
  budget: Budget | null;
  indexStatus: IndexStatus | null;
  tabs: Tab[];
  groups: TabGroup[];
  activeTab: string;
  pins: Pin[];
  recent: Recent[];
  /** Earlier searches, newest first. */
  searches: string[];
  drives: Drive[];
  /** Phones, cameras and other devices that are not drives. */
  devices: Device[];
  /** Wired, wireless or unknown: decides thumbnails on network shares in automatic mode. */
  link: "wired" | "wireless" | "unknown";
  /** Full transport telemetry including metered Wi-Fi and mobile hotspot flags. */
  connectionState: ConnectionState | null;
  drivesFresh: boolean;
  /** When `refreshDrives` was last triggered, used for spin / sweep feedback even when fast. */
  drivesRefreshedAt: number;
  /** True after the initial drive / device listings have arrived from the backend. */
  drivesLoaded: boolean;
  devicesLoaded: boolean;
  transfers: Record<number, Progress>;
  /** What each transfer was asked to do, kept for "retry as administrator". */
  specs: Record<number, TransferSpec>;
  clipboard: Clipboard | null;
  /** Bumped per folder path whenever its contents change on disk. */
  dirVersion: Record<string, number>;
  /** Bumped alongside `dirVersion` when an explicit cache-bypassing refresh is requested. */
  dirForceVersion: Record<string, number>;
  /** Silent in-place directory updates pushed from background revalidation or watcher. */
  dirPatch: Record<string, { listing: Listing; seq: number }>;
  /** The folder being read right now, while some of its items are not in yet. */
  loadingDir: import("./util/progressive").LoadProgress | null;
  /** Pastes waiting for a delete they would collide with. */
  queuedJobs: Record<number, { title: string; detail: string }>;
  /** Jobs asked for whose own card is not there yet: shown at once, gone when it appears. */
  startingJobs: Record<number, { title: string }>;
  unqueue: (id: number) => void;
  /** Paths selected in the active tab (drives the details pane). */
  selection: string[];
  deletes: Record<number, DeleteProgress>;
  /** Speed history per transfer id, for the graphs. */
  series: Record<number, Sample[]>;
  /** The method the latest job of each kind used (by the kind's name), for Settings > Advanced > Transfers. */
  lastMethods: Record<string, { method: string; what: string }>;
  /** Highest progress shown so far per job, so a bar never goes backwards. */
  shown: Record<number, number>;
  /** The transfers window is expanded (otherwise just the small cards). */
  transfersOpen: boolean;
  /** The running jobs are tucked away into the round notification button (until a new one starts). */
  transfersHidden: boolean;
  /** Jobs that ended cleanly, kept in memory (not saved) until the app is closed, so the graphs and details can be looked at again. */
  finished: Record<string, FinishedJob>;
  /** The list of finished jobs is open. */
  finishedOpen: boolean;
  /** Which finished job it opens on ("transfer-12"), when opened from a notification. */
  finishedPick: string | null;
  /** Open the finished list on this job. */
  showFinished: (key: string) => void;
  /** Which panels are open as their own windows right now. */
  detached: { settings: boolean; transfers: boolean };
  /** Where the in-window Settings panel sits (an offset from the center) so it comes back where it was left. */
  settingsPos: { x: number; y: number };
  /** True in a window made by dragging a tab out of the main one. */
  isSecondary: boolean;
  /** Open Settings: in its own window if it is detached, otherwise in this one. */
  openSettings: () => void;
  setupOpen: boolean;
  openSetup: () => void;
  closeSetup: () => void;
  metricsOpen: boolean;
  openMetrics: () => void;
  closeMetrics: () => void;
  /** Put tabs back into this window, at the place they were taken from. */
  insertTabs: (locations: string[], index?: number) => void;
  sort: { key: SortKey; asc: boolean };
  filter: FilterState;
  /** The columns shown where a folder has none of its own. */
  columnSet: ColumnSet;
  /** Sort order, filter and columns remembered for each folder. */
  folderViews: FolderViews;
  chooseDetailsOpen: boolean;
  /** The file viewer (F3, or the space bar for a quick look), while it is open. */
  viewer: { path: string; quick: boolean; siblings: string[]; serial: number } | null;
  /** The file tools window (compare, duplicates, split…), while open. */
  tools: { tab: import("./components/toolsOpen").ToolTab; folder: string; paths: string[]; serial: number } | null;
  /** The folder whose to-do list is open. */
  todoFor: string | null;
  openViewer: (path: string, opts?: { quick?: boolean; siblings?: string[] }) => void;
  /** A view picked for the open folder only (when views are not shared between folders). */
  folderView: number | null;
  /** Desktop, Documents, Downloads… for "Send to". */
  places: { label: string; path: string }[];
  /** Folders opened most often, for the sidebar. */
  frequent: string[];
  /** Paths shown in the app's own Properties window. */
  properties: string[] | null;
  /** Path shown in the light Permissions dialog. */
  permissionsFor: string | null;
  /** The Rename dialog for several items: the folder, what is selected and what else is in it. */
  batchRename: { dir: string; items: RenameInput[]; siblings: string[] } | null;
  /** Server addresses kept in the sidebar (no passwords). */
  servers: SavedServer[];
  /** The "Connect to server" dialog, with what to fill in. */
  connect: ConnectRequest | null;
  /** The "Sign in again" window for network drives: which drives start ticked. */
  signIn: { preselect: string[] } | null;
  openSignIn: (preselect?: string[]) => void;
  /** While set, the window is choosing a file for a form (see util/pickFile.ts): opening a file picks it. */
  picker: PickRequest | null;
  openConnect: (request?: ConnectRequest) => void;
  closeConnect: () => void;
  setServers: (servers: SavedServer[]) => void;
  /** Files the "Share a download link" dialog is open for. */
  shareFor: string[] | null;
  undo: UndoAction[];
  /** What Undo took back, for Redo. Any new action empties it. */
  redo: UndoAction[];
  /** Kinds and extensions in the folder being viewed, for the filter menu. */
  facets: { kinds: [string, number][]; extensions: [string, number][] };
  /** A path to select once the listing has loaded (after New folder, say). */
  pendingSelect: string | null;
  /** More items to highlight together with `pendingSelect`. */
  pendingSelectMore: string[];
  /** Show folders another app (or the command line) asked for, highlighting items in them. */
  showLaunches: (launches: Launch[]) => void;
  /** The window layout is being edited on screen. */
  layoutEdit: boolean;
  /** The popped-out panel that is open, if any. */
  popout: import("./util/layout").PanelId | null;
  /** A command for the folder view to carry out (select all, rename…). */
  command: { name: FolderCommand; tick: number } | null;
  runCommand: (name: FolderCommand) => void;
  /** A file shown in the app's own viewer (phones without an "open with" sheet), or null. */
  viewing: string | null;
  /** Phone layout: the open folder is in "select" mode (ticks on every item, actions along the bottom). */
  selecting: boolean;
  goToOpen: boolean;
  paletteOpen: boolean;
  quickSearchOpen: boolean;
  quickSearchScope: string | null;
  quickSearchMode: import("./util/path").SearchMode | null;
  openGoTo: (open?: boolean) => void;
  openPalette: (open?: boolean) => void;
  openQuickSearch: (opts?: { scope?: string | null; mode?: import("./util/path").SearchMode | null } | false) => void;
  settingsOpen: boolean;
  /** The Tasks window (the button next to Share), and a task it should open already filled in. */
  tasksOpen: boolean;
  tasksPrefill: import("./tasks/model").Task | null;
  /** Search text Settings should open with. */
  settingsQuery: string;
  openTasks: (prefill?: import("./tasks/model").Task | null) => void;
  dialog: DialogRequest | null;
  toast: string | null;
  notices: Notice[];
  noticesOpen: boolean;
  unreadNotices: number;

  init: () => Promise<void>;
  /** Draw the last window from the saved copy at once; false when there is none to use. */
  bootFromCache: () => boolean;
  navigate: (location: string, opts?: { tabId?: string; replace?: boolean }) => void;
  back: () => void;
  /** Leave a search and show the folder it was started from again (a search of everywhere goes back to where it began). */
  closeSearch: () => void;
  forward: () => void;
  newTab: (location?: string, opts?: { background?: boolean; groupId?: string | null; history?: string[]; historyIndex?: number }) => void;
  closeTab: (id: string) => void;
  /** Tabs closed in this window, newest last, with where each one was. */
  closedTabs: { tab: Tab; index: number }[];
  /** Bring back the tab closed last (Ctrl+Shift+T), with its history. */
  reopenTab: () => void;
  moveTab: (id: string, index: number, groupId?: string | null) => void;
  moveGroup: (groupId: string, index: number) => void;
  /** Move a tab into its own new window (at a screen position). */
  detachTab: (id: string, x?: number, y?: number) => Promise<void>;
  closeOthers: (id: string) => void;
  /** Let go of tabs that another window took (not remembered as closed). Returns how many tabs are left that were not taken. */
  releaseTabs: (ids: string[]) => number;
  duplicateTab: (id: string) => void;
  activate: (id: string) => void;
  groupTab: (tabId: string, groupId: string | null) => void;
  newGroupFromTab: (tabId: string) => string | null;
  updateGroup: (id: string, patch: Partial<TabGroup>) => void;
  toggleGroupCollapsed: (id: string) => void;
  newTabInGroup: (groupId: string) => void;
  ungroupAll: (id: string) => void;
  closeGroup: (id: string) => void;
  updateSettings: (mutate: (s: Settings) => void) => void;
  /** With "Save changes automatically" off: changes are applied here but not yet saved. */
  /** How far the next search reaches, once the person chose (shortcut or the search box); null = the setting decides. */
  searchMode: import("./util/path").SearchMode | null;
  setSearchMode: (m: import("./util/path").SearchMode | null) => void;
  unsaved: boolean;
  savedSettings: Settings | null;
  saveSettings: () => void;
  discardSettings: () => void;
  /** How many steps Undo and Redo have while Settings is open (the history ends when it is closed). */
  settingsUndoDepth: number;
  settingsRedoDepth: number;
  beginSettingsSession: () => void;
  /** Settings was closed: the changes are final. With "Save changes automatically" they are written now. */
  endSettingsSession: () => void;
  undoSettings: () => void;
  redoSettings: () => void;
  /** Back to what the settings were when they were opened. */
  undoAllSettings: () => void;
  togglePin: (path: string, isFile?: boolean) => void;
  /** Pin at a position (moving it if already pinned). */
  pinAt: (path: string, index: number, isFile?: boolean) => void;
  /** Move a pin to a new position (counted before the move). */
  movePin: (from: number, to: number) => void;
  addRecent: (path: string, isDir: boolean) => void;
  removeRecent: (path: string) => void;
  /** Take a folder out of Frequently used (opening it again brings it back). */
  forgetFrequent: (path: string) => void;
  /** The "Open with" chooser: the file, and why it is being asked (empty when the person asked for it). */
  openWith: { path: string; reason: string } | null;
  /** The folder or drive the "Lock with passcode" dialog is open for. */
  lockDialog: string | null;
  /** The "Change icon" dialog: what is being changed, and the other places the same choice could apply to. */
  iconPicker: IconTarget | null;
  openIconPicker: (t: IconTarget) => void;
  /** A tab another window is dragging over this one: the slot it would take. */
  incomingTab: { index: number; w: number } | null;
  openLockDialog: (path: string) => void;
  showPermissions: (path: string) => void;
  chooseApp: (path: string, reason?: string) => void;
  closeChooser: () => void;
  clearRecent: () => void;
  addSearch: (text: string) => void;
  removeSearch: (text: string) => void;
  clearSearches: () => void;
  refreshDrives: () => void;
  refreshLink: () => void;
  onDrivesChanged: (p: { drives: Drive[]; devices: Device[]; added: string[]; removed: string[] }) => void;
  setClipboard: (c: Clipboard | null) => void;
  /** Paste what is on the clipboard (from this app or any other) into a folder. */
  pasteInto: (dest: string) => Promise<void>;
  setSelection: (paths: string[]) => void;
  clearAllSelection: () => void;
  pruneSelection: (paths: string[]) => void;
  bumpDirs: (dirs: string[], opts?: { refresh?: boolean }) => void;
  applyDirUpdate: (listing: Listing) => void;
  /** Reload what the active tab shows, and make that visible (bar across the list, the button turns). */
  refreshTab: () => void;
  /** When the person last asked for a refresh. */
  refreshedAt: number;
  onProgress: (p: Progress) => void;
  onDeleteProgress: (p: DeleteProgress) => void;
  /** Cancel requested, by job id and when (so a stuck cancel can offer "Force stop"). */
  cancelling: Record<number, number>;
  requestCancel: (kind: "transfer" | "delete", id: number) => void;
  /** Abandon a job right now, without waiting for it to respond. */
  forceStop: (kind: "transfer" | "delete", id: number, quiet?: boolean) => void;
  /** Let go of every running job and drop every paste waiting in line (except the one job `keep` names, "transfer-12" / "delete-12"). Returns how many were stopped. */
  stopAllJobs: (keep?: string) => number;
  /** Pause every running copy and move (true), or resume every paused one (false). Returns how many were asked. */
  pauseAllJobs: (pause: boolean) => number;
  dismissTransfer: (id: number) => void;
  dismissDelete: (id: number) => void;
  /** A job that ended cleanly: its card goes away at once and its final state is kept until the app closes. */
  finishJob: (kind: "transfer" | "delete", p: Progress | DeleteProgress) => void;
  /** Forget one finished job (its key is "transfer-12" / "delete-12"), or all of them. */
  forgetFinished: (key?: string) => void;
  setSort: (sort: { key: SortKey; asc: boolean }) => void;
  /** Change the columns: for the open folder (or every folder when views are not kept per folder), or for all folders. */
  setColumns: (set: ColumnSet, scope: "here" | "all") => void;
  setFilter: (patch: Partial<FilterState> | null) => void;
  setViewLevel: (level: number) => void;
  /** Zoom the folder view: bigger or smaller rows first, then on to the next kind of view. 0 puts the view in use back to its usual size. */
  zoomView: (steps: number) => void;
  refreshFrequent: () => void;
  pushUndo: (a: UndoAction) => void;
  startTransfer: (sources: string[], destDir: string, op: TransferOp) => Promise<boolean>;
  showToast: (message: string) => void;
  /** Open Settings at the activity log (what an error message links to). */
  openActivityLog: () => void;
  notify: (kind: NoticeKind, title: string, detail?: string, more?: { facts?: [string, string][]; names?: string[]; actions?: { label: string; run: () => void }[]; seconds?: number; important?: boolean }) => void;
  /** Where Settings should open (a section name), and which crash log Storage should show, when opened from a notice. */
  settingsSection: string;
  crashView: string | null;
  dismissNotice: (id: number, forget?: boolean) => void;
  clearNotices: () => void;
  /** Release non-essential in-memory frontend state when minimizing/backgrounding. */
  trimMemory: (mode: "trim" | "all") => void;
}

/** Set while a tab leaves for another window: that is a move, not a close. */
let skipRemembering = false;

/** Keep a closed tab so Ctrl+Shift+T can bring it back. */
function rememberClosed(tab: Tab, index: number) {
  if (skipRemembering) return;
  const keep = adv<number>(useStore.getState().settings, "tabs.reopenKeep");
  if (keep <= 0) return;
  // A tab still on a start page with no history says nothing worth bringing back.
  if (tab.history.length === 1 && isAppLocation(tab.location) && tab.location === HOME) return;
  const next = [...useStore.getState().closedTabs, { tab, index }];
  if (next.length > keep) {
    for (const evicted of next.slice(0, next.length - keep)) {
      forgetTabScrolls(evicted.tab.id);
    }
  }
  useStore.setState({ closedTabs: next.slice(-keep) });
}

function makeTab(location: string, groupId: string | null = null): Tab {
  return { id: uid(), location, groupId, history: [location], historyIndex: 0 };
}

let saveTimer: ReturnType<typeof setTimeout> | undefined;
let nextNoticeId = 1;
/** Deletes that went to the Trash, by job id, so a finished one can be undone. */
const trashedBy = new Map<number, string[]>();
/** Where each running delete is taking items from, to reload those folders when it ends. */
const deletedFrom = new Map<number, string[]>();
/** A job as it stood when it ended. */
export type FinishedJob = ({ kind: "transfer"; p: Progress } | { kind: "delete"; p: DeleteProgress }) & { at: number };

/** How many finished jobs are kept for looking at again. */
export const FINISHED_KEPT = 30;

/** What a running delete or copy is about to take away or put down, for ordering later jobs after it. */
interface Footprint {
  removes: string[];
  writes?: { dir: string; names: string[] };
  /** The order jobs were asked for in: a job waits only for those asked for before it. */
  seq?: number;
}
/** Running jobs by key: "d" + id for deletes, "t" + id for copies and moves. */
const inFlight = new Map<string, Footprint>();
/** Jobs waiting for others to end: each wakes when none of the jobs it waits for is left. */
const waiters: { ids: Set<string>; queue: number; wake: () => void }[] = [];
let queueSeq = 0;

/** Take the "Starting…" line away once the job's own card is there (or after a moment, whatever happens). */
function stopStarting(startId: number, jobId?: number) {
  let tries = 0;
  const check = () => {
    const st = useStore.getState();
    if (!st.startingJobs[startId]) return;
    if ((jobId !== undefined && (st.transfers[jobId] || st.deletes[jobId])) || jobId === undefined || ++tries > 40) {
      const next = { ...st.startingJobs };
      delete next[startId];
      useStore.setState({ startingJobs: next });
    } else setTimeout(check, 25);
  };
  check();
}
/** What each waiting paste is, to turn away an identical one. */
const queuedSignatures = new Map<number, string>();
/** A job that has been asked for but has no id yet (waiting for a question, an access check or its turn). */
let pendingSeq = 0;
function hold(fp: Footprint): string {
  const key = `p${++pendingSeq}`;
  inFlight.set(key, { ...fp, seq: pendingSeq });
  return key;
}
const seqOf = (key: string) => inFlight.get(key)?.seq;
function release(key: string) {
  inFlight.delete(key);
  wake();
}
const ended = (key: string): boolean => {
  if (key[0] === "p") return false; // lives until released
  const st = useStore.getState();
  const p = key[0] === "d" ? st.deletes[Number(key.slice(1))] : st.transfers[Number(key.slice(1))];
  return !!p && (p.phase === "done" || p.phase === "cancelled" || p.phase === "failed");
};
function wake() {
  for (const k of [...inFlight.keys()]) if (ended(k)) inFlight.delete(k);
  const open = new Set(Object.keys(useStore.getState().queuedJobs).map(Number));
  for (let i = waiters.length - 1; i >= 0; i--) {
    const w = waiters[i];
    for (const id of [...w.ids]) if (!inFlight.has(id)) w.ids.delete(id);
    if (w.ids.size === 0 || !open.has(w.queue)) {
      waiters.splice(i, 1);
      w.wake();
    }
  }
}
const fold = (x: string) => (/^[A-Za-z]:|^\\\\/.test(x) ? x.toLowerCase() : x).replace(/[\\/]+$/, "");
/** Running jobs that a copy or move of `sources` into `dest` would run into, in the order they began. */
function jobsInTheWay(sources: string[], dest: string): string[] {
  const d = fold(dest);
  const names = new Set(sources.map((s) => baseName(s).toLowerCase()));
  const out: string[] = [];
  for (const [key, fp] of inFlight) {
    const removed = fp.removes.some((raw) => {
      const p = fold(raw);
      if (isInside(d, p)) return true; // the destination is being removed, or is inside what is
      const up = parentPath(p);
      if (up !== null && fold(up) === d && names.has(baseName(p).toLowerCase())) return true; // would land where it was
      return sources.some((s) => isInside(fold(s), p) || isInside(p, fold(s))); // copying from what is being removed
    });
    // Another copy putting the same names in the same folder, or making the folder this goes into.
    const written =
      !!fp.writes &&
      ((fold(fp.writes.dir) === d && fp.writes.names.some((n) => names.has(n.toLowerCase()))) ||
        fp.writes.names.some((n) => isInside(d, fold(`${fp.writes!.dir}${fp.writes!.dir.includes("\\") ? "\\" : "/"}${n}`))));
    if (removed || written) out.push(key);
  }
  return out;
}
/** Jobs let go with "Force stop": whatever they report later is ignored. */
const forcedJobs = new Set<number>();

/** A short, quiet tone. Silently does nothing where audio is unavailable. */
function beep() {
  try {
    const ctx = new AudioContext();
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.frequency.value = 660;
    gain.gain.value = 0.04;
    osc.connect(gain).connect(ctx.destination);
    osc.start();
    osc.stop(ctx.currentTime + 0.08);
    osc.onended = () => void ctx.close();
  } catch {
    /* no audio */
  }
}

let toastTimer: ReturnType<typeof setTimeout> | undefined;
const noticeTimers = new Map<number, ReturnType<typeof setTimeout>>();

// ---- Settings: changes apply and save as they are made, and can be undone until Settings is closed ----

const history = { active: false, undo: [] as Settings[], redo: [] as Settings[], lastAt: 0, opened: null as Settings | null };
/** Changes made within this many milliseconds of each other (typing a number, dragging a slider) are one step. */
const STEP_GAP_MS = 800;

function publishDepths() {
  useStore.setState({ settingsUndoDepth: history.undo.length, settingsRedoDepth: history.redo.length });
}

/** Remember what the settings were before a change, so Undo can bring it back. */
function recordSettingsStep(before: Settings, after: Settings) {
  if (!history.active || JSON.stringify(before) === JSON.stringify(after)) return;
  const now = Date.now();
  if (!(history.undo.length && now - history.lastAt < STEP_GAP_MS)) {
    history.undo.push(before);
    if (history.undo.length > 100) history.undo.shift();
  }
  history.lastAt = now;
  history.redo = [];
  publishDepths();
}

function stepSettings(dir: "undo" | "redo") {
  const cur = useStore.getState().settings;
  const from = dir === "undo" ? history.undo : history.redo;
  const to = dir === "undo" ? history.redo : history.undo;
  const target = from.pop();
  if (!cur || !target) return;
  to.push(cur);
  history.lastAt = 0;
  commitSettings(cur, target);
  publishDepths();
}

/** Put new settings in place (shown at once) and write them, unless the person turned automatic saving off. */
function commitSettings(current: Settings, next: Settings) {
  const set = useStore.setState;
  const get = useStore.getState;
  syncDetailsPane(current, next);
  // While a profile of your own is active, what you change is saved into it.
  const active = next.profiles?.find((p) => p.id === next.activeProfile && !p.builtIn);
  if (active && JSON.stringify(current.profiles) === JSON.stringify(next.profiles) && current.activeProfile === next.activeProfile) {
    active.snapshot = snapshotOf(next);
  }
  set({ settings: next });
  // Changes show at once either way. They are written to disk right away unless the person
  // turned "Save changes automatically" off; the Save button then writes them.
  const auto = adv<boolean>(next, "ui.autoSave") || isMobileOs(get().info?.os);
  if (auto || adv<boolean>(current, "ui.autoSave") !== auto) {
    set({ unsaved: false, savedSettings: null });
    void api.setSettings(next).catch((e) => get().showToast(String(e)));
  } else {
    set({ unsaved: true, savedSettings: get().savedSettings ?? current });
  }
}

export const useStore = create<State>((set, get) => ({
  ready: false,
  info: null,
  settings: null,
  budget: null,
  indexStatus: null,
  tabs: [],
  groups: [],
  activeTab: "",
  pins: [],
  recent: [],
  searches: [],
  openWith: null,
  lockDialog: null,
  permissionsFor: null,
  iconPicker: null,
  openIconPicker: (t) => set({ iconPicker: t }),
  incomingTab: null,
  openLockDialog: (path) => set({ lockDialog: path }),
  showPermissions: (path) => set({ permissionsFor: path }),
  drives: [],
  devices: [],
  link: "unknown",
  connectionState: null,
  drivesFresh: false,
  drivesRefreshedAt: 0,
  drivesLoaded: false,
  devicesLoaded: false,
  transfers: {},
  finished: {},
  finishedOpen: false,
  finishedPick: null,
  specs: {},
  cancelling: {},
  clipboard: null,
  dirVersion: {},
  dirForceVersion: {},
  dirPatch: {},
  refreshedAt: 0,
  loadingDir: null,
  queuedJobs: {},
  startingJobs: {},
  unqueue: (id) => {
    const q = { ...get().queuedJobs };
    delete q[id];
    set({ queuedJobs: q });
    wake();
  },
  selection: [],
  deletes: {},
  series: {},
  lastMethods: {},
  shown: {},
  transfersOpen: false,
  transfersHidden: false,
  detached: { settings: false, transfers: false },
  settingsPos: { x: 0, y: 0 },
  isSecondary: false,
  openSettings: () => {
    if (get().detached.settings) void api.openSettingsWindow().catch(() => {});
    else set({ settingsOpen: true });
  },
  setupOpen: false,
  openSetup: () => {
    if ((window as unknown as { __VIEW__?: string }).__VIEW__ === "settings") {
      void emit("open-setup").catch(() => {});
    } else {
      set({ setupOpen: true, settingsOpen: false });
    }
  },
  closeSetup: () => set({ setupOpen: false }),
  metricsOpen: false,
  openMetrics: () => set({ metricsOpen: true }),
  closeMetrics: () => set({ metricsOpen: false }),
  insertTabs: (locations, index) => {
    if (!locations.length) return;
    const made = locations.map((l) => makeTab(l));
    const tabs = [...get().tabs];
    tabs.splice(Math.min(index ?? tabs.length, tabs.length), 0, ...made);
    set({ tabs, activeTab: made[0].id, selection: [] });
    persist();
  },
  sort: { key: "name", asc: true },
  filter: NO_FILTER,
  columnSet: loadColumnSet(),
  folderViews: loadViews(),
  chooseDetailsOpen: false,
  viewer: null,
  todoFor: null,
  tools: null,
  openViewer: (path, opts = {}) => set({ viewer: { path, quick: !!opts.quick, siblings: opts.siblings ?? [path], serial: Date.now() } }),
  folderView: null,
  frequent: [],
  places: [],
  properties: null,
  batchRename: null,
  servers: [],
  connect: null,
  signIn: null,
  openSignIn: (preselect = []) => set({ signIn: { preselect } }),
  picker: null,
  openConnect: (request = {}) => set({ connect: request }),
  closeConnect: () => set({ connect: null }),
  setServers: (servers) => set({ servers }),
  shareFor: null,
  undo: [],
  redo: [],
  facets: { kinds: [], extensions: [] },
  pendingSelect: null,
  pendingSelectMore: [],
  showLaunches: (launches) => {
    for (const l of launches) {
      const s = get();
      if (isMobileOs(s.info?.os)) {
        // A phone has one folder on screen; a file handed over is shown in the app's own viewer.
        if (l.folder) s.navigate(l.folder);
        set({ pendingSelect: l.select[0] ?? null, pendingSelectMore: l.select.slice(1), viewing: l.select[0] ?? null });
        continue;
      }
      const open = s.tabs.find((t) => t.location === l.folder);
      if (open) s.activate(open.id);
      else {
        s.newTab(l.folder);
        // At the tab limit the folder takes over the current tab instead.
        const now = get();
        if (now.tabs.find((t) => t.id === now.activeTab)?.location !== l.folder) now.navigate(l.folder);
      }
      set(l.select.length ? { pendingSelect: l.select[0], pendingSelectMore: l.select.slice(1) } : { pendingSelect: null, pendingSelectMore: [] });
    }
  },
  layoutEdit: false,
  popout: null,
  selecting: false,
  viewing: null,
  goToOpen: false,
  paletteOpen: false,
  quickSearchOpen: false,
  quickSearchScope: null,
  quickSearchMode: null,
  openGoTo: (open = true) => set({ goToOpen: open, paletteOpen: false, quickSearchOpen: false }),
  openPalette: (open = true) => set({ paletteOpen: open, goToOpen: false, quickSearchOpen: false }),
  openQuickSearch: (opts) =>
    opts === false
      ? set({ quickSearchOpen: false })
      : set({
          quickSearchOpen: true,
          quickSearchScope: opts?.scope ?? null,
          quickSearchMode: opts?.mode ?? null,
          goToOpen: false,
          paletteOpen: false,
        }),
  command: null,
  runCommand: (name) => set({ command: { name, tick: (get().command?.tick ?? 0) + 1 } }),
  settingsOpen: false,
  settingsSection: "",
  crashView: null,
  tasksOpen: false,
  tasksPrefill: null,
  settingsQuery: "",
  openTasks: (prefill) => set({ tasksOpen: true, tasksPrefill: prefill ?? null }),
  dialog: null,
  toast: null,
  notices: [],
  noticesOpen: false,
  unreadNotices: 0,

  /** Draw the window as it was last time, before anything is asked of the backend. */
  bootFromCache: () => {
    if (booted || get().ready) return true;
    const isView = typeof (window as unknown as { __VIEW__?: string }).__VIEW__ === "string";
    const isExtra = typeof (window as unknown as { __OPEN__?: string }).__OPEN__ === "string";
    if (isView || isExtra) return false;
    const cached = readBoot();
    if (!cached || !cached.settings.general.restoreSession || adv<boolean>(cached.settings, "startup.instant") === false) return false;
    const patch = startState(cached.settings, cached.session, cached.info, false);
    if (!patch) return false;
    hydrateBootListing(cached.settings.general.showHidden);
    booted = true;
    bootTabs = JSON.stringify(patch.tabs);
    set({ ...patch, places: cached.places, servers: cached.servers });
    return true;
  },

  init: async () => {
    const [settings, session, info] = await Promise.all([api.getSettings(), api.getSession(), api.appInfo()]);
    const isView = typeof (window as unknown as { __VIEW__?: string }).__VIEW__ === "string";
    const isExtra = typeof (window as unknown as { __OPEN__?: string }).__OPEN__ === "string";
    // Folders the app was started with (a folder on the command line, or another app's "Show in folder").
    const launches = isView || isExtra ? [] : await api.takeLaunch().catch(() => [] as Launch[]);
    // A window made by dragging a tab out starts with just that tab and does
    // not touch the saved session of the main window.
    const opened = (window as unknown as { __OPEN__?: string }).__OPEN__;
    detachedView = ["transfers", "terminal"].includes((window as unknown as { __VIEW__?: string }).__VIEW__ ?? "");
    secondary = typeof opened === "string" || detachedView;
    const patch = startState(settings, session, info, secondary, opened, launches[0]?.folder)!;
    // When the window was drawn from the saved copy, what the person has done since (opened a folder, a tab)
    // is theirs: only the settings and the facts about this computer are replaced, and the tabs only if untouched.
    const untouched = !booted || JSON.stringify(get().tabs) === bootTabs;
    const { tabs, groups, activeTab, pins, recent, searches, sort, ...rest } = patch;
    set({
      ...rest,
      ...(untouched ? { tabs, groups, activeTab, pins, recent, searches, sort } : {}),
    });
    booted = false;
    get().showLaunches(launches);
    get().refreshDrives();
    get().refreshFrequent();
    void api.serversList().then((servers) => set({ servers })).catch(() => {});
    void api.knownFolders().then((places) => set({ places })).catch(() => {});
    watchBoot();
  },

  navigate: (location, opts) => {
    const { tabs, activeTab } = get();
    const id = opts?.tabId ?? activeTab;
    const current = tabs.find((t) => t.id === id);
    if (!current || current.location === location) return;
    const from = current.location;
    set({
      tabs: tabs.map((t) => {
        if (t.id !== id) return t;
        if (opts?.replace) {
          const history = [...t.history];
          history[t.historyIndex] = location;
          return { ...t, location, history };
        }
        const rawHistory = [...t.history.slice(0, t.historyIndex + 1), location];
        truncateTabScrollsAfter(t.id, t.historyIndex);
        if (rawHistory.length > 100) shiftTabScrolls(t.id, rawHistory.length - 100);
        const history = rawHistory.length > 100 ? rawHistory.slice(-100) : rawHistory;
        return { ...t, location, history, historyIndex: history.length - 1 };
      }),
      selection: id === activeTab ? [] : get().selection,
      filter:
        id !== activeTab || location.startsWith("fast://search")
          ? get().filter
          : adv<boolean>(get().settings, "files.keepFilter")
            ? // "Include subfolders" is a search of the old folder; the rest of the filter carries over.
              get().filter.subfolders
              ? { ...get().filter, subfolders: false }
              : get().filter
            : NO_FILTER,
      folderView: id === activeTab ? null : get().folderView,
    });
    if (!isAppLocation(location)) {
      get().addRecent(location, true);
      // Teach the predictor and warm the listings it expects next.
      void api.recordVisit(isAppLocation(from) ? null : from, location).catch(() => {});
    }
    persist();
  },

  back: () => step(-1),
  closeSearch: () => {
    const s = get();
    const tab = s.tabs.find((t) => t.id === s.activeTab);
    if (!tab) return;
    const here = parseLocation(tab.location);
    if (here.kind !== "search") return;
    const before = tab.history[tab.historyIndex - 1];
    const wasSearch = (l: string | undefined) => !l || parseLocation(l).kind === "search";
    // Usually the folder is the entry just before the search in this tab's history: step back to it.
    if (before && !wasSearch(before) && (!here.scope || before === here.scope)) return get().back();
    const from = [...tab.history.slice(0, tab.historyIndex)].reverse().find((l) => !wasSearch(l));
    get().navigate(here.scope ?? from ?? HOME, { replace: true });
  },
  forward: () => step(1),

  newTab: (location, opts) => {
    const s = get();
    const start = s.settings?.general.startPage === "thisPc" ? THIS_PC : HOME;
    const max = adv<number>(s.settings, "tabs.max");
    if (max > 0 && s.tabs.length >= max) return s.showToast(`The tab limit is ${max}. Change it in Settings > Advanced.`);
    const gid = opts?.groupId ?? null;
    const tab = makeTab(location ?? start, gid);
    if (opts?.history?.length) {
      tab.history = [...opts.history];
      const rawIdx = opts.historyIndex ?? tab.history.length - 1;
      tab.historyIndex = Math.max(0, Math.min(rawIdx, tab.history.length - 1));
      tab.location = tab.history[tab.historyIndex];
    }
    let tabs: Tab[];
    if (gid) {
      let lastInGroup = -1;
      for (let i = 0; i < s.tabs.length; i++) if (s.tabs[i].groupId === gid) lastInGroup = i;
      const at = lastInGroup >= 0 ? lastInGroup + 1 : s.tabs.length;
      tabs = [...s.tabs.slice(0, at), tab, ...s.tabs.slice(at)];
    } else {
      const after = adv<string>(s.settings, "tabs.newPosition") === "afterCurrent" ? s.tabs.findIndex((t) => t.id === s.activeTab) : -1;
      tabs = after >= 0 ? [...s.tabs.slice(0, after + 1), tab, ...s.tabs.slice(after + 1)] : [...s.tabs, tab];
    }
    const groups = gid ? s.groups.map((g) => (g.id === gid ? { ...g, collapsed: false } : g)) : s.groups;
    set({ tabs, groups, ...(opts?.background ? {} : { activeTab: tab.id, selection: [] }) });
    if (location && !isAppLocation(location)) get().addRecent(location, true);
    persist();
  },

  closedTabs: [],

  reopenTab: () => {
    const { closedTabs, tabs } = get();
    const last = closedTabs[closedTabs.length - 1];
    if (!last) return get().showToast("There is no closed tab to bring back.");
    const max = adv<number>(get().settings, "tabs.max");
    if (max > 0 && tabs.length >= max) return get().showToast(`The tab limit is ${max}. Change it in Settings > Advanced.`);
    // A tab that was the only one, replaced by a blank start tab, is not worth keeping that blank tab for.
    const only = tabs.length === 1 && tabs[0].history.length === 1 && isAppLocation(tabs[0].location) && last.tab.id !== tabs[0].id && last.index === 0;
    const groupId = last.tab.groupId && get().groups.some((g) => g.id === last.tab.groupId) ? last.tab.groupId : null;
    const tab = { ...last.tab, groupId };
    const base = only ? [] : tabs;
    const at = Math.max(0, Math.min(base.length, last.index));
    set({
      closedTabs: closedTabs.slice(0, -1),
      tabs: [...base.slice(0, at), tab, ...base.slice(at)],
      activeTab: tab.id,
      selection: [],
    });
    persist();
  },

  releaseTabs: (ids) => {
    const kept = get().tabs.filter((t) => !ids.includes(t.id)).length;
    skipRemembering = true;
    for (const id of ids) get().closeTab(id);
    skipRemembering = false;
    return kept;
  },

  closeTab: (id) => {
    const { tabs, activeTab, settings } = get();
    const i = tabs.findIndex((t) => t.id === id);
    if (i < 0) return;
    rememberClosed(tabs[i], i);
    let next = tabs.filter((t) => t.id !== id);
    if (!next.length) {
      if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
        void getCurrentWindow().close();
        return;
      }
      next = [makeTab(settings?.general.startPage === "thisPc" ? THIS_PC : HOME)];
    }
    set({
      tabs: next,
      activeTab: activeTab === id ? next[Math.min(i, next.length - 1)].id : activeTab,
      selection: activeTab === id ? [] : get().selection,
    });
    pruneGroups();
    persist();
  },

  /** Put a tab at `index` (counted among the tabs without it), optionally changing its group. */
  moveTab: (id, index, groupId) => {
    const { tabs } = get();
    const found = tabs.find((t) => t.id === id);
    if (!found) return;
    const tab = groupId === undefined ? found : { ...found, groupId };
    const rest = tabs.filter((t) => t.id !== id);
    rest.splice(Math.max(0, Math.min(rest.length, index)), 0, tab);
    if (groupId !== undefined && groupId !== null) {
      // Keep members of the target group contiguous like Chrome tab groups.
      const ordered: Tab[] = [];
      const placed = new Set<string>();
      for (const t of rest) {
        if (placed.has(t.id)) continue;
        if (t.groupId) {
          for (const m of rest) if (m.groupId === t.groupId) (ordered.push(m), placed.add(m.id));
        } else {
          ordered.push(t);
          placed.add(t.id);
        }
      }
      set({ tabs: ordered });
    } else {
      set({ tabs: rest });
    }
    pruneGroups();
    persist();
  },

  /** Move a whole tab group, as one block, to `index` among the tabs outside it. */
  moveGroup: (groupId, index) => {
    set({ tabs: moveGroupBlock(get().tabs, groupId, index) });
    persist();
  },

  detachTab: async (id, x, y) => {
    const initial = get().tabs;
    const tab = initial.find((t) => t.id === id);
    if (!tab) return;
    try {
      // Dropped on another window's tab bar: it moves there, like in a browser.
      // A window left with no tabs closes itself.
      if (x !== undefined && y !== undefined && (await api.dropTab(tab.location, x, y, initial.length < 2))) {
        if (get().tabs.length > 1) {
          // It moved to another window; it was not closed.
          skipRemembering = true;
          get().closeTab(id);
          skipRemembering = false;
        }
        return;
      }
      if (get().tabs.length < 2) return;
      await api.openWindow(tab.location, x, y);
      if (get().tabs.length > 1) {
        skipRemembering = true;
        get().closeTab(id);
        skipRemembering = false;
      }
    } catch (e) {
      get().showToast(String(e));
    }
  },

  closeOthers: (id) => {
    get().tabs.forEach((t, i) => t.id !== id && rememberClosed(t, i));
    set({ tabs: get().tabs.filter((t) => t.id === id), activeTab: id });
    pruneGroups();
    persist();
  },

  duplicateTab: (id) => {
    const { tabs } = get();
    const i = tabs.findIndex((t) => t.id === id);
    if (i < 0) return;
    const copy: Tab = { ...tabs[i], id: uid(), history: [...tabs[i].history] };
    set({ tabs: [...tabs.slice(0, i + 1), copy, ...tabs.slice(i + 1)], activeTab: copy.id, selection: [] });
    persist();
  },

  activate: (id) => {
    const { tabs, groups, activeTab } = get();
    const target = tabs.find((t) => t.id === id);
    const expandGroup = target?.groupId && groups.some((g) => g.id === target.groupId && g.collapsed);
    if (activeTab !== id || expandGroup) {
      set({
        ...(activeTab !== id ? { activeTab: id, selection: [] } : {}),
        ...(expandGroup ? { groups: groups.map((g) => (g.id === target!.groupId ? { ...g, collapsed: false } : g)) } : {}),
      });
    }
    persist();
  },

  groupTab: (tabId, groupId) => {
    const tabs = get().tabs.map((t) => (t.id === tabId ? { ...t, groupId } : t));
    // Keep members of a group next to each other, like browser tab groups.
    const ordered: Tab[] = [];
    const placed = new Set<string>();
    for (const t of tabs) {
      if (placed.has(t.id)) continue;
      if (t.groupId) {
        for (const m of tabs) if (m.groupId === t.groupId) (ordered.push(m), placed.add(m.id));
      } else {
        ordered.push(t);
        placed.add(t.id);
      }
    }
    set({ tabs: ordered });
    pruneGroups();
    persist();
  },

  newGroupFromTab: (tabId) => {
    const { groups, tabs } = get();
    const tab = tabs.find((t) => t.id === tabId);
    if (!tab) return null;
    const group: TabGroup = {
      id: uid(),
      name: tabTitle(tab.location),
      color: GROUP_COLORS[groups.length % GROUP_COLORS.length],
      collapsed: false,
    };
    set({ groups: [...groups, group] });
    get().groupTab(tabId, group.id);
    return group.id;
  },

  updateGroup: (id, patch) => {
    set({ groups: get().groups.map((g) => (g.id === id ? { ...g, ...patch } : g)) });
    persist();
  },

  toggleGroupCollapsed: (id) => {
    const { tabs, groups, activeTab } = get();
    const grp = groups.find((g) => g.id === id);
    if (!grp) return;
    const collapsing = !grp.collapsed;
    let nextActive = activeTab;
    if (collapsing) {
      const activeIdx = tabs.findIndex((t) => t.id === activeTab);
      if (activeIdx >= 0 && tabs[activeIdx].groupId === id) {
        const isVisible = (t: Tab) => {
          if (t.groupId === id) return false;
          if (!t.groupId) return true;
          return !groups.find((g) => g.id === t.groupId)?.collapsed;
        };
        let best: Tab | undefined;
        for (let offset = 1; offset < tabs.length; offset++) {
          const right = tabs[activeIdx + offset];
          if (right && isVisible(right)) {
            best = right;
            break;
          }
          const left = tabs[activeIdx - offset];
          if (left && isVisible(left)) {
            best = left;
            break;
          }
        }
        if (best) nextActive = best.id;
      }
    }
    set({
      groups: groups.map((g) => (g.id === id ? { ...g, collapsed: collapsing } : g)),
      ...(nextActive !== activeTab ? { activeTab: nextActive, selection: [] } : {}),
    });
    persist();
  },

  newTabInGroup: (groupId) => {
    get().newTab(undefined, { groupId });
  },

  ungroupAll: (id) => {
    set({ tabs: get().tabs.map((t) => (t.groupId === id ? { ...t, groupId: null } : t)) });
    pruneGroups();
    persist();
  },

  closeGroup: (id) => {
    const { tabs, activeTab, settings } = get();
    tabs.forEach((t, i) => {
      if (t.groupId === id) rememberClosed(t, i);
    });
    let next = tabs.filter((t) => t.groupId !== id);
    const activeGone = !next.some((t) => t.id === activeTab);
    if (!next.length) next = [makeTab(settings?.general.startPage === "thisPc" ? THIS_PC : HOME)];
    set({
      tabs: next,
      activeTab: activeGone ? next[0].id : activeTab,
      selection: activeGone ? [] : get().selection,
    });
    pruneGroups();
    persist();
  },

  updateSettings: (mutate) => {
    const current = get().settings;
    if (!current) return;
    const next: Settings = structuredClone(current);
    mutate(next);
    recordSettingsStep(current, next);
    commitSettings(current, next);
  },
  searchMode: null,
  setSearchMode: (m) => set({ searchMode: m }),
  unsaved: false,
  savedSettings: null,
  saveSettings: () => {
    const cur = get().settings;
    if (!cur) return;
    void api
      .setSettings(cur)
      .then(() => {
        set({ unsaved: false, savedSettings: null });
        get().showToast("Settings saved.");
      })
      .catch((e) => get().showToast(String(e)));
  },
  discardSettings: () => {
    const back = get().savedSettings;
    if (back) set({ settings: back });
    set({ unsaved: false, savedSettings: null });
    history.undo = [];
    history.redo = [];
    publishDepths();
  },
  settingsUndoDepth: 0,
  settingsRedoDepth: 0,
  beginSettingsSession: () => {
    history.active = true;
    history.undo = [];
    history.redo = [];
    history.lastAt = 0;
    history.opened = get().settings;
    publishDepths();
  },
  endSettingsSession: () => {
    const wasActive = history.active;
    history.active = false;
    history.undo = [];
    history.redo = [];
    history.opened = null;
    publishDepths();
    // The changes are final now. With automatic saving they are written, so nothing is left only in memory.
    const cur = get().settings;
    if (wasActive && cur && (adv<boolean>(cur, "ui.autoSave") || isMobileOs(get().info?.os))) void api.setSettings(cur).catch((e) => get().showToast(String(e)));
  },
  undoSettings: () => stepSettings("undo"),
  redoSettings: () => stepSettings("redo"),
  undoAllSettings: () => {
    const first = history.undo[0];
    const cur = get().settings;
    if (!first || !cur) return;
    history.redo = [];
    history.undo = [];
    history.lastAt = 0;
    commitSettings(cur, first);
    publishDepths();
  },

  togglePin: (path, isFile = false) => {
    const { pins } = get();
    const exists = pins.some((p) => p.path === path);
    set({
      pins: exists
        ? pins.filter((p) => p.path !== path)
        : [...pins, { path, label: baseName(path), builtin: false, isFile }],
    });
    persist();
  },

  pinAt: (path, index, isFile = false) => {
    const pins = [...get().pins];
    const old = pins.findIndex((p) => p.path === path);
    const pin = old >= 0 ? pins.splice(old, 1)[0] : { path, label: baseName(path), builtin: false, isFile };
    pins.splice(Math.max(0, Math.min(old >= 0 && old < index ? index - 1 : index, pins.length)), 0, pin);
    set({ pins });
    persist();
  },

  movePin: (from, to) => {
    const pins = [...get().pins];
    if (from < 0 || from >= pins.length) return;
    const [pin] = pins.splice(from, 1);
    pins.splice(Math.max(0, Math.min(to > from ? to - 1 : to, pins.length)), 0, pin);
    set({ pins });
    persist();
  },

  addRecent: (path, isDir) => {
    const recent = [{ path, isDir, at: Date.now() }, ...get().recent.filter((r) => r.path !== path)].slice(0, adv<number>(get().settings, "files.recentLimit"));
    set({ recent });
    persist();
  },

  chooseApp: (path, reason = "") => set({ openWith: { path, reason } }),
  closeChooser: () => set({ openWith: null }),

  clearRecent: () => {
    set({ recent: [] });
    persist();
  },
  removeRecent: (path) => {
    set({ recent: get().recent.filter((r) => r.path !== path) });
    persist();
  },
  forgetFrequent: (path) => {
    set({ frequent: get().frequent.filter((p) => p !== path) });
    void api.frequentForget(path).then(() => get().refreshFrequent()).catch(() => {});
  },

  addSearch: (text) => {
    const t = text.trim();
    const limit = adv<number>(get().settings, "search.historyLimit");
    if (!t || limit <= 0) return;
    set({ searches: [t, ...get().searches.filter((x) => x !== t)].slice(0, limit) });
    persist();
  },

  removeSearch: (text) => {
    set({ searches: get().searches.filter((x) => x !== text) });
    persist();
  },

  clearSearches: () => {
    set({ searches: [] });
    persist();
  },

  onDrivesChanged: (p) => {
    const s = get();
    const prevSnap: DeviceSnapshot = {
      drives: s.drives,
      devices: s.devices,
      os: s.info?.os,
      drivesLoaded: s.drivesLoaded,
      devicesLoaded: s.devicesLoaded,
    };
    const nextSnap: DeviceSnapshot = {
      drives: p.drives,
      devices: p.devices,
      os: s.info?.os,
      drivesLoaded: true,
      devicesLoaded: true,
    };
    rememberDevicesAndDrives(p.devices, p.drives, s.info?.os);
    set({ drives: p.drives, devices: p.devices, drivesFresh: true, drivesLoaded: true, devicesLoaded: true });
    // Automatically reload any open tabs whose device/drive just reconnected so they return to normal if the folder exists.
    const reconnected = [...new Set(s.tabs.map((t) => t.location).filter((loc) => didPathReconnect(loc, prevSnap, nextSnap)))];
    if (reconnected.length) s.bumpDirs(reconnected, { refresh: true });
    if (!get().settings || !adv<boolean>(get().settings, "drives.notify")) return;
    for (const name of p.added) get().notify("info", `${name} connected`);
    for (const name of p.removed) get().notify("info", `${name} removed`);
  },

  refreshDrives: () => {
    // Network drives are asked again each time, which can take a moment: the page shows that it is checking.
    set({ drivesFresh: false, drivesRefreshedAt: Date.now() });
    void api
      .getDrives()
      .then((drives) => {
        const s = get();
        const prevSnap: DeviceSnapshot = { drives: s.drives, devices: s.devices, os: s.info?.os, drivesLoaded: s.drivesLoaded, devicesLoaded: s.devicesLoaded };
        const nextSnap: DeviceSnapshot = { drives, devices: s.devices, os: s.info?.os, drivesLoaded: true, devicesLoaded: s.devicesLoaded };
        rememberDevicesAndDrives(s.devices, drives, s.info?.os);
        set({ drives, drivesFresh: true, drivesLoaded: true });
        const reconnected = [...new Set(s.tabs.map((t) => t.location).filter((loc) => didPathReconnect(loc, prevSnap, nextSnap)))];
        if (reconnected.length) s.bumpDirs(reconnected, { refresh: true });
      })
      .catch(() => set({ drivesFresh: true, drivesLoaded: true }));
    void api
      .getDevices()
      .then((devices) => {
        const s = get();
        const prevSnap: DeviceSnapshot = { drives: s.drives, devices: s.devices, os: s.info?.os, drivesLoaded: s.drivesLoaded, devicesLoaded: s.devicesLoaded };
        const nextSnap: DeviceSnapshot = { drives: s.drives, devices, os: s.info?.os, drivesLoaded: s.drivesLoaded, devicesLoaded: true };
        rememberDevicesAndDrives(devices, s.drives, s.info?.os);
        set({ devices, devicesLoaded: true });
        const reconnected = [...new Set(s.tabs.map((t) => t.location).filter((loc) => didPathReconnect(loc, prevSnap, nextSnap)))];
        if (reconnected.length) s.bumpDirs(reconnected, { refresh: true });
      })
      .catch(() => set({ devicesLoaded: true }));
  },

  refreshLink: () => {
    const hints = navigatorConnectionHints();
    const hintKey = `${hints.kind ?? ""}:${hints.metered ? 1 : 0}:${hints.hotspot ? 1 : 0}`;
    if (hintKey !== lastSentNetworkHintKey) {
      const prev = lastSentNetworkHintKey;
      lastSentNetworkHintKey = hintKey;
      void api.networkHintSet(hints.kind, hints.metered, hints.hotspot).catch(() => {
        if (lastSentNetworkHintKey === hintKey) lastSentNetworkHintKey = prev;
      });
    }
    void api
      .networkStatus()
      .then((cs) => {
        const cur = get();
        if (
          cur.link !== cs.link ||
          cur.connectionState?.kind !== cs.kind ||
          cur.connectionState?.metered !== cs.metered ||
          cur.connectionState?.hotspot !== cs.hotspot ||
          cur.connectionState?.onMobileData !== cs.onMobileData
        ) {
          set({ link: cs.link, connectionState: cs });
        }
      })
      .catch(() => {
        void api
          .networkLink()
          .then((link) => {
            if (link !== get().link) set({ link });
          })
          .catch(() => {});
      });
  },

  setClipboard: (clipboard) => {
    set({ clipboard });
    stagedClip = [];
    // Also on the system clipboard, so other programs can paste the same files. Items from
    // inside an archive are unpacked first, so what other programs get are real files.
    if (clipboard?.paths.length) {
      const paths = clipboard.paths;
      const staged = (list: string[]) => {
        if (get().clipboard !== clipboard) return; // something newer was copied meanwhile
        stagedClip = list;
        return api.clipboardSetFiles(list);
      };
      if (paths.every(isArchiveLoc)) {
        // The clipboard holds nothing of the earlier copy while these are unpacked, or a paste here would take that.
        void api.clipboardClear().catch(() => {});
        void api.archiveStage(paths).then(staged).catch(() => {});
      } else if (paths.every(isRemote)) {
        // Only stage onto the system clipboard for Copy; a Cut keeps the source intact until pasted inside the app
        // and avoids occupying single-session mobile (MTP) USB links.
        void api.clipboardClear().catch(() => {});
        const stage = stageRemote(get().settings);
        if (clipboard.op !== "move" && stage.mode !== "off") {
          const dis = paths.map((p) => disconnectedDeviceForPath(p, snapOf())).find(Boolean);
          if (dis) {
            get().showToast(attributeDeviceError("The device is disconnected.", paths, snapOf(), "copy items"));
          } else {
          void api
            .remoteStageStart(paths, stage.mode === "small" ? stage.mb : undefined)
            .then((id) => {
              pendingClips.set(id, clipboard);
              // A very small job can end before its id was known here.
              const early = earlyStages.get(id);
              if (early) {
                earlyStages.delete(id);
                stagedForClipboard(early);
              }
            })
            .catch((e) => {
              // Too big to fetch just for a copy: nothing was started. Pasting here is direct and needs none of it.
              if (isTooBig(e)) get().showToast("Copied. Pasting here goes straight from the source. Other programs only get small items; drag this one out of the window to give it to another program.");
              else get().showToast(friendlyRemoteError(e, paths));
            });
          }
        }
      } else void api.clipboardSetFiles(paths).catch(() => {});
    }
    if (clipboard && clipboard.paths.length) get().notify(clipboard.op === "move" ? "cut" : "copy", `${clipboard.op === "move" ? "Cut" : "Copied"} ${describeItems(clipboard.paths)}`, "Ready to paste", itemFacts(clipboard.op === "move" ? "Cut (moves when pasted)" : "Copy", clipboard.paths, [["Status", "Ready to paste"]]));
  },
  pasteInto: async (dest) => {
    const ours = get().clipboard;
    const clip = await api.clipboardGet().catch(() => ({ paths: [] as string[], cut: false, virtualFiles: false }));
    let system = clip.paths;
    const normClip = (p: string) => {
      const s = p.replace(/\\/g, "/").replace(/\/+$/, "");
      return /^[a-z]:/i.test(s) ? s.toLowerCase() : s;
    };
    const same =
      ours &&
      system.length === ours.paths.length &&
      system.every((p) => {
        const np = normClip(p);
        return ours.paths.some((x) => normClip(x) === np) || stagedClip.some((x) => normClip(x) === np);
      });
    if (ours && (same || (system.length === 0 && !clip.virtualFiles))) {
      // Copied or cut here: cut means move; keep cut items on clipboard if the copy/move could not start.
      const ok = await get().startTransfer(ours.paths, dest, ours.op);
      if (ours.op === "move" && ok) get().setClipboard(null);
      return;
    }
    if (!system.length && clip.virtualFiles) {
      // Copied out of a zip, a phone or the cloud in another program: the files only exist inside it, so they are saved first.
      get().showToast("Getting the files from the other program…");
      try {
        system = await api.clipboardStageVirtual();
      } catch (e) {
        return get().showToast(`Could not paste: ${String(e).replace(/^Error: /, "")}`);
      }
    }
    if (!system.length) return get().showToast("There are no files to paste. Copy some files first.");
    // Copied in another program (Explorer, Finder, Files, a mail client). If that program cut them, they are moved, as in any file manager.
    const move = clip.cut && !clip.virtualFiles;
    await get().startTransfer(system, dest, move ? "move" : "copy");
    if (move) void api.clipboardClear().catch(() => {});
  },
  setSelection: (selection) => set({ selection }),
  clearAllSelection: () => {
    clearFolderSelections();
    set({ selection: [] });
  },
  pruneSelection: (paths) => {
    if (removeSelectedPaths(paths, parentPath, baseName)) {
      const continuous = get().settings?.advanced?.["files.selectionMode"] === "continuous";
      if (continuous) {
        set({ selection: getAllSelectedPaths(joinPath) });
      } else {
        const gone = new Set(paths.map((p) => p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase()));
        set({ selection: get().selection.filter((p) => !gone.has(p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase())) });
      }
    }
  },
  applyDirUpdate: (listing) => {
    markPathLive(listing.path, get().drives, get().info?.os);
    putInstantListing(listing, get().settings?.general.showHidden ?? false);
    const key = dirKey(listing.path);
    const prev = get().dirPatch;
    const seq = (prev[key]?.seq ?? 0) + 1;
    const nextPatch = { ...prev, [key]: { listing, seq } };
    const patchKeys = Object.keys(nextPatch);
    if (patchKeys.length > 64) {
      const open = new Set(get().tabs.map((t) => dirKey(t.location)));
      for (const k of patchKeys) {
        if (k !== key && !open.has(k)) {
          delete nextPatch[k];
          if (Object.keys(nextPatch).length <= 64) break;
        }
      }
    }
    set({ dirPatch: nextPatch });
  },

  refreshTab: () => {
    const s = get();
    const tab = s.tabs.find((t) => t.id === s.activeTab);
    const loc = tab ? parseLocation(tab.location) : null;
    if (tab && loc?.kind === "folder") s.bumpDirs([loc.path], { refresh: true });
    else if (tab && (isRemote(tab.location) || isArchiveLoc(tab.location))) s.bumpDirs([tab.location], { refresh: true });
    else s.refreshDrives();
    set({ refreshedAt: Date.now() });
  },

  bumpDirs: (dirs, opts) => {
    const dirVersion = { ...get().dirVersion };
    const dirForceVersion = opts?.refresh ? { ...get().dirForceVersion } : get().dirForceVersion;
    for (const raw of dirs) {
      const d = dirKey(raw);
      if (!d) continue;
      dirVersion[d] = (dirVersion[d] ?? 0) + 1;
      if (opts?.refresh) {
        dirForceVersion[d] = (dirForceVersion[d] ?? 0) + 1;
        evictInstantListing(raw);
      }
    }
    set({ dirVersion, ...(opts?.refresh ? { dirForceVersion } : {}) });
  },

  onProgress: (p) => {
    if (forcedJobs.has(p.id)) return;
    const prev = get().shown[p.id] ?? 0;
    const fraction = steadyFraction(prev, p);
    const list = get().series[p.id] ?? [];
    let series = get().series;
    // With the speed graph switched off nothing is collected for it.
    const graphOn = metricOn(get().settings, "graph");
    if (graphOn && p.phase === "running" && p.elapsedSecs > (list.at(-1)?.t ?? -1) + 0.05) {
      const next = [...list, { t: p.elapsedSecs, filesPerSec: p.filesPerSec, bytesPerSec: p.bytesPerSec }];
      // Keep the graph light on very long jobs: the older part is thinned, the recent part stays whole for zooming in.
      series = { ...series, [p.id]: thinSeries(next) };
    }
    // A job that was over before a second sample could be taken (an instant move, one small file)
    // still gets a graph: from nothing to its average speed.
    if (graphOn && p.phase === "done" && (series[p.id]?.length ?? 0) < 2) {
      const t = Math.max(p.elapsedSecs, 0.05);
      series = { ...series, [p.id]: [{ t: 0, filesPerSec: 0, bytesPerSec: 0 }, { t, filesPerSec: p.avgFilesPerSec, bytesPerSec: p.avgBytesPerSec }] };
    }
    // A job that has only just appeared brings the cards back, so it is not missed.
    const fresh = !get().transfers[p.id];
    set({ transfers: { ...get().transfers, [p.id]: p }, shown: { ...get().shown, [p.id]: fraction }, series, ...(fresh ? { transfersHidden: false } : {}) });
    if (p.method && p.phase === "running") noteMethod(get, set, "Copy and move", METHOD_NAME[p.method], `to ${p.destDir}`);
    if (p.phase === "done" || p.phase === "cancelled" || p.phase === "failed") {
      inFlight.delete(`t${p.id}`);
      wake();
    }
    // Quietly refresh destination folder while files are being copied in (avoid hammering DetailsPane/scroll).
    if (p.phase === "running" && !detachedView && Date.now() - (lastDestRefresh[p.id] ?? 0) > 3000) {
      lastDestRefresh[p.id] = Date.now();
      get().bumpDirs([p.destDir]);
    }
    if (p.conflict && !detachedView && ownsJob(p.id)) void askAboutConflict(p.id, p.conflict, get().dialog == null);
    // A job that ended cleanly leaves at once (failures stay until dismissed); its last state is kept to look at again.
    if (p.phase === "cancelled" || p.phase === "done" || p.phase === "failed") {
      const spec = get().specs[p.id];
      const touched = [
        p.destDir,
        ...(spec?.op === "move" ? spec.sources.map((x) => parentPath(x) ?? "") : []),
      ].filter(Boolean);
      if (touched.length) {
        if (spec?.op === "move" && p.phase === "done") {
          patchCachedDir((l) => patchListingRemove(l, spec.sources), touched);
        }
        get().bumpDirs(touched);
      }
      if (p.phase === "done" && spec?.op === "move") get().pruneSelection(spec.sources);
      if (p.phase === "done" && !detachedView && spec?.sources.length) {
        const destDir = p.destDir || spec.destDir;
        if (destDir) {
          const destKey = dirKey(destDir);
          const sameFolderCopy =
            spec.op === "copy" &&
            spec.sources.every((src) => dirKey(parentPath(src) ?? "") === destKey);
          if (!sameFolderCopy) {
            const landedNames = spec.sources.map(baseName).filter(Boolean);
            if (landedNames.length) {
              rememberFolderSelection(destDir, landedNames);
              const landedPaths = landedNames.map((n) => joinPath(destDir, n));
              set({ pendingSelect: landedPaths[0], pendingSelectMore: landedPaths.slice(1) });
            }
          }
        }
      }
    }
    if (p.phase === "cancelled" && p.errorCount === 0) get().finishJob("transfer", p);
    if (p.phase === "done" && p.errorCount === 0) {
      const spec = get().specs[p.id];
      get().finishJob("transfer", p);
      // The window that started the job reports it; the transfers window only displays.
      if (detachedView) return;
      if (spec) {
        const t = transferNotice(spec.op === "move" ? "move" : "copy", spec.sources, spec.destDir);
        get().notify(spec.op === "move" ? "move" : "copy", t.title, t.detail, {
          ...itemFacts(spec.op === "move" ? "Move" : "Copy", spec.sources, [
            ["To", spec.destDir],
            ["Files", String(p.filesDone)],
            ["Elapsed", formatDuration(p.elapsedSecs)],
            ...(p.skipped ? ([["Skipped", String(p.skipped)]] as [string, string][]) : []),
          ]),
          actions: [{ label: "Graph and details", run: () => get().showFinished(`transfer-${p.id}`) }],
        });
      } else get().notify("info", `Finished ${p.filesDone} item${p.filesDone === 1 ? "" : "s"}`, undefined, { actions: [{ label: "Graph and details", run: () => get().showFinished(`transfer-${p.id}`) }] });
    }
    if (p.phase === "running" && !prev && adv<boolean>(get().settings, "transfers.openWindow")) set({ transfersOpen: true, finishedOpen: false });
  },

  onDeleteProgress: (p) => {
    if (forcedJobs.has(p.id)) return;
    const ratio = p.bytesTotal > 0 ? p.bytesDone / p.bytesTotal : p.itemsTotal > 0 ? p.itemsDone / p.itemsTotal : 0;
    const shown = steadyFraction(get().shown[p.id] ?? 0, { phase: p.phase === "done" ? "done" : "running", fraction: p.phase === "scanning" ? 0 : (p.stats?.fraction ?? ratio) });
    // The same speed graph a transfer has: items (shown as files) and bytes per second over time.
    let series = get().series;
    const list = series[p.id] ?? [];
    if (p.phase === "running" && p.stats && p.elapsedSecs > (list.at(-1)?.t ?? -1) + 0.05) {
      const next = [...list, { t: p.elapsedSecs, filesPerSec: p.stats.itemsPerSec, bytesPerSec: p.stats.bytesPerSec }];
      series = { ...series, [p.id]: thinSeries(next) };
    }
    if (p.phase === "done" && p.stats && (series[p.id]?.length ?? 0) < 2) {
      series = { ...series, [p.id]: [{ t: 0, filesPerSec: 0, bytesPerSec: 0 }, { t: Math.max(p.elapsedSecs, 0.05), filesPerSec: p.stats.avgItemsPerSec, bytesPerSec: p.stats.avgBytesPerSec }] };
    }
    const fresh = !get().deletes[p.id];
    set({ deletes: { ...get().deletes, [p.id]: p }, shown: { ...get().shown, [p.id]: shown }, series, ...(fresh ? { transfersHidden: false } : {}) });
    if (p.method && p.phase === "running") noteMethod(get, set, jobGroup(p.action, p.permanent), p.method, p.firstName);
    // Copying out of an archive asks the same "this file already exists" question a transfer does.
    if (p.conflict && !detachedView && p.phase === "running" && ownsJob(p.id)) void askAboutConflict(p.id, p.conflict, get().dialog == null);
    if ((p.phase === "done" || p.phase === "cancelled") && p.errorCount === 0 && p.action !== "update") get().finishJob("delete", p);
    if (p.action === "delete" && p.phase === "failed") {
      deletedFrom.delete(p.id);
      inFlight.delete(`d${p.id}`);
      wake();
    }
    if (p.action === "update") {
      if (p.phase === "done") get().dismissDelete(p.id);
      return;
    }
    if (p.action === "rename-copy") {
      const from = renameCopies.get(p.id);
      if (p.phase === "done" || p.phase === "cancelled" || p.phase === "failed") renameCopies.delete(p.id);
      if (p.phase === "done" && p.result) {
        if (from) {
          const target = p.result;
          replaceSelectionPath(from, target);
          patchCachedDir((l) => patchListingRename(l, from, target), [parentPath(from) ?? "", parentPath(target) ?? ""]);
          get().bumpDirs([parentPath(from) ?? "", parentPath(target) ?? ""].filter(Boolean));
          get().pushUndo({ kind: "rename", from, to: target });
        }
        get().notify("rename", `Renamed "${p.firstName}"`, `to "${baseName(p.result)}"`, { facts: [["Action", "Rename (by copying)"], ["From", p.firstName], ["To", baseName(p.result)], ["Location", parentPath(p.result) ?? ""]] });
      } else if (p.phase === "failed") get().notify("error", `Could not rename "${p.firstName}"`, p.errors[0]?.message ?? "");
      else if (p.phase === "cancelled") get().notify("info", "Rename cancelled", "The original was kept");
      return;
    }
    if (p.action !== "delete") {
      if (p.phase === "done" || p.phase === "cancelled" || p.phase === "failed") {
        if (p.action === "compress" || p.action === "extract") archiveFinished(p);
        else remoteFinished(p);
      }
      return;
    }
    if (p.phase === "done" || p.phase === "cancelled" || p.phase === "failed") {
      const what = p.selected === 1 && p.firstName ? `"${p.firstName}"` : `${p.selected} items`;
      const where = p.permanent ? "permanently" : `to the ${get().info?.os === "windows" ? "Recycle Bin" : "Trash"}`;
      const trashed = trashedBy.get(p.id);
      trashedBy.delete(p.id);
      const from = deletedFrom.get(p.id);
      deletedFrom.delete(p.id);
      inFlight.delete(`d${p.id}`);
      wake();
      if (from?.length) {
        const dirs = [...new Set(from.map((x) => parentPath(x) ?? "").filter(Boolean))];
        if (p.phase === "done") {
          patchCachedDir((l) => patchListingRemove(l, from), dirs);
          evictInstantSubtrees(from);
        }
        if (dirs.length) get().bumpDirs(dirs, { refresh: true });
      }
      if (p.phase === "done" && p.errorCount === 0 && trashed) get().pushUndo({ kind: "trash", paths: trashed });
      if (p.phase === "done") {
        const gone = trashed ?? from;
        if (gone?.length) get().pruneSelection(gone);
      }
      if (p.phase === "done") get().notify("delete", `Deleted ${what}`, p.errorCount ? `${p.errorCount} could not be deleted` : p.permanent ? "Permanently" : `Moved ${where}`, {
        facts: [
          ["Action", "Delete"],
          ["Items", `${p.itemsDone} of ${p.itemsTotal}`],
          ["Method", p.permanent ? "Permanent delete" : `Moved ${where}`],
          ["Elapsed", formatDuration(p.elapsedSecs)],
          ...(p.errorCount ? ([["Could not delete", String(p.errorCount)]] as [string, string][]) : []),
        ],
        names: trashed ? trashed.map((t) => baseName(t)) : p.firstName ? [p.firstName] : undefined,
        actions: p.errorCount === 0 ? [{ label: "Graph and details", run: () => get().showFinished(`delete-${p.id}`) }] : undefined,
      });
      else get().notify("info", `Delete stopped`, `${p.itemsDone} of ${p.itemsTotal} done`);
    }
  },

  requestCancel: (kind, id) => {
    set({ cancelling: { ...get().cancelling, [id]: Date.now() } });
    void (kind === "delete" ? api.deleteControl(id, "cancel") : api.transferControl(id, "cancel")).catch((e) => get().showToast(String(e)));
    // A copy that is waiting for a drive cannot hear the request. After a short wait it is let go of, as
    // "Force stop" would do, so Cancel feels immediate. 0 turns this off and leaves the button.
    const wait = adv<number>(get().settings, "transfer.cancelWaitMs");
    if (wait > 0 && kind === "transfer") {
      setTimeout(() => {
        const j = get().transfers[id];
        if (j && !["done", "cancelled", "failed"].includes(j.phase) && get().cancelling[id]) get().forceStop(kind, id);
      }, wait);
    }
  },

  forceStop: (kind, id, quiet = false) => {
    forcedJobs.add(id);
    const spec = get().specs[id];
    void (kind === "delete" ? api.deleteControl(id, "cancel") : api.transferForceStop(id)).catch(() => {});
    if (kind === "delete") get().dismissDelete(id);
    else get().dismissTransfer(id);
    const cancelling = { ...get().cancelling };
    delete cancelling[id];
    set({ cancelling });
    // What reports from a job that was let go of is ignored, so it can never say it has ended: without this, a paste
    // that was waiting for it would wait for ever.
    inFlight.delete(`${kind === "delete" ? "d" : "t"}${id}`);
    wake();
    if (spec) get().bumpDirs([spec.destDir, ...spec.sources.map((p) => parentOf(p))].filter((d): d is string => !!d));
    if (!quiet) get().notify("info", "Stopped", "Anything already copied stays where it is. The drive may take a while to let go.");
  },

  stopAllJobs: (keep) => {
    const live = (phase: string) => phase === "running" || phase === "scanning" || phase === "queued" || phase === "paused";
    let stopped = 0;
    for (const p of Object.values(get().transfers)) {
      if (live(p.phase) && `transfer-${p.id}` !== keep) {
        get().forceStop("transfer", p.id, true);
        stopped++;
      }
    }
    for (const p of Object.values(get().deletes)) {
      if (live(p.phase) && `delete-${p.id}` !== keep) {
        get().forceStop("delete", p.id, true);
        stopped++;
      }
    }
    // Pastes waiting in line for those jobs go too.
    const waiting = Object.keys(get().queuedJobs).length;
    if (waiting > 0) set({ queuedJobs: {} });
    wake();
    if (stopped + waiting > 0) {
      get().notify(
        "info",
        keep ? "Stopped the other jobs" : "Stopped all jobs",
        `${stopped} running${waiting ? ` and ${waiting} waiting` : ""} stopped. Anything already copied stays where it is. A drive may take a while to let go.`,
      );
    }
    return stopped + waiting;
  },

  pauseAllJobs: (pause) => {
    const targets = pausableTransfers(get().transfers, pause);
    // A job that cannot be reached is skipped quietly: one toast for the lot, not one each.
    let failed = 0;
    void Promise.all(targets.map((p) => api.transferControl(p.id, pause ? "pause" : "resume").catch(() => void failed++))).then(() => {
      if (failed > 0) get().showToast(`${failed} of ${targets.length} jobs could not be ${pause ? "paused" : "resumed"}.`);
    });
    return targets.length;
  },

  dismissTransfer: (id) => {
    const transfers = { ...get().transfers };
    const specs = { ...get().specs };
    const shown = { ...get().shown };
    delete transfers[id];
    delete specs[id];
    delete shown[id];
    set({ transfers, specs, shown });
  },

  dismissDelete: (id) => {
    const deletes = { ...get().deletes };
    const specs = { ...get().specs };
    const shown = { ...get().shown };
    delete deletes[id];
    delete specs[id];
    delete shown[id];
    set({ deletes, specs, shown });
  },

  finishJob: (kind, p) => {
    const finished = { ...get().finished, [`${kind}-${p.id}`]: { kind, p, at: Date.now() } as FinishedJob };
    const keys = Object.keys(finished);
    const series = { ...get().series };
    if (keys.length > FINISHED_KEPT) {
      // The oldest go, with the graph kept for them.
      for (const k of keys.sort((a, b) => finished[a].at - finished[b].at).slice(0, keys.length - FINISHED_KEPT)) {
        delete series[finished[k].p.id];
        delete finished[k];
      }
    }
    set({ finished, series });
    if (kind === "delete") get().dismissDelete(p.id);
    else get().dismissTransfer(p.id);
    // Nothing left to show: the window closes now, not after a delay.
    const s = get();
    if (!Object.keys(s.transfers).length && !Object.keys(s.deletes).length) set({ transfersOpen: false, transfersHidden: false });
  },

  // Opens on that job, whatever else is on screen; the running jobs' own window makes room.
  showFinished: (key) => set({ finishedPick: key, finishedOpen: true, transfersOpen: false, noticesOpen: false }),

  forgetFinished: (key) => {
    if (!key) return set({ finished: {}, finishedOpen: false });
    const finished = { ...get().finished };
    delete finished[key];
    set({ finished, ...(Object.keys(finished).length ? {} : { finishedOpen: false }) });
  },

  setColumns: (next, scope) => {
    const loc = activeLocation();
    const set_ = normalizeSet(next);
    if (scope === "all" || !loc || isAppLocation(loc) || !columnsPerFolder(get().settings)) {
      const folderViews = scope === "all" ? withoutColumns(get().folderViews) : get().folderViews;
      set({ columnSet: set_, folderViews });
      saveColumnSet(set_);
      if (scope === "all") saveViews(folderViews);
      return;
    }
    const folderViews = withView(get().folderViews, loc, { columns: set_ });
    set({ folderViews });
    saveViews(folderViews);
  },

  setSort: (sort) => {
    set({ sort });
    // With views kept per folder, the order belongs to this folder alone.
    const loc = activeLocation();
    if (loc && !isAppLocation(loc) && isPerFolder(get().settings, "sort")) {
      const folderViews = withView(get().folderViews, loc, { sort: isDefaultSort(sort, get().settings) ? null : sort });
      set({ folderViews });
      saveViews(folderViews);
      return;
    }
    // The order is kept for every folder and for the next start.
    if (adv<boolean>(get().settings, "files.rememberSort")) {
      const a = get().settings?.advanced;
      if (a?.["files.sortKey"] !== sort.key || a?.["files.sortAsc"] !== sort.asc) {
        get().updateSettings((st) => {
          st.advanced = { ...(st.advanced ?? {}), "files.sortKey": sort.key, "files.sortAsc": sort.asc };
        });
      }
    }
  },

  setFilter: (patch) => {
    const filter = patch ? { ...get().filter, ...patch } : NO_FILTER;
    set({ filter });
    const loc = activeLocation();
    if (loc && !isAppLocation(loc) && isPerFolder(get().settings, "filter")) {
      const folderViews = withView(get().folderViews, loc, { filter: isFiltering(filter) ? { ...filter, subfolders: false } : null });
      set({ folderViews });
      saveViews(folderViews);
      return;
    }
    // Kept for next time, unless "Use the same filter in every folder" is off.
    try {
      if (adv<boolean>(get().settings, "files.keepFilter")) localStorage.setItem("fast.filter", JSON.stringify({ ...filter, subfolders: false }));
      else localStorage.removeItem("fast.filter");
    } catch {
      /* storage can be unavailable; the filter then lasts until the app closes */
    }
  },

  setViewLevel: (level) => {
    const next = Math.max(0, Math.min(VIEW_LEVELS.length - 1, level));
    const wasMiller = adv<boolean>(get().settings, "view.miller");
    if (wasMiller) {
      get().updateSettings((s) => {
        s.advanced = { ...(s.advanced ?? {}), ["view.miller"]: false };
      });
    }
    if (isPerFolder(get().settings, "view")) {
      // This folder keeps its own view; one that is the same as the default is not stored.
      const loc = activeLocation();
      if (next !== get().folderView) set({ folderView: next });
      if (loc && !isAppLocation(loc)) {
        const folderViews = withView(get().folderViews, loc, { view: next === (get().settings?.appearance.viewLevel ?? 0) ? null : next });
        set({ folderViews });
        saveViews(folderViews);
      }
      return;
    }
    if (next === get().settings?.appearance.viewLevel) return;
    get().updateSettings((s) => void (s.appearance.viewLevel = next));
  },

  zoomView: (steps) => {
    const s = get();
    const now: ZoomState = { level: viewLevelOf(s.settings, s.folderView), details: adv<number>(s.settings, "view.zoomDetails"), list: adv<number>(s.settings, "view.zoomList") };
    const next = steps === 0 ? resetSize(now) : zoomBy(now, steps, VIEW_LEVELS.length - 1);
    if (next.details !== now.details || next.list !== now.list) {
      s.updateSettings((x) => {
        x.advanced["view.zoomDetails"] = next.details;
        x.advanced["view.zoomList"] = next.list;
      });
    }
    if (next.level !== now.level) get().setViewLevel(next.level);
  },

  refreshFrequent: () => {
    void api
      .frequentFolders(Math.min(60, adv<number>(get().settings, "files.frequentCount") + 10), frequentPolicy(get().settings))
      .then((frequent) => set({ frequent }))
      .catch(() => {});
  },

  pushUndo: (a) => {
    const limit = adv<number>(get().settings, "files.undoLimit");
    set({ undo: limit > 0 ? [...get().undo.slice(-(limit - 1)), a] : [], redo: [] });
  },

  startTransfer: async (sources, destDir, op) => {
    const s = get();
    if (!sources.length || !s.settings) return false;
    const snap = snapOf();
    const dis = [destDir, ...sources].map((p) => disconnectedDeviceForPath(p, snap)).find(Boolean);
    if (dis) {
      const msg = attributeDeviceError("The device is disconnected.", [destDir, ...sources], snap, op === "move" ? "move items" : "copy items");
      s.showToast(msg);
      s.notify("error", `Cannot ${op} — ${dis.name} is disconnected`, msg);
      return false;
    }
    // "Ask" is answered file by file while the transfer runs (see askAboutConflict), so
    // that files inside merged folders get asked about too, as in Windows.
    const conflict: Conflict = s.settings.transfer.conflict;
    const spec: TransferSpec = { sources, destDir, op, conflict, skipIdentical: adv<boolean>(s.settings, "transfers.skipIdentical") };
    // A job begun earlier that is still working on these folders goes first, so things happen
    // in the order they were asked for: this waits in line, shown with the other jobs, and
    // starts by itself when that job is over.
    // Pasting again while the same paste is already waiting would only make a second copy.
    const signature = `${op}|${destDir}|${sources.join("\n")}`;
    if ([...queuedSignatures.values()].includes(signature)) {
      s.showToast("That paste is already waiting for the earlier job to finish.");
      return true;
    }
    // This job is on record from this moment, so pastes asked for after it wait for it, even
    // while it is still waiting itself or being checked.
    const key = hold({ removes: op === "move" ? sources : [], writes: { dir: destDir, names: sources.map(baseName) } });
    const mySeq = seqOf(key) ?? 0;
    let qid = 0;
    let started = false;
    try {
      for (;;) {
        const blockers = jobsInTheWay(sources, destDir).filter((k) => k !== key && (seqOf(k) ?? 0) < mySeq);
        if (!blockers.length) break;
        if (!qid) {
          qid = ++queueSeq;
          queuedSignatures.set(qid, signature);
          const what = blockers.some((k) => k[0] === "d") ? "a delete" : "an earlier job";
          set({
            queuedJobs: { ...get().queuedJobs, [qid]: { title: `${op === "move" ? "Move" : "Copy"} ${describeItems(sources)} to ${baseName(destDir) || destDir}`, detail: `Waiting for ${what} on these folders to finish, then it starts by itself` } },
            transfersOpen: true,
          });
          s.showToast(`Waiting for ${what} on these folders to finish. The paste starts by itself.`);
        }
        await new Promise<void>((resolve) => {
          waiters.push({ ids: new Set(blockers), queue: qid, wake: resolve });
          wake();
        });
        if (!get().queuedJobs[qid]) return false; // taken out of the line
      }
      if (qid) {
        queuedSignatures.delete(qid);
        get().unqueue(qid);
        qid = 0;
      }
      if (isArchiveLoc(destDir)) {
        // Into an archive: from disk, from inside it (a move rearranges it) or from another archive.
        if (isRemote(destDir) || sources.some(isRemote)) {
          s.showToast("Copy items from a server to a folder on this computer first.");
          return false;
        }
        try {
          await api.archivePasteStart(sources, destDir, op === "move" ? "move" : "copy");
          started = true;
        } catch (e) {
          s.showToast(friendlyRemoteError(e, [...sources, destDir]));
        }
        return started;
      }
      if (sources.some(isArchiveLoc)) {
        // Out of an archive: unpacked into the folder; a file already there is handled by the
        // "When a file already exists" setting, like any other copy.
        // A move also takes the items out of the archive once they have arrived.
        if (isRemote(destDir) || !sources.every(isArchiveLoc)) {
          s.showToast("Copy items out of an archive into a folder on this computer first.");
          return false;
        }
        try {
          remoteJobs.set(await api.archiveCopyStart(sources, destDir, false, op === "move"), { op, destDir, sources });
          started = true;
        } catch (e) {
          s.showToast(friendlyRemoteError(e, [...sources, destDir]));
        }
        return started;
      }
      if (isRemote(destDir) || isRemote(sources[0])) {
        // To or from a server: its own job (no administrator route, no undo).
        try {
          remoteJobs.set(await api.remoteCopyStart(sources, destDir, op === "move"), { op, destDir, sources });
          started = true;
        } catch (e) {
          s.showToast(friendlyRemoteError(e, [...sources, destDir], op === "move" ? "move items" : "copy items"));
        }
        return started;
      }
      // Something shows the moment it is asked for, not when the first progress arrives.
      const startId = ++queueSeq;
      set({ startingJobs: { ...get().startingJobs, [startId]: { title: `${op === "move" ? "Moving" : "Copying"} ${describeItems(sources)} to ${baseName(destDir) || destDir}` } } });
      const clearStarting = (id?: number) => stopStarting(startId, id);
      try {
        const job: Job = { kind: "transfer", spec };
        const mode = await guardAccess(job, `${op === "move" ? "Moving" : "Copying"} to ${baseName(destDir)}`);
        if (mode === "cancel") {
          stopStarting(startId);
          return false;
        }
        const id = mode === "elevated" ? await api.elevatedStart(job) : await api.transferStart(spec);
        clearStarting(id);
        started = true;
        set({ specs: { ...get().specs, [id]: spec } });
        inFlight.set(`t${id}`, { removes: op === "move" ? sources : [], writes: { dir: destDir, names: sources.map(baseName) }, seq: mySeq });
        wake();
        const landed = sources.map((src) => ({ from: src, to: joinPath(destDir, baseName(src)) }));
        get().pushUndo(op === "move" ? { kind: "move", pairs: landed } : { kind: "copy", created: landed.map((l) => l.to) });
      } catch (e) {
        stopStarting(startId);
        s.showToast(friendlyRemoteError(e, [...sources, destDir], op === "move" ? "move items" : "copy items"));
      }
      return started;
    } finally {
      if (qid) {
        queuedSignatures.delete(qid);
        get().unqueue(qid);
      }
      release(key);
    }
  },

  notify: (kind, title, detail, more) => {
    const settings = get().settings;
    // An important notice (a crash report) shows even when notices are off or kept in the bell.
    const important = !!more?.important;
    if (!settings || (!important && !adv<boolean>(settings, "notify.enabled"))) return;
    const id = nextNoticeId++;
    const bell = adv<string>(settings, "notify.mode") === "bell" && !important;
    const keep = Math.max(5, adv<number>(settings, "notify.keep"));
    const maxPopups = adv<number>(settings, "notify.maxPopups");
    const { seconds, important: _i, ...rest } = more ?? {};
    const notice: Notice = { id, kind, title, detail, at: Date.now(), popup: !bell, ...rest };
    const capped = capPopupNotices([...get().notices, notice].slice(-keep), maxPopups);
    for (const demoted of capped.demotedIds) {
      const t = noticeTimers.get(demoted);
      if (t !== undefined) {
        clearTimeout(t);
        noticeTimers.delete(demoted);
      }
    }
    set({
      notices: capped.notices,
      unreadNotices: get().noticesOpen ? 0 : get().unreadNotices + 1,
    });
    if (adv<boolean>(settings, "notify.sound")) beep();
    if (!bell) {
      const ms = noticeTimeoutMs(adv<number>(settings, "notify.seconds"), seconds);
      const timer = setTimeout(() => {
        noticeTimers.delete(id);
        get().dismissNotice(id);
      }, ms);
      noticeTimers.set(id, timer);
    }
  },

  /** Hide a pop-up; with `forget` also remove it from the list. */
  dismissNotice: (id, forget = false) => {
    const timer = noticeTimers.get(id);
    if (timer !== undefined) {
      clearTimeout(timer);
      noticeTimers.delete(id);
    }
    set({ notices: forget ? get().notices.filter((n) => n.id !== id) : get().notices.map((n) => (n.id === id ? { ...n, popup: false } : n)) });
  },

  clearNotices: () => {
    for (const timer of noticeTimers.values()) clearTimeout(timer);
    noticeTimers.clear();
    set({ notices: [], unreadNotices: 0 });
  },

  trimMemory: (mode) => {
    if (mode === "all") {
      clearInstantListingCache();
      clearSessionSizes();
      clearFolderFillCache();
      forgetSniffed();
    } else {
      trimInstantListingCache(16);
    }
    const s = get();
    const open = new Set(s.tabs.map((t) => dirKey(t.location)));
    const nextDirVersion: Record<string, number> = {};
    for (const [k, v] of Object.entries(s.dirVersion)) {
      if (open.has(k)) nextDirVersion[k] = v;
    }
    const nextDirForceVersion: Record<string, number> = {};
    for (const [k, v] of Object.entries(s.dirForceVersion)) {
      if (open.has(k)) nextDirForceVersion[k] = v;
    }
    const nextDirPatch: Record<string, { listing: Listing; seq: number }> = {};
    for (const [k, v] of Object.entries(s.dirPatch)) {
      if (open.has(k)) nextDirPatch[k] = v;
    }
    const nextSeries: Record<number, Sample[]> = {};
    for (const [idStr, samples] of Object.entries(s.series)) {
      const id = Number(idStr);
      if (id in s.transfers || id in s.deletes) nextSeries[id] = samples;
    }
    const nextSpecs: Record<number, TransferSpec> = {};
    for (const [idStr, spec] of Object.entries(s.specs)) {
      const id = Number(idStr);
      if (id in s.transfers || id in s.deletes) nextSpecs[id] = spec;
    }
    const nextShown: Record<number, number> = {};
    for (const [idStr, pct] of Object.entries(s.shown)) {
      const id = Number(idStr);
      if (id in s.transfers || id in s.deletes) nextShown[id] = pct;
    }
    if (mode === "all") {
      const keys = Object.keys(s.finished);
      const keepKeys = keys.slice(-5);
      const nextFinished: Record<string, FinishedJob> = {};
      for (const k of keepKeys) nextFinished[k] = s.finished[k];
      set({
        dirVersion: nextDirVersion,
        dirForceVersion: nextDirForceVersion,
        dirPatch: nextDirPatch,
        series: nextSeries,
        specs: nextSpecs,
        shown: nextShown,
        finished: nextFinished,
      });
    } else {
      set({
        dirVersion: nextDirVersion,
        dirForceVersion: nextDirForceVersion,
        dirPatch: nextDirPatch,
        series: nextSeries,
        specs: nextSpecs,
        shown: nextShown,
      });
    }
  },

  showToast: (toast) => {
    set({ toast });
    clearTimeout(toastTimer);
    const secs = adv<number>(get().settings, "notify.seconds");
    toastTimer = setTimeout(() => set({ toast: null }), toastTimeoutMs(secs, looksLikeError(toast)));
  },
  openActivityLog: () => {
    set({ settingsSection: "Logs", toast: null, noticesOpen: false });
    get().openSettings();
  },
}));

function step(delta: number) {
  const { tabs, activeTab } = useStore.getState();
  useStore.setState({
    tabs: tabs.map((t) => {
      if (t.id !== activeTab) return t;
      const i = t.historyIndex + delta;
      if (i < 0 || i >= t.history.length) return t;
      return { ...t, historyIndex: i, location: t.history[i] };
    }),
    selection: [],
  });
  persist();
}

function pruneGroups() {
  const { tabs, groups } = useStore.getState();
  const used = new Set(tabs.map((t) => t.groupId));
  if (groups.some((g) => !used.has(g.id))) useStore.setState({ groups: groups.filter((g) => used.has(g.id)) });
}

/** Save tabs, pins and recents shortly after they change. */
/** True once the window was drawn from the saved copy and the backend has not answered yet. */
let booted = false;
/** The tabs as drawn from the saved copy, to tell whether the person changed them before the backend answered. */
let bootTabs = "";

/** The state a start-up needs, from the settings, the saved session and the facts about this computer. */
function startState(settings: Settings, session: Session, info: AppInfo, isSecondary: boolean, opened?: string, launchFolder?: string) {
  const start = settings.general.startPage === "thisPc" ? THIS_PC : HOME;
  let tabs = isSecondary ? [makeTab(opened ?? start)] : settings.general.restoreSession ? session.tabs : [];
  // Started for particular folders without tabs to restore: show just those.
  if (!tabs.length) tabs = [makeTab(launchFolder ?? start)];
  const activeTab = tabs.some((t) => t.id === session.activeTab) ? session.activeTab! : tabs[0].id;
  // The filter from last time, when filters are kept.
  let savedFilter: FilterState | null = null;
  try {
    const raw = adv<boolean>(settings, "files.keepFilter") ? localStorage.getItem("fast.filter") : null;
    const parsed = raw ? (JSON.parse(raw) as Partial<FilterState>) : null;
    if (parsed && typeof parsed === "object") savedFilter = { ...NO_FILTER, ...parsed, subfolders: false };
  } catch {
    savedFilter = null;
  }
  return {
    ...(savedFilter ? { filter: savedFilter } : {}),
    ready: true,
    isSecondary,
    settings,
    info,
    budget: info.budget,
    indexStatus: info.index,
    tabs,
    groups: !isSecondary && settings.general.restoreSession ? session.groups : [],
    activeTab,
    pins: session.pins ?? [],
    recent: session.recent,
    searches: session.searches ?? [],
    sort: adv<boolean>(settings, "files.rememberSort")
      ? { key: adv<string>(settings, "files.sortKey") as SortKey, asc: adv<boolean>(settings, "files.sortAsc") }
      : useStore.getState().sort,
    // The list from the previous run paints immediately; live data follows.
    drives: session.drives,
  };
}

let watching = false;
/** Keep the saved first screen up to date as the window changes. */
function watchBoot() {
  if (watching || secondary) return;
  watching = true;
  const snapshot = (): Boot | null => {
    const s = useStore.getState();
    if (!s.settings || !s.info || s.isSecondary || !s.settings.general.restoreSession || adv<boolean>(s.settings, "startup.instant") === false) return null;
    const session: Session = { tabs: s.tabs, groups: s.groups, activeTab: s.activeTab, pins: s.pins, recent: s.recent, searches: s.searches, drives: s.drives };
    return { settings: s.settings, session, info: s.info, places: s.places, servers: s.servers };
  };
  useStore.subscribe((s, prev) => {
    if (s.settings !== prev.settings || s.tabs !== prev.tabs || s.groups !== prev.groups || s.activeTab !== prev.activeTab || s.pins !== prev.pins || s.recent !== prev.recent || s.drives !== prev.drives || s.places !== prev.places || s.servers !== prev.servers || s.info !== prev.info) {
      writeBoot(snapshot);
    }
  });
  window.addEventListener("pagehide", flushBoot);
  document.addEventListener("visibilitychange", () => document.hidden && flushBoot());
  writeBoot(snapshot, 500);
}

/** True in windows made by dragging a tab out of another. */
let secondary = false;
/** Where in the main window's tab bar a detached tab came from. */
/** True in the separate transfers window, which only shows progress. */
let detachedView = false;

function persist() {
  if (secondary) return;
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    const s = useStore.getState();
    const session: Session = {
      tabs: s.tabs,
      groups: s.groups,
      activeTab: s.activeTab,
      pins: s.pins,
      recent: s.recent,
      searches: s.searches,
      drives: [],
    };
    void api.saveSession(session).catch(() => {});
  }, 400);
}

export function tabTitle(location: string): string {
  const os = useStore.getState().info?.os;
  const l = parseLocation(location);
  switch (l.kind) {
    case "home":
      return "Home";
    case "thispc":
      return thisPcLabel(os);
    case "trash":
      return trashLabel(os);
    case "search":
      return `Search: ${l.query}`;
    case "analyze":
      return `Disk usage: ${baseName(l.path)}`;
    case "clear":
      return "Smart Clear";
    default:
      return baseName(l.path);
  }
}

export function thisPcLabel(os: string | undefined): string {
  return os === "windows" ? "This PC" : os === "macos" ? "This Mac" : "This Computer";
}

const askedConflicts = new Set<string>();
/** When each running job last made its destination folder re-read. */
const lastDestRefresh: Record<number, number> = {};

/** "This file already exists": Replace, Skip, Keep both, each for this file or for all that follow. */
// A job can ask before the call that started it has answered with its number: ask as soon as the job is ours.
onJobClaimed((id) => {
  const st = useStore.getState();
  if (detachedView) return;
  const t = st.transfers[id];
  if (t?.conflict) void askAboutConflict(id, t.conflict, st.dialog == null);
  const d = st.deletes[id];
  if (d?.conflict && d.phase === "running") void askAboutConflict(id, d.conflict, st.dialog == null);
});

async function askAboutConflict(id: number, c: ConflictInfo, canShow: boolean) {
  const key = `${id}:${c.number}`;
  if (askedConflicts.has(key) || !canShow) return; // asked already, or another dialog is open: the next progress update retries
  askedConflicts.add(key);
  const line = (label: string, size: number, at: number | null) => `${label}: ${formatSize(size)}${at ? `, changed ${formatDate(at * 1000)}` : ""}`;
  const diff = sizeDiffLabel(c.srcSize, c.dstSize);
  const newer = c.srcModified != null && c.dstModified != null ? (c.srcModified > c.dstModified ? "newer" : c.srcModified < c.dstModified ? "older" : "same time") : "";
  const tags = [diff?.label, newer].filter(Boolean).join(", ");
  const answer = await ask({
    title: `"${c.name}" already exists here`,
    message: `${line("Already here", c.dstSize, c.dstModified)}\n${line("Coming in", c.srcSize, c.srcModified)}${tags ? ` (${tags})` : ""}\n\n${c.dst}`,
    compare: { name: c.name, here: { path: c.dst, size: c.dstSize, modified: c.dstModified }, incoming: { path: c.src, size: c.srcSize, modified: c.srcModified } },
    buttons: [
      { id: "replace", label: "Replace", primary: true },
      { id: "replaceAll", label: "Replace all" },
      { id: "skip", label: "Skip" },
      { id: "skipAll", label: "Skip all" },
      { id: "keepBoth", label: "Keep both" },
      { id: "cancel", label: "Cancel transfer" },
    ],
  });
  const b = answer?.button ?? "cancel";
  try {
    if (b === "cancel") {
      // A transfer, or a job on the same card (copying out of an archive).
      if (useStore.getState().deletes[id]) await api.deleteControl(id, "cancel");
      else await api.transferControl(id, "cancel");
    }
    else await api.transferResolve(id, b.replace("All", "") as "skip" | "replace" | "keepBoth", b.endsWith("All"));
  } catch {
    /* the transfer ended while the question was open */
  }
}

/** The password asked for before deleting for good, when that option is on. True when the delete may go ahead:
 * the option is off, or the right password was typed. With the option on but no password set yet, nothing is
 * deleted for good and the person is told where to set one. */
export async function confirmDeletePassword(what = "this"): Promise<boolean> {
  const s = useStore.getState();
  if (!s.settings || !adv<boolean>(s.settings, "files.deletePassword")) return true;
  let has = false;
  try {
    has = await api.deleteGuardStatus();
  } catch {
    has = false;
  }
  if (!has) {
    s.showToast("Deleting for good needs a password, and none is set. Set one in Settings > Privacy and locks.");
    return false;
  }
  for (let tries = 0; tries < 5; tries++) {
    const r = await ask({
      title: "Password needed",
      message: `Type the password to delete ${what} for good.`,
      secret: { label: "Password" },
      buttons: [
        { id: "ok", label: "Delete", primary: true, danger: true },
        { id: "cancel", label: "Cancel" },
      ],
    });
    if (!r || r.button !== "ok") return false;
    try {
      if (await api.deleteGuardCheck(r.secret)) return true;
    } catch (e) {
      useStore.getState().showToast(String(e));
      return false;
    }
    useStore.getState().showToast("That is not the right password.");
  }
  return false;
}

/** Show a modal with buttons; resolves with the chosen button or null. */
export function ask(req: Omit<DialogRequest, "resolve">): Promise<{ button: string; input: string; selected: string; secret: string } | null> {
  return new Promise((resolve) => {
    useStore.setState({
      dialog: {
        ...req,
        resolve: (r) => {
          useStore.setState({ dialog: null });
          resolve(r);
        },
      },
    });
  });
}

export async function promptText(title: string, initial: string): Promise<string | null> {
  const r = await ask({
    title,
    input: initial,
    buttons: [
      { id: "ok", label: "OK", primary: true },
      { id: "cancel", label: "Cancel" },
    ],
  });
  return r && r.button === "ok" && r.input.trim() ? r.input.trim() : null;
}

/** Folder views, from the most detail to the biggest icons. */
/** Things the bars around the folder view ask it to do. The last six are used by the phone layout. */
export type FolderCommand = "selectAll" | "selectNone" | "invert" | "selectGroup" | "deselectGroup" | "restoreSelection" | "rename" | "select" | "newFolder" | "newFile" | "paste" | "refresh" | "menu" | "open" | "quickLook";

export const VIEW_LEVELS = ["details", "list", "small", "medium", "large", "xl"] as const;
export type ViewLevel = (typeof VIEW_LEVELS)[number];
/** Thumbnail edge in pixels for each icon level (Windows uses 48/96/256). */
export const ICON_PX: Record<string, number> = { small: 32, medium: 64, large: 112, xl: 200 };

// ---------------------------------------------------------------------------
// Administrator rights
// ---------------------------------------------------------------------------

const finishedJobs = new Map<number, JobFinished>();
const waiting = new Map<number, (f: JobFinished) => void>();

export function onJobFinished(f: JobFinished) {
  const resolve = waiting.get(f.id);
  if (resolve) {
    waiting.delete(f.id);
    resolve(f);
  } else finishedJobs.set(f.id, f);
  const { showToast } = useStore.getState();
  if (f.declined) showToast("Not run: administrator permission was not granted.");
  else if (!f.ok && f.error) showToast(f.error);
}

/** Resolves when an elevated job reports back (used for rename and create). */
export function jobResult(id: number): Promise<JobFinished> {
  const done = finishedJobs.get(id);
  if (done) {
    finishedJobs.delete(id);
    return Promise.resolve(done);
  }
  return new Promise((resolve) => waiting.set(id, resolve));
}

/**
 * Ask the backend whether the current user would be refused. If so, explain
 * and ask first: the operating system's own prompt (UAC, polkit, macOS
 * password) follows only when the person agrees, and nothing runs otherwise.
 * "normal" means run it as usual, "elevated" means start it through the
 * elevated route, "cancel" means do nothing.
 */
export async function guardAccess(job: Job, what: string): Promise<"normal" | "elevated" | "cancel"> {
  if (!adv<boolean>(useStore.getState().settings, "ops.checkAccess")) return "normal";
  const check = await api.checkAccess(job).catch(() => ({ needsElevation: false, becomesPermanent: false }));
  if (!check.needsElevation) return "normal";
  const os = useStore.getState().info?.os;
  const prompt = os === "windows" ? "Windows will ask you to confirm" : os === "macos" ? "macOS will ask for your password" : "You will be asked for your password";
  const r = await ask({
    title: "Administrator permission needed",
    message:
      `${what} needs administrator rights. ${prompt} before anything happens; if you decline, nothing is changed.` +
      (check.becomesPermanent ? "\n\nAs administrator, deleted items cannot go to the Recycle Bin/Trash and will be deleted permanently." : ""),
    buttons: [
      { id: "ok", label: "Continue as administrator", primary: true, danger: check.becomesPermanent },
      { id: "cancel", label: "Cancel" },
    ],
  });
  return r?.button === "ok" ? "elevated" : "cancel";
}

/** Run a job as administrator after the person has agreed; waits for its result. */
export async function runElevated(job: Job): Promise<JobFinished> {
  const id = await api.elevatedStart(job);
  return jobResult(id);
}

/** Run the failed items of a transfer again, and only those: each goes to the folder it was headed for. */
export async function retryFailedItems(p: Progress, spec?: TransferSpec): Promise<boolean> {
  const groups = failedGroups(p.errors, spec);
  if (!groups.length) return false;
  const s = useStore.getState();
  for (const g of groups) {
    // What failed may have left a half-written file behind: the new copy replaces it.
    const job: Job = { kind: "transfer", spec: { sources: g.sources, destDir: g.destDir, op: p.op === "move" ? "move" : "copy", conflict: "overwrite", skipIdentical: false } };
    try {
      const mode = await guardAccess(job, `Retrying ${describeItems(g.sources)}`);
      if (mode === "cancel") return false;
      const id = mode === "elevated" ? await api.elevatedStart(job) : await api.transferStart(job.spec);
      useStore.setState({ specs: { ...useStore.getState().specs, [id]: job.spec } });
    } catch (e) {
      s.showToast(String(e));
      return false;
    }
  }
  return true;
}

/** Retry a transfer that failed for lack of permission. */
export async function retryTransferAsAdmin(spec: TransferSpec): Promise<void> {
  const job: Job = { kind: "transfer", spec: { ...spec, conflict: "skip" } };
  const mode = await guardAccess(job, "Finishing this transfer");
  if (mode === "cancel") return;
  try {
    if (mode === "elevated") await api.elevatedStart(job);
    else await api.transferStart(job.spec);
  } catch (e) {
    useStore.getState().showToast(String(e));
  }
}

// ---------------------------------------------------------------------------
// File operations the UI shares
// ---------------------------------------------------------------------------

/** Delete with the user's confirmation and trash preferences applied. */
/**
 * Open a file with the system's default program. When there is none, ask which
 * program to use, the way the person chose in Settings: this app's own chooser,
 * the system's (Windows), or just a message.
 */
export async function openSshFile(path: string, mode: "auto" | "terminal" | "vscode" | "copy" = "auto"): Promise<void> {
  const { showToast, settings } = useStore.getState();
  if (mode === "copy") {
    api.remoteCopyStart([path], "", false, true).catch((err) => showToast(String(err)));
    return;
  }
  if (mode === "terminal") {
    const { useTerminal } = await import("./terminal/state");
    await useTerminal.getState().openFileInSsh(path);
    return;
  }
  if (mode === "vscode") {
    try {
      await api.remoteOpenVscode(path);
      return;
    } catch (e) {
      const msg = String(e);
      if (msg.includes("vscode-not-found")) {
        if (isSshLoc(path)) {
          showToast("Visual Studio Code was not found; opening with nano in the SSH terminal.");
          const { useTerminal } = await import("./terminal/state");
          await useTerminal.getState().openFileInSsh(path);
          return;
        }
        showToast("Visual Studio Code was not found on this computer.");
        return;
      }
      showToast(msg);
      return;
    }
  }
  const pref = adv<string>(settings, "files.sshTextOpen");
  if (pref === "copy") {
    return openSshFile(path, "copy");
  }
  const hint = classifyRemoteFile(baseName(path));
  let isText = hint === "text";
  if (hint === "unknown") {
    isText = await api.remoteIsText(path).catch(() => false);
  }
  if (!isText) {
    return openSshFile(path, "copy");
  }
  return openSshFile(path, pref === "vscode" ? "vscode" : "terminal");
}

export async function openFile(path: string): Promise<void> {
  // Choosing a file for a form: opening it picks it instead.
  const picking = useStore.getState().picker;
  if (picking) return picking.done(path);
  const { showToast, chooseApp, info } = useStore.getState();
  if (isSshLoc(path)) {
    return openSshFile(path, "auto");
  }
  if (isRemote(path)) {
    const dis = disconnectedDeviceForPath(path, snapOf());
    if (dis) {
      showToast(friendlyRemoteError("The device is disconnected.", [path], "open this file"));
      return;
    }
    api.remoteCopyStart([path], "", false, true).catch((err) => showToast(friendlyRemoteError(err, [path], "open this file")));
    return;
  }
  if (isArchiveLoc(path)) {
    api.archiveCopyStart([path], "", true).catch((err) => showToast(friendlyRemoteError(err, [path], "open this file")));
    return;
  }
  if (isMobileOs(info?.os)) {
    // A phone opens files through its own "open with" sheet; the app only hands the file over.
    const said = openOutside(path);
    if (said === "") return;
    if (said) return showToast(said);
    return void useStore.setState({ viewing: path });
  }
  try {
    const used = await api.openItem(path);
    if (used) showToast(`No app was set for this file, so it was opened with ${used}. Right-click and choose Open with to pick another.`);
    return;
  } catch (e) {
    const text = String(e);
    if (!text.startsWith("no-handler:")) return showToast(friendlyRemoteError(text, [path], "open this item"));
    const reason = text.slice("no-handler:".length);
    const how = adv<string>(useStore.getState().settings, "files.noAppAction");
    if (how === "message") return showToast(`${reason} Right-click the file and choose Open with.`);
    if (how === "system") {
      try {
        await api.openSystemChooser(path);
        return;
      } catch {
        // This system has no chooser of its own: use ours.
      }
    }
    chooseApp(path, reason);
  }
}

export async function deletePaths(paths: string[], forcePermanent = false): Promise<boolean> {
  const s = useStore.getState();
  if (!paths.length || !s.settings) return false;
  if (paths.some((p) => insideArchive(p))) {
    const what = paths.length === 1 ? `"${baseName(paths[0])}"` : `${paths.length} items`;
    const r = await ask({
      title: `Delete ${what} from the archive?`,
      message: "Items deleted from an archive do not go to the Trash. This cannot be undone.",
      buttons: [
        { id: "ok", label: "Delete", primary: true, danger: true },
        { id: "cancel", label: "Cancel" },
      ],
    });
    if (!r || r.button !== "ok") return false;
    if (!(await confirmDeletePassword(what))) return false;
    try {
      await api.archiveDelete(paths);
      s.notify("delete", `Deleted ${what} from the archive`);
      refreshArchiveTabs();
      return true;
    } catch (e) {
      s.showToast(String(e));
      return false;
    }
  }
  if (isRemote(paths[0])) return deleteOnServer(paths);
  // A phone has no recycle bin the app can use, so deleting there is always for good (and always asks).
  const always = !s.settings.general.deleteToTrash;
  const permanent = forcePermanent || always || isMobileOs(s.info?.os);
  const forced = adv<number>(s.settings, "files.confirmDeleteOver");
  // Deleting for good because the person chose to always do so follows "Ask before deleting"; a one-off Shift+Delete, and a phone, always ask.
  const mustAsk = forcePermanent || isMobileOs(s.info?.os);
  if (s.settings.general.confirmDelete || mustAsk || (forced > 0 && paths.length >= forced)) {
    const what = paths.length === 1 ? `"${baseName(paths[0])}"` : `${paths.length} items`;
    const r = await ask({
      title: permanent ? `Permanently delete ${what}?` : `Move ${what} to the ${s.info?.os === "windows" ? "Recycle Bin" : "Trash"}?`,
      message: permanent ? "This cannot be undone." : undefined,
      buttons: [
        { id: "ok", label: "Delete", primary: true, danger: permanent },
        { id: "cancel", label: "Cancel" },
      ],
    });
    if (!r || r.button !== "ok") return false;
  }
  if (permanent && !(await confirmDeletePassword(paths.length === 1 ? `"${baseName(paths[0])}"` : `${paths.length} items`))) return false;
  // From now on a paste into these folders waits for this delete, even while the access check
  // below is still running and the delete has no id yet.
  const held = hold({ removes: paths });
  // The card is there the moment it is asked for.
  const startId = ++queueSeq;
  useStore.setState({ startingJobs: { ...useStore.getState().startingJobs, [startId]: { title: `${permanent ? "Deleting" : "Moving to the bin:"} ${describeItems(paths)}` } } });
  const clearStarting = (id: number) => stopStarting(startId, id);
  try {
    const job: Job = { kind: "delete", paths, permanent };
    const mode = await guardAccess(job, "Deleting these items");
    if (mode === "cancel") {
      stopStarting(startId);
      return false;
    }
    if (mode === "elevated") {
      const id = await api.elevatedStart(job);
      clearStarting(id);
      deletedFrom.set(id, paths);
      inFlight.set(`d${id}`, { removes: paths, seq: seqOf(held) });
    } else {
      const id = await api.deleteStart(paths, permanent);
      clearStarting(id);
      if (!permanent) trashedBy.set(id, paths);
      deletedFrom.set(id, paths);
      inFlight.set(`d${id}`, { removes: paths, seq: seqOf(held) });
    }
    return true;
  } catch (e) {
    stopStarting(startId);
    s.showToast(String(e));
    return false;
  } finally {
    release(held);
  }
}

export async function renamePath(path: string, newName: string): Promise<string | null> {
  const { showToast, pushUndo } = useStore.getState();
  if (insideArchive(path)) {
    try {
      const made = await api.archiveRename(path, newName);
      replaceSelectionPath(path, made);
      useStore.getState().notify("rename", `Renamed "${baseName(path)}"`, `to "${baseName(made)}"`, { facts: [["Action", "Rename"], ["From", baseName(path)], ["To", baseName(made)], ["Location", parentPath(made) ?? ""]] });
      refreshArchiveTabs();
      return made;
    } catch (e) {
      showToast(String(e));
      return null;
    }
  }
  if (isRemote(path)) {
    try {
      const made = await api.remoteRename(path, newName);
      replaceSelectionPath(path, made);
      useStore.getState().notify("rename", `Renamed "${baseName(path)}"`, `to "${baseName(made)}"`, { facts: [["Action", "Rename"], ["From", baseName(path)], ["To", baseName(made)], ["Location", parentPath(made) ?? ""]] });
      refreshRemoteTabs(true);
      return made;
    } catch (e) {
      showToast(friendlyRemoteError(e, [path], "rename item"));
      return null;
    }
  }
  try {
    const job: Job = { kind: "rename", path, newName };
    const mode = await guardAccess(job, `Renaming "${baseName(path)}"`);
    if (mode === "cancel") return null;
    let made: string | null;
    if (mode === "elevated") {
      const r = await runElevated(job);
      made = r.ok ? r.path : null;
    } else made = await api.renameItem(path, newName);
    if (made) {
      const target = made;
      const dirs = [...new Set([parentPath(path) ?? "", parentPath(target) ?? ""].filter(Boolean))];
      replaceSelectionPath(path, target);
      patchCachedDir((l) => patchListingRename(l, path, target), dirs);
      useStore.getState().bumpDirs(dirs);
      pushUndo({ kind: "rename", from: path, to: target });
      useStore.getState().notify("rename", `Renamed "${baseName(path)}"`, `to "${baseName(target)}"`, { facts: [["Action", "Rename"], ["From", baseName(path)], ["To", baseName(target)], ["Location", parentPath(target) ?? ""]] });
    }
    return made;
  } catch (e) {
    const message = String(e);
    if (message.startsWith("rename-refused:")) return renameByCopy(path, newName, message.slice("rename-refused:".length).trim());
    showToast(friendlyRemoteError(message, [path], "rename item"));
    return null;
  }
}

/** Where each "rename by copying" job started from, to be able to undo it. */
const renameCopies = new Map<number, string>();

/**
 * The server would not rename a file it can read (seen on pooled shares that keep a file on another disk than
 * its folder). Writing a copy under the new name and removing the original works where the rename does not.
 * Asked first by default, since it moves the whole file; the setting can make it automatic or turn it off.
 */
async function renameByCopy(path: string, newName: string, reason: string): Promise<null> {
  const { showToast } = useStore.getState();
  const mode = adv<string>(useStore.getState().settings, "files.renameByCopy");
  if (mode === "never") {
    showToast(`The server would not rename this file: ${reason}. Settings > Advanced can turn on renaming it by copying.`);
    return null;
  }
  if (mode !== "always") {
    const answer = await ask({
      title: "The server would not rename this file",
      message: `${reason}\n\nThis happens on some combined or cached shares. I can rename it by copying it under the new name and then removing the original, which is what moving it out, renaming it and putting it back does. The whole file is copied, so a big file takes a while, and you can cancel it from the task list.`,
      buttons: [
        { id: "copy", label: "Rename by copying", primary: true },
        { id: "always", label: "Always rename by copying" },
        { id: "cancel", label: "Cancel" },
      ],
    });
    if (!answer || answer.button === "cancel") return null;
    if (answer.button === "always") useStore.getState().updateSettings((x) => void (x.advanced["files.renameByCopy"] = "always"));
  }
  try {
    renameCopies.set(await api.renameByCopy(path, newName), path);
  } catch (e) {
    showToast(String(e));
  }
  return null;
}

export async function createPath(dir: string, name: string, folder: boolean): Promise<string | null> {
  const { showToast, pushUndo } = useStore.getState();
  if (insideArchive(dir)) {
    try {
      const made = await api.archiveCreate(dir, name, folder);
      useStore.getState().notify("create", `Created ${folder ? "folder" : "file"} "${baseName(made)}"`, undefined, { facts: [["Action", "Create"], ["Name", baseName(made)], ["Location", parentPath(made) ?? ""]] });
      refreshArchiveTabs();
      return made;
    } catch (e) {
      showToast(String(e));
      return null;
    }
  }
  if (isRemote(dir)) {
    try {
      const made = await (folder ? api.remoteMkdir(dir, name) : api.remoteCreateFile(dir, name));
      useStore.getState().notify("create", `Created ${folder ? "folder" : "file"} "${baseName(made)}"`, undefined, { facts: [["Action", "Create"], ["Name", baseName(made)], ["Location", parentPath(made) ?? ""]] });
      refreshRemoteTabs();
      return made;
    } catch (e) {
      showToast(friendlyRemoteError(e, [dir], `create ${folder ? "folder" : "file"}`));
      return null;
    }
  }
  try {
    const job: Job = { kind: "create", dir, name, folder };
    const mode = await guardAccess(job, `Creating "${name}" here`);
    if (mode === "cancel") return null;
    let made: string | null;
    if (mode === "elevated") {
      const r = await runElevated(job);
      made = r.ok ? r.path : null;
    } else made = await api.createItem(dir, name, folder);
    if (made) {
      const target = made;
      patchCachedDir((l) => patchListingAdd(l, target, folder), [dir]);
      useStore.getState().bumpDirs([dir]);
      pushUndo({ kind: "create", path: target });
      useStore.getState().notify("create", `Created ${folder ? "folder" : "file"} "${baseName(target)}"`, undefined, { facts: [["Action", "Create"], ["Name", baseName(target)], ["Location", parentPath(target) ?? ""]] });
    }
    return made;
  } catch (e) {
    showToast(friendlyRemoteError(e, [dir], `create ${folder ? "folder" : "file"}`));
    return null;
  }
}

/** The OS properties window when there is one; otherwise the app's own. */
export async function showProperties(paths: string[]): Promise<void> {
  if (!paths.length) return;
  const native = await api.showProperties(paths).catch(() => false);
  if (!native) useStore.setState({ properties: paths });
}

/** Open the light read-only Permissions dialog for one file or folder. */
export function showPermissions(path: string): void {
  if (!path) return;
  useStore.setState({ permissionsFor: path });
}

const ACTION_NAME = { rename: "rename", renameMany: "rename", create: "create", copy: "copy", move: "move", trash: "delete" } as const;

/** Update cached `dirPatch` entries silently so open or recently updated folders reflect changes immediately. */
function patchCachedDir(transform: (listing: Listing) => Listing, dirs: string[]): void {
  const state = useStore.getState();
  for (const d of dirs) {
    patchInstantListing(d, transform);
    const key = dirKey(d);
    const existing = key ? state.dirPatch[key] : undefined;
    if (!existing) continue;
    const updated = transform(existing.listing);
    if (updated !== existing.listing) state.applyDirUpdate(updated);
  }
}

function replaceSelectionPath(oldPath: string, newPath: string): void {
  renameSelectedPath(oldPath, newPath, parentPath, baseName);
  const s = useStore.getState();
  const continuous = s.settings?.advanced?.["files.selectionMode"] === "continuous";
  if (continuous) {
    useStore.setState({ selection: getAllSelectedPaths(joinPath) });
    return;
  }
  const targetKey = dirKey(oldPath);
  if (s.selection.some((p) => dirKey(p) === targetKey)) {
    useStore.setState({ selection: s.selection.map((p) => (dirKey(p) === targetKey ? newPath : p)) });
  }
}

/** Do the opposite of an action (`undo`), or do it again (`redo`). Throws when it cannot. */
async function reverse(action: UndoAction, direction: "undo" | "redo"): Promise<void> {
  const undoing = direction === "undo";
  const st = useStore.getState();
  switch (action.kind) {
    case "rename": {
      const [from, to] = undoing ? [action.to, action.from] : [action.from, action.to];
      await api.renameItem(from, baseName(to));
      replaceSelectionPath(from, to);
      const dirs = [parentOf(from), parentOf(to)];
      patchCachedDir((l) => patchListingRename(l, from, to), dirs);
      st.bumpDirs(dirs);
      break;
    }
    case "renameMany": {
      const to = (p: { from: string; to: string }) => (undoing ? p : { from: p.to, to: p.from });
      const pairs = action.pairs.map(to);
      await applyRenames(parentOf(pairs[0].from), pairs.map((p) => ({ from: baseName(p.from), to: baseName(p.to), changed: true, problem: null })), false);
      break;
    }
    case "create": {
      await (undoing ? api.trashPaths([action.path]) : restoreFromTrash([action.path]));
      if (undoing) st.pruneSelection([action.path]);
      st.bumpDirs([parentOf(action.path)]);
      break;
    }
    case "copy": {
      await (undoing ? api.trashPaths(action.created) : restoreFromTrash(action.created));
      if (undoing) st.pruneSelection(action.created);
      st.bumpDirs([...new Set(action.created.map(parentOf))]);
      break;
    }
    case "trash": {
      await (undoing ? restoreFromTrash(action.paths) : api.trashPaths(action.paths));
      if (!undoing) st.pruneSelection(action.paths);
      st.bumpDirs([...new Set(action.paths.map(parentOf))]);
      break;
    }
    case "move": {
      for (const p of action.pairs) {
        const [source, back] = undoing ? [p.to, p.from] : [p.from, p.to];
        const destDir = parentOf(back);
        const spec: TransferSpec = { sources: [source], destDir, op: "move", conflict: "keepBoth" };
        const id = await api.transferStart(spec);
        useStore.setState({ specs: { ...useStore.getState().specs, [id]: spec } });
        st.bumpDirs([parentOf(source), destDir]);
      }
      break;
    }
  }
}

/**
 * Carry out planned renames in `dir` (see `orderRenames` for why there can be
 * several rounds). Returns what was renamed, by full path. Items that fail are
 * counted in a toast; the rest still go ahead.
 */
export interface RenameProgressState {
  done: number;
  total: number;
  failed: number;
  current: string;
  waiting?: boolean;
}

let nextRenameBatchId = 1;

/**
 * Carry out planned renames in `dir` (see `orderRenames` for why there can be
 * several rounds). Runs on the backend's dedicated interactive `active_io` pool so
 * thumbnails and details never block it, waiting only when an active transfer is
 * currently touching the same items. Returns what was renamed, by full path.
 */
export async function applyRenames(
  dir: string,
  plans: RenamePlan[],
  remember = true,
  onProgress?: (p: RenameProgressState) => void,
): Promise<{ from: string; to: string }[]> {
  const s = useStore.getState();
  const tag = String(Date.now());
  const tempPrefix = `.fast-rename-${tag}-`;
  const rounds = orderRenames(plans, tag);
  const total = rounds.flat().filter((step) => !step.to.startsWith(tempPrefix)).length;
  const sourcePaths = plans.filter((p) => p.changed).map((p) => joinPath(dir, p.from));

  // Never wait for thumbnails or details — only wait if an active transfer is touching these files.
  if (sourcePaths.length && jobsInTheWay(sourcePaths, dir).length) {
    onProgress?.({ done: 0, total, failed: 0, current: "", waiting: true });
    await new Promise<void>((resolve) => {
      const check = () => {
        if (!jobsInTheWay(sourcePaths, dir).length) resolve();
        else setTimeout(check, 150);
      };
      check();
    });
  }

  // Snapshot selection before invoking rename_batch because the backend emits fs-changed before returning.
  const dirKeyHere = dirKey(dir);
  const nameKey = (n: string) => (/^[a-zA-Z]:/.test(dir) || dir.startsWith("\\\\") ? n.toLowerCase() : n);
  const beforeSelected = new Set<string>(getFolderSelection(dir));
  for (const p of s.selection) {
    if (dirKey(parentPath(p) ?? "") === dirKeyHere) {
      const n = baseName(p);
      if (n) beforeSelected.add(n);
    }
  }

  onProgress?.({ done: 0, total, failed: 0, current: "" });
  const batchId = nextRenameBatchId++;
  let unlisten: (() => void) | undefined;
  try {
    unlisten = await on("rename-progress", (p) => {
      if (p.id !== batchId) return;
      onProgress?.({ done: p.done, total: p.total, failed: p.failed, current: p.current });
    });
  } catch {
    /* preview/test envs without event bridge */
  }

  let renamed: { from: string; to: string }[] = [];
  let failed = 0;
  let firstError = "";
  try {
    const res = await api.renameBatch(batchId, dir, rounds, tempPrefix);
    renamed = res.renamed;
    failed = res.failed;
    firstError = res.firstError.replace(/^rename-refused:/, "The server would not rename it: ");
  } catch (e) {
    failed = total;
    firstError = String(e instanceof Error ? e.message : e).replace(/^rename-refused:/, "The server would not rename it: ");
  } finally {
    unlisten?.();
  }

  onProgress?.({ done: total, total, failed, current: "" });

  const finalName = new Map(plans.map((p) => [p.from, p.to]));
  const pairs = renamed
    .filter(({ from, to }) => finalName.get(from) === to)
    .map(({ from, to }) => ({ from: joinPath(dir, from), to: joinPath(dir, to) }));
  if (pairs.length) {
    // Build the final selected set simultaneously so chains (a->b, b->c), swaps (a<->b), and
    // fs-changed events racing ahead of rename_batch return never drop renamed items from selection.
    const renamedFromKeys = new Set(pairs.map((p) => nameKey(baseName(p.from))));
    const finalNameSet = new Set<string>();
    for (const oldName of beforeSelected) {
      if (!renamedFromKeys.has(nameKey(oldName))) finalNameSet.add(oldName);
    }
    for (const pair of pairs) {
      finalNameSet.add(baseName(pair.to));
    }
    const finalPaths = [...finalNameSet].map((n) => joinPath(dir, n));
    rememberFolderSelection(dir, finalNameSet);
    patchCachedDir((l) => patchListingRenames(l, pairs), [dir]);
    useStore.setState({
      selection: finalPaths,
      pendingSelect: finalPaths[0] ?? null,
      pendingSelectMore: finalPaths.slice(1),
    });
  }
  s.bumpDirs([dir]);
  if (failed) s.showToast(`${failed} item${failed === 1 ? "" : "s"} could not be renamed. ${firstError}`);
  if (remember && pairs.length) {
    s.pushUndo({ kind: "renameMany", pairs });
    s.notify("rename", `Renamed ${describeCount(pairs.length)}`);
  }
  if (!remember && failed) throw new Error(firstError || "Some items could not be renamed.");
  return pairs;
}

/** Whether the name says it is an archive this app can open and unpack. */
export const isArchiveName = isArchiveFile;



/** Archive jobs that are running, by job id, with whether the person asked to extract "here". */
const archiveJobs = new Map<number, { here: boolean; /** Called with the folder that was unpacked, once it is done. */ then?: (folder: string) => void }>();

/** Put the items into a zip next to them. Progress and Cancel are on the transfers card. */
export async function compressPaths(paths: string[]): Promise<void> {
  if (!paths.length) return;
  try {
    archiveJobs.set(await api.archiveStart("compress", paths), { here: false });
  } catch (e) {
    useStore.getState().showToast(String(e instanceof Error ? e.message : e));
  }
}

/** Unpack an archive into a folder named after it, or straight into the folder it is in. */
export async function extractArchive(path: string, here: boolean): Promise<void> {
  try {
    archiveJobs.set(await api.archiveStart("extract", [path], here), { here });
  } catch (e) {
    useStore.getState().showToast(String(e instanceof Error ? e.message : e));
  }
}

/**
 * A terminal needs a real folder, and a folder inside an archive is not one. So the archive is unpacked
 * first (into a folder next to it, or straight into the folder it is in) and the terminal opens in the
 * unpacked copy of the folder that was being looked at.
 */
export async function extractAndOpenTerminal(location: string, mode: "here" | "admin", intoParent = false): Promise<void> {
  const arc = splitArchive(location);
  if (!arc) return;
  try {
    const id = await api.archiveStart("extract", [arc.archive], intoParent);
    useStore.getState().showToast("Unpacking first, the terminal opens when it is done.");
    archiveJobs.set(id, {
      here: intoParent,
      then: (folder) => {
        const dir = arc.inner ? arc.inner.split("/").reduce((d, part) => joinPath(d, part), folder) : folder;
        void api.openTerminal(dir, mode).catch(() => api.openTerminal(folder, mode).catch((e) => useStore.getState().showToast(String(e))));
      },
    });
  } catch (e) {
    useStore.getState().showToast(String(e instanceof Error ? e.message : e));
  }
}

/** A compress or extract job ended: say so, make it undoable and select what it made. */
function archiveFinished(p: DeleteProgress) {
  const s = useStore.getState();
  const job = archiveJobs.get(p.id);
  archiveJobs.delete(p.id);
  const name = p.selected === 1 && p.firstName ? `"${p.firstName}"` : `${p.selected} items`;
  if (p.phase === "cancelled") return s.notify("info", `${p.action === "compress" ? "Compressing" : "Extracting"} stopped`, "Nothing was kept");
  if (p.phase === "failed") return s.notify("error", `Could not ${p.action} ${name}`, p.errors[0]?.message ?? "");
  if (!p.result) return;
  const files = `${p.itemsDone} file${p.itemsDone === 1 ? "" : "s"}`;
  if (p.action === "compress") s.notify("create", `Created "${baseName(p.result)}"`, files);
  else s.notify("create", `Extracted ${name}`, files);
  if (p.action === "compress" || !job?.here) s.pushUndo({ kind: "create", path: p.result });
  const parent = parentPath(p.result);
  s.bumpDirs([parent ?? "", ...(p.action === "extract" ? [p.result] : [])].filter(Boolean));
  s.setSelection([p.result]);
  job?.then?.(p.result);
}

/** Server jobs that are running, by job id. */
/** Where the items copied from inside an archive were unpacked for the system clipboard. */
let stagedClip: string[] = [];
/** Server or phone items being fetched for the clipboard, by job id, with the copy they belong to. */
/** Stage jobs that ended before the copy they belong to was known. */
const earlyStages = new Map<number, DeleteProgress>();
const stageWaiters = new Map<number, (p: DeleteProgress) => void>();

/** Wait for a fetch job (`remoteStageStart`) to end; resolves with its last state. */
export function awaitStage(id: number): Promise<DeleteProgress> {
  const early = earlyStages.get(id);
  if (early) {
    earlyStages.delete(id);
    return Promise.resolve(early);
  }
  return new Promise((resolve) => stageWaiters.set(id, resolve));
}
const pendingClips = new Map<number, { paths: string[]; op: "copy" | "move" }>();
const remoteJobs = new Map<number, { op: "copy" | "move"; destDir?: string; sources?: string[] }>();

/** Tell every open server folder to read its listing again. */
/** Show the changed contents in every tab that is looking inside an archive. */
export function refreshArchiveTabs(): void {
  const s = useStore.getState();
  const open = s.tabs.map((t) => t.location).filter(isArchiveLoc);
  if (open.length) s.bumpDirs([...new Set(open)]);
}

export function snapOf(): DeviceSnapshot {
  const s = useStore.getState();
  return {
    devices: s.devices,
    drives: s.drives,
    os: s.info?.os,
    devicesLoaded: s.devicesLoaded,
    drivesLoaded: s.drivesLoaded,
  };
}

export function refreshRemoteTabs(forceRefresh = false): void {
  const s = useStore.getState();
  const open = s.tabs.map((t) => t.location).filter(isRemote);
  if (open.length) s.bumpDirs([...new Set(open)], forceRefresh ? { refresh: true } : undefined);
}

/** Server and device errors in plain words, attributing disconnections cleanly; the login prompt is handled where shown. */
export function friendlyRemoteError(e: unknown, paths: string[] = [], action?: string): string {
  const text = String(e instanceof Error ? e.message : e);
  if (text.startsWith("needs-login:")) return "Log in to this server again first.";
  if (text.startsWith("untrusted-host:") || text.startsWith("changed-host:")) return "This server's identity has not been confirmed.";
  if (looksLikeDisconnectErrorText(text)) useStore.getState().refreshDrives();
  return attributeDeviceError(text, paths, snapOf(), action);
}

async function deleteOnServer(paths: string[]): Promise<boolean> {
  const s = useStore.getState();
  const snap = snapOf();
  const dis = paths.map((p) => disconnectedDeviceForPath(p, snap)).find(Boolean);
  if (dis) {
    s.showToast(friendlyRemoteError("The device is disconnected.", paths, "delete items"));
    return false;
  }
  const what = paths.length === 1 ? `"${baseName(paths[0])}"` : `${paths.length} items`;
  const device = /^mtp:\/\//i.test(paths[0]);
  const r = await ask({
    title: `Delete ${what} from ${device ? "the device" : "the server"}?`,
    message: device ? "Phones and cameras have no Recycle Bin. This cannot be undone." : "Servers have no Recycle Bin or Trash. This cannot be undone.",
    buttons: [
      { id: "ok", label: "Delete", primary: true, danger: true },
      { id: "cancel", label: "Cancel" },
    ],
  });
  if (!r || r.button !== "ok") return false;
  if (!(await confirmDeletePassword(what))) return false;
  try {
    await api.remoteRemoveStart(paths);
    return true;
  } catch (e) {
    s.showToast(friendlyRemoteError(e, paths, "delete items"));
    return false;
  }
}

/** Items from a server or phone were fetched for the clipboard: put the files there, unless a newer copy replaced them. */
function stagedForClipboard(p: DeleteProgress) {
  const waiting = stageWaiters.get(p.id);
  if (waiting) {
    stageWaiters.delete(p.id);
    return waiting(p);
  }
  const s = useStore.getState();
  const mine = pendingClips.get(p.id);
  if (!mine) {
    earlyStages.set(p.id, p);
    if (earlyStages.size > 20) earlyStages.delete(earlyStages.keys().next().value as number);
    return;
  }
  pendingClips.delete(p.id);
  if (s.clipboard !== mine) return;
  if (p.phase === "cancelled") return s.showToast("Stopped. Paste here still works; other programs will not get these files.");
  if (p.phase === "failed") return s.notify("error", "Could not get the files ready to paste in other programs", friendlyRemoteError(p.errors[0]?.message ?? ""));
  const files = (p.result ?? "").split("\n").filter(Boolean);
  if (!files.length) return;
  stagedClip = files;
  void api.clipboardSetFiles(files).then(
    () => s.showToast("Ready to paste in other programs too."),
    () => {},
  );
}

/** An upload, download or delete on a server ended. */
function remoteFinished(p: DeleteProgress) {
  const s = useStore.getState();
  const job = remoteJobs.get(p.id);
  remoteJobs.delete(p.id);
  if (p.action === "stage") return stagedForClipboard(p);
  refreshRemoteTabs(true);
  refreshArchiveTabs();
  const name = p.selected === 1 && p.firstName ? `"${p.firstName}"` : `${p.selected} items`;
  const files = `${p.itemsDone} file${p.itemsDone === 1 ? "" : "s"}`;
  if (p.phase === "cancelled") return s.notify("info", "Stopped", "What was already copied was kept");
  if (p.phase === "failed") {
    const message = p.errors[0]?.message ?? "";
    const errPaths = p.errors.map((e) => e.path).filter(Boolean);
    if (message.startsWith("needs-login:")) {
      const url = message.slice("needs-login:".length);
      s.openConnect({ url, message: "Log in to this server again." });
      return;
    }
    if (p.action === "unpack") return s.notify("error", `Could not copy ${name} out of the archive`, friendlyRemoteError(message, errPaths, `copy ${name}`));
    if (p.action === "pack") return s.notify("error", `Could not change the archive with ${name}`, friendlyRemoteError(message, errPaths, `update archive`));
    const verb = p.action === "remote-delete" ? "delete" : p.action === "open" ? "open" : p.action === "upload" ? "upload" : "download";
    return s.notify("error", `Could not ${verb} ${name}`, friendlyRemoteError(message, errPaths, `${verb} ${name}`));
  }
  if (p.action === "open") {
    if (p.errors.length > 0 || p.errorCount > 0) {
      const message = p.errors[0]?.message ?? "The file could not be opened.";
      s.notify("error", `Could not open ${name}`, friendlyRemoteError(message, p.errors.map((e) => e.path).filter(Boolean), `open ${name}`));
      return;
    }
    if (p.result) void openFile(p.result);
    return;
  }
  if (p.action === "remote-delete") return s.notify("delete", `Deleted ${name}`, p.errorCount ? `${p.errorCount} could not be deleted` : `${p.itemsDone} item${p.itemsDone === 1 ? "" : "s"}`);
  if (p.action === "unpack") {
    if (p.errorCount === 0 && job?.destDir && job.sources?.length) {
      const landedNames = job.sources.map(baseName).filter(Boolean);
      if (landedNames.length) {
        rememberFolderSelection(job.destDir, landedNames);
        const landedPaths = landedNames.map((n) => joinPath(job.destDir!, n));
        useStore.setState({ pendingSelect: landedPaths[0], pendingSelectMore: landedPaths.slice(1) });
      }
    }
    const left = p.skipped ? `${p.skipped} already there, left as they were` : "";
    return s.notify("copy", `Copied out of the archive: ${name}`, p.errors[0]?.message ?? [files, left].filter(Boolean).join(", "));
  }
  if (p.action === "pack") return s.notify("copy", `Added to the archive: ${name}`, p.errors[0]?.message ?? files);
  const moved = job?.op === "move";
  if (p.errorCount === 0 && job?.destDir && job.sources?.length) {
    const destDir = job.destDir;
    const destKey = dirKey(destDir);
    const sameFolderCopy =
      job.op === "copy" &&
      job.sources.every((src) => dirKey(parentPath(src) ?? "") === destKey);
    if (!sameFolderCopy) {
      const landedNames = job.sources.map(baseName).filter(Boolean);
      if (landedNames.length) {
        rememberFolderSelection(destDir, landedNames);
        const landedPaths = landedNames.map((n) => joinPath(destDir, n));
        useStore.setState({ pendingSelect: landedPaths[0], pendingSelectMore: landedPaths.slice(1) });
      }
    }
  }
  const verb = p.action === "upload" ? (moved ? "Moved to the server" : "Uploaded") : moved ? "Moved from the server" : "Downloaded";
  s.notify(moved ? "move" : "copy", `${verb}: ${name}`, p.errorCount ? `${p.errorCount} could not be copied` : files);
}

const describeCount = (n: number) => (n === 1 ? "1 item" : `${n} items`);

/** Put items back from the Trash; complains when none of them are there any more. */
async function restoreFromTrash(paths: string[]): Promise<void> {
  const found = await api.restoreFromTrash(paths);
  if (found === 0) throw new Error("Those items are no longer in the Trash.");
}

async function runStep(from: "undo" | "redo"): Promise<void> {
  const s = useStore.getState();
  const stack = s[from];
  const action = stack.at(-1);
  if (!action) return;
  const other = from === "undo" ? "redo" : "undo";
  set_({ [from]: stack.slice(0, -1) });
  try {
    await reverse(action, from);
    set_({ [other]: [...useStore.getState()[other], action] });
    s.notify("undo", `${from === "undo" ? "Undid" : "Redid"} ${ACTION_NAME[action.kind]}`);
  } catch (e) {
    s.showToast(String(e instanceof Error ? e.message : e));
  }
}

const set_ = (patch: Partial<Pick<State, "undo" | "redo">>) => useStore.setState(patch);

/** Reverse the last rename, create, move, copy or delete to the Trash. */
export const undoLast = () => runStep("undo");
/** Do again what Undo took back. */
export const redoLast = () => runStep("redo");

function parentOf(path: string): string {
  return parentPath(path) ?? path;
}

// Keep the address-hiding helper and remembered device names in step with settings, servers, devices, and drives.
{
  let last: unknown[] = [];
  useStore.subscribe((s) => {
    const next = [s.settings?.appearance.hideNetworkAddress, s.servers, s.devices, s.drives, s.info?.os];
    if (next[0] === last[0] && next[1] === last[1] && next[2] === last[2] && next[3] === last[3] && next[4] === last[4]) return;
    last = next;
    setAddressPrivacy(!!s.settings?.appearance.hideNetworkAddress, s.servers);
    setDeviceNames(s.devices);
    rememberDevicesAndDrives(s.devices, s.drives, s.info?.os);
  });
}

// Changing "Sorted by" or "Sort ascending" in Settings (or applying a profile)
// takes effect at once in the open folder.
useStore.subscribe((s, prev) => {
  if (s.settings?.advanced === prev.settings?.advanced || !s.settings) return;
  if (isPerFolder(s.settings, "sort")) return;
  if (!adv<boolean>(s.settings, "files.rememberSort")) return;
  const key = adv<string>(s.settings, "files.sortKey") as SortKey;
  const asc = adv<boolean>(s.settings, "files.sortAsc");
  if (s.sort.key !== key || s.sort.asc !== asc) useStore.setState({ sort: { key, asc } });
});

// ---- Views kept for each folder ---------------------------------------------------
// Whenever the open folder changes (opening, going back, another tab, the app starting), its own
// sort order and filter are put in place; a folder with none starts as the defaults say.

export const activeLocation = (): string | null => {
  const s = useStore.getState();
  return s.tabs.find((t) => t.id === s.activeTab)?.location ?? null;
};

const defaultSortOf = (settings: Settings | null) => ({ key: adv<string>(settings, "files.sortKey") as SortKey, asc: adv<boolean>(settings, "files.sortAsc") });
const isDefaultSort = (sort: { key: SortKey; asc: boolean }, settings: Settings | null) => {
  const d = defaultSortOf(settings);
  return sort.key === d.key && sort.asc === d.asc;
};

let appliedFor: string | null = null;
let appliedScopes = "";
let appliedTabsRef: unknown;
let appliedActiveTab = "";
let appliedSettingsRef: unknown;
let appliedReady = false;
function applyFolderView() {
  const s = useStore.getState();
  if (!s.ready || !s.settings) return;
  if (s.tabs === appliedTabsRef && s.activeTab === appliedActiveTab && s.settings === appliedSettingsRef && s.ready === appliedReady) {
    return;
  }
  appliedTabsRef = s.tabs;
  appliedActiveTab = s.activeTab;
  appliedSettingsRef = s.settings;
  appliedReady = s.ready;
  const loc = activeLocation();
  if (!loc) return;
  const scopes = scopesSignature(s.settings);
  if (loc === appliedFor && scopes === appliedScopes) return;
  appliedFor = loc;
  appliedScopes = scopes;
  if (isAppLocation(loc)) return;
  const v = s.folderViews[loc];
  const patch: Partial<{ sort: { key: SortKey; asc: boolean }; filter: FilterState; folderView: number | null }> = {};
  if (isPerFolder(s.settings, "sort")) {
    const sort = v?.sort ?? defaultSortOf(s.settings);
    if (sort.key !== s.sort.key || sort.asc !== s.sort.asc) patch.sort = sort;
  }
  if (isPerFolder(s.settings, "filter")) {
    const filter = v?.filter ?? NO_FILTER;
    if (filter !== s.filter) patch.filter = filter;
  }
  if (isPerFolder(s.settings, "view")) {
    const view = v?.view ?? null;
    if (view !== s.folderView) patch.folderView = view;
  }
  if (Object.keys(patch).length) useStore.setState(patch);
}
useStore.subscribe(applyFolderView);
