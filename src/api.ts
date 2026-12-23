// Typed bridge to the Rust backend. Every function here maps 1:1 to a
// command in src-tauri/src/commands.rs; the types mirror the Rust structs.

import { tracedInvoke as invoke } from "./util/crashTrail";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { PackList } from "./util/iconPacks";

export interface FileEntry {
  name: string;
  isDir: boolean;
  isSymlink: boolean;
  isHidden: boolean;
  size: number;
  modified: number | null;
  created: number | null;
}

export interface LiveStat {
  path: string;
  exists: boolean;
  size: number;
  modified: number | null;
}

export interface Listing {
  path: string;
  parent: string | null;
  entries: FileEntry[];
  cached: boolean;
  streamed?: boolean;
}

export interface DirChunk {
  ticket: number;
  path: string;
  entries: FileEntry[];
  done: number;
  total: number;
  restart: boolean;
}

import type { Preview, RunRecord, StatsReply, Task, TasksListing, Progress as TaskProgress } from "./tasks/model";

export type Media = "ssd" | "hdd" | "network" | "removable" | "unknown";

export interface DriveName {
  name: string;
  /** The system's name for the drive when this one was chosen. */
  base: string;
  hideAddress: boolean | null;
}

/** What forgetting one folder or drive removed. */
export interface ForgetReport {
  listings: number;
  sizes: number;
  thumbnails: number;
  snapshots: number;
  predictions: number;
  indexEntries: number;
  bytes: number;
}

export type DeviceKind = "phone" | "camera" | "printer" | "audio" | "input" | "bluetooth" | "other";

/** A phone, camera or other connected device that is not a drive. */
export interface Device {
  id: string;
  name: string;
  maker: string;
  kind: DeviceKind;
  /** A folder the app can browse itself. */
  path: string | null;
  /** Can be mounted on request, after which `path` appears. */
  connectable: boolean;
  /** What the system's own tool opens it with when the app cannot browse it. */
  open: string | null;
  note: string;
}

export interface Drive {
  name: string;
  mount: string;
  fs: string;
  total: number;
  available: number;
  media: Media;
  removable: boolean;
  readOnly: boolean;
  online: boolean;
  /** Network shares: where the drive points, e.g. a UNC path to the share. */
  remote?: string | null;
}

export interface Details {
  name: string;
  path: string;
  parent: string | null;
  kind: "file" | "folder" | "symlink";
  size: number;
  sizeOnDisk: number | null;
  created: number | null;
  modified: number | null;
  accessed: number | null;
  readonly: boolean;
  hidden: boolean;
  extension: string | null;
  mime: string | null;
  symlinkTarget: string | null;
  unix: { mode: string; octal: string; uid: number; gid: number; inode: number; hardLinks: number } | null;
  attributes: string[];
  image: [number, number] | null;
  itemCount: number | null;
  volume: Drive | null;
  /** What a photo, song or video says about itself, in the order worth showing. */
  media: { label: string; value: string }[];
}

export interface PermissionTriple {
  read: boolean;
  write: boolean;
  execute: boolean;
}

export interface UnixPermissions {
  modeText: string;
  octal: string;
  uid: number;
  gid: number;
  setuid: boolean;
  setgid: boolean;
  sticky: boolean;
  ownerBits: PermissionTriple;
  groupBits: PermissionTriple;
  otherBits: PermissionTriple;
}

export interface WindowsAce {
  account: string;
  name: string;
  domain: string | null;
  kind: "allow" | "deny";
  level: string;
  fullControl: boolean;
  modify: boolean;
  readExecute: boolean;
  read: boolean;
  write: boolean;
  rights: string[];
  inherited: boolean;
  appliesTo: string;
}

export interface WindowsPermissions {
  inherited: boolean;
  entries: WindowsAce[];
}

export interface FilePermissions {
  path: string;
  name: string;
  isDir: boolean;
  readonly: boolean;
  kind: "windows" | "unix" | "basic";
  owner: string | null;
  group: string | null;
  unix: UnixPermissions | null;
  windows: WindowsPermissions | null;
  note: string | null;
}

export interface PathStat {
  path: string;
  value: number;
}

export interface FolderStats {
  files: number;
  folders: number;
  totalBytes: number;
  maxDepth: number;
  largest: PathStat[];
  byType: { extension: string; count: number; bytes: number }[];
  newest: PathStat | null;
  oldest: PathStat | null;
  emptyFolders: number;
  complete: boolean;
}

export interface CategoryUsage {
  category: string;
  count: number;
  bytes: number;
}

export interface AttrCount {
  name: string;
  count: number;
}

export interface MultiStats {
  totalItems: number;
  fileCount: number;
  folderCount: number;
  symlinkCount: number;
  hiddenCount: number;
  readonlyCount: number;
  zeroByteCount: number;
  nestedFiles: number;
  nestedFolders: number;
  emptyFolders: number;
  maxDepth: number;
  foldersMeasured: number;
  foldersFromCache: number;
  totalBytes: number;
  directFileBytes: number;
  folderBytes: number;
  totalSizeOnDisk: number;
  minSize: number | null;
  maxSize: number | null;
  averageSize: number | null;
  medianSize: number | null;
  newestModified: PathStat | null;
  oldestModified: PathStat | null;
  newestCreated: PathStat | null;
  oldestCreated: PathStat | null;
  commonParent: string | null;
  uniqueParents: number;
  uniqueExtensions: number;
  categories: CategoryUsage[];
  byType: { extension: string; count: number; bytes: number }[];
  largest: PathStat[];
  attributes: AttrCount[];
  complete: boolean;
}

export interface OpenApp {
  id: string;
  name: string;
  iconUrl: string | null;
}

/** What double-clicking a file does: "app" a program opens it, "runs" it is a program or script, "missing" the program set is gone, "none" nothing is set. */
export interface Opener {
  kind: "app" | "runs" | "missing" | "none";
  name: string;
  id: string;
  iconUrl: string | null;
}

export interface OpenChoices {
  extension: string;
  contentKind?: string | null;
  default: OpenApp | null;
  suggested: OpenApp[];
  others: OpenApp[];
  /** Editors and terminals that can open nearly anything. */
  general: OpenApp[];
}

export interface Hit {
  /** Relevance: exact name > prefix > word start > anywhere. */
  score: number;
  path: string;
  name: string;
  isDir: boolean;
  size: number;
  modified: number;
}

export interface SearchResponse {
  hits: Hit[];
  source: "index" | "live";
  complete: boolean;
  elapsedMs: number;
  searchedEntries: number;
  /** True while a live walk is still streaming results. */
  searching: boolean;
}

export interface ShareInfo {
  id: string;
  name: string;
  path: string;
  size: number;
  url: string;
  expiresAt: number;
  maxDownloads: number;
  downloads: number;
  lan: boolean;
  internet: boolean;
}

export interface SizeNode {
  name: string;
  path: string;
  size: number;
  isDir: boolean;
  children: SizeNode[];
  /** Biggest file types inside a folder: [index into Analysis.extNames, bytes]. */
  types: [number, number][];
}

export interface Analysis {
  tree: SizeNode;
  largest: { path: string; name: string; size: number; modified: number }[];
  totalBytes: number;
  fileCount: number;
  complete: boolean;
  extNames: string[];
  types: { ext: number; bytes: number; files: number }[];
}

export interface AnalysisResult {
  path: string;
  analysis: Analysis;
  /** Unix seconds when the numbers were measured. */
  takenAt: number;
}

export interface AnalysisProgress {
  path: string;
  entries: number;
  files?: number;
  bytes: number;
  elapsedSecs: number;
  expectedTotal?: number | null;
  remainingEst?: number | null;
  estimateSource?: "index" | "snapshot" | "inodes" | "bytesRatio" | null;
  /** How busy the drive is; absent when the live graph is off. */
  activity?: { readBps: number; writeBps: number } | null;
}

export type TransferOp = "copy" | "move";
export type Conflict = "ask" | "skip" | "overwrite" | "keepBoth";

/** A file that exists on both sides, waiting for an answer while the transfer runs. */
export interface ConflictInfo {
  name: string;
  src: string;
  dst: string;
  srcSize: number;
  dstSize: number;
  /** Seconds since 1970. */
  srcModified: number | null;
  dstModified: number | null;
  number: number;
}

export interface TransferSpec {
  sources: string[];
  destDir: string;
  op: TransferOp;
  conflict: Conflict;
  /** Keep and skip a file already at the destination with the same size, time and content. */
  skipIdentical?: boolean;
}

export interface TransferError {
  /** What failed: the file (or folder) that was being read. */
  path: string;
  message: string;
  needsElevation: boolean;
  /** Where it was being written, when known. */
  dest?: string | null;
}

/** One thing in the Recycle Bin / Trash. */
export interface BinItem {
  id: string;
  name: string;
  originalParent: string | null;
  /** Unix seconds. */
  deleted: number | null;
  size: number | null;
  entries: number | null;
  isDir: boolean;
  /** Where it really is, when that can be opened. */
  path: string | null;
}

export interface Bin {
  items: BinItem[];
  canRestore: boolean;
  label: string;
}

export type ActivityLevel = "info" | "warn" | "error" | "hung";
export interface ActivityEvent {
  seq: number;
  atMs: number;
  level: ActivityLevel;
  area: string;
  what: string;
  detail: string;
  tookMs: number | null;
}
export interface ActivityActive {
  id: number;
  area: string;
  what: string;
  detail: string;
  ageMs: number;
  quietMs: number;
  hung: boolean;
}
export interface ActivitySnapshot {
  events: ActivityEvent[];
  active: ActivityActive[];
  lastSeq: number;
  folder: string;
}

export interface Progress {
  id: number;
  op: TransferOp;
  phase: "queued" | "scanning" | "running" | "paused" | "done" | "cancelled" | "failed";
  priority?: number;
  limitBps?: number;
  maxSecs?: number;
  timedOut?: boolean;
  queuedAhead?: number;
  /** The hard disk it waits for another transfer to finish with. */
  queuedDisk?: string | null;
  /** The files being copied right now (as many as the settings ask for). */
  activeFiles?: { path: string; size: number }[];
  /** Copying has begun while the folders are still being counted: totals are what has been found so far. */
  counting?: boolean;
  /** A drive has not answered for a while when asked what is in a folder (offer to skip it). */
  readingStalled?: boolean;
  strategy: "rename" | "largeSequential" | "smallParallel" | "mixed" | null;
  method?: "native" | "robocopy" | "rsync" | "rclone" | "smb" | "nfs" | null;
  destDir: string;
  filesTotal: number;
  filesDone: number;
  bytesTotal: number;
  bytesDone: number;
  skipped: number;
  bytesPerSec: number;
  filesPerSec: number;
  etaSecs: number | null;
  /** 0 = rough guess, 1 = settled. */
  etaConfidence: number;
  /** Set while the transfer waits for an answer about a file that already exists. */
  conflict?: ConflictInfo | null;
  display: "bytes" | "files" | "mixed";
  overheadShare: number;
  dataSecs?: number;
  metaSecs?: number;
  metaBreakdown?: {
    dirsSecs: number;
    openCloseSecs: number;
    attrsSecs: number;
  };
  timeSplitMeasured?: boolean;
  current: string;
  errors: TransferError[];
  errorCount: number;
  elapsedSecs: number;
  /** 0..1, only ever increases. */
  fraction: number;
  avgBytesPerSec: number;
  avgFilesPerSec: number;
  peakBytesPerSec: number;
  peakFilesPerSec: number;
  route: Route | null;
  plan: Plan | null;
  prediction: Prediction | null;
}

export interface Route {
  src: string;
  dst: string;
  srcMedia: Media;
  dstMedia: Media;
  srcName: string;
  dstName: string;
}

export interface Plan {
  strategy: NonNullable<Progress["strategy"]>;
  smallWorkers: number;
  largeWorkers: number;
  bufferBytes: number;
  largeThreshold: number;
  tryClone: boolean;
}

export interface Prediction {
  params: { perFileSecs: number; perMbSecs: number };
  typicalSecs: number;
  samples: number;
  sameRoute: boolean;
}

/** What kind of connection carries the computer's traffic. */
export type NetworkLink = "wired" | "wireless" | "unknown";

export type ConnectionKind = "wired" | "wifi" | "cellular" | "unknown";

export interface ConnectionState {
  link: NetworkLink;
  kind: ConnectionKind;
  onWifi: boolean;
  onMobileData: boolean;
  metered?: boolean;
  hotspot?: boolean;
}

export interface RenameStep {
  from: string;
  to: string;
}

export interface RenameProgress {
  id: number;
  done: number;
  total: number;
  failed: number;
  current: string;
}

export interface RenameBatchResult {
  renamed: RenameStep[];
  failed: number;
  firstError: string;
}

export interface DeleteProgress {
  id: number;
  phase: "scanning" | "running" | "done" | "cancelled" | "failed";
  permanent: boolean;
  selected: number;
  itemsTotal: number;
  itemsDone: number;
  current: string;
  errors: TransferError[];
  errorCount: number;
  elapsedSecs: number;
  /** Name of the first selected item. */
  firstName: string;
  /** "delete", or "compress" / "extract" for an archive job shown on the same card. */
  action: "delete" | "compress" | "extract" | "upload" | "download" | "open" | "unpack" | "pack" | "remote-delete" | "update" | "rename-copy" | "stage";
  /** For a finished archive or server job: what was made (for "open": the downloaded file). */
  result: string;
  /** Server jobs: bytes moved so far and expected in total. */
  bytesDone: number;
  bytesTotal: number;
  /** Files left alone because they were already there (not failures). */
  skipped?: number;
  /** A file that exists on both sides, waiting for an answer. */
  conflict?: ConflictInfo | null;
  /** Speed, time left and typical time, measured the way a transfer's are. */
  stats?: JobStats | null;
  /** How the job is carried out: the Recycle Bin, direct removal, SFTP over SSH, a zip writer… */
  method?: string;
}

/** What the card of a delete, archive or server job shows beside its bar. */
export interface JobStats {
  itemsPerSec: number;
  bytesPerSec: number;
  etaSecs: number | null;
  /** 0 = rough guess, 1 = settled. */
  etaConfidence: number;
  fraction: number;
  avgItemsPerSec: number;
  avgBytesPerSec: number;
  peakItemsPerSec: number;
  peakBytesPerSec: number;
  /** What similar earlier jobs took. */
  typicalSecs: number | null;
  samples: number;
}

export type ServerProtocol = "ftp" | "sftp" | "ssh" | "dav" | "smb";

/** Everything needed to log in to a server. The password is never saved. */
export interface Server {
  protocol: ServerProtocol;
  host: string;
  port: number;
  user: string;
  password: string;
  keyFile?: string | null;
  /** WebDAV: use HTTPS. */
  tls: boolean;
  /** SFTP: the host key fingerprint the person agreed to trust. */
  trust?: string | null;
}

/** A server address kept in the list of servers (no password). */
export interface SavedServer {
  name: string;
  protocol: ServerProtocol;
  host: string;
  port: number;
  user: string;
  tls: boolean;
  keyFile?: string | null;
  path: string;
}

/** Work that can be run through the operating system's administrator prompt. */
export type Job =
  | { kind: "transfer"; spec: TransferSpec }
  | { kind: "delete"; paths: string[]; permanent: boolean }
  | { kind: "rename"; path: string; newName: string }
  | { kind: "create"; dir: string; name: string; folder: boolean };

export interface AccessCheck {
  needsElevation: boolean;
  becomesPermanent: boolean;
}

export interface JobFinished {
  id: number;
  declined: boolean;
  ok: boolean;
  error: string | null;
  path: string | null;
}

export interface CacheEntry {
  id: string;
  label: string;
  description: string;
  diskBytes: number;
  memoryBytes: number;
  items: number;
  rebuildable: boolean;
  active?: boolean;
  scanItems?: number;
  scanBytes?: number;
  writeCount?: number;
}

export type CopyMethod = "native" | "robocopy" | "rsync" | "rclone" | "smb" | "nfs";

export interface MethodsReport {
  installed: CopyMethod[];
  stats: { method: CopyMethod; uses: number; avgBytesPerSec: number }[];
  /** Deletes, compresses and unpacks: kind is delete, trash, compress or extract. */
  jobs: { kind: string; uses: number; avgItemsPerSec: number }[];
  /** Moves inside one drive that were remembered. */
  instantMoves: number;
}

export interface HistoryInfo {
  records: number;
  bytes: number;
  routes: number;
}

export interface Style {
  font: string;
  fontSize: number;
  menu: "glass" | "flat" | "outlined" | "floating" | string;
  icons: "outline" | "bold" | "thin" | string;
  folderColor: "classic" | "blue" | "mono" | "accent" | string;
  background: "plain" | "gradient" | "aurora" | "dusk" | "mist" | "image" | string;
  backgroundImage: string;
  radius: number;
  enabledSheets: string[];
}

export interface ShellItem {
  id: number;
  label: string;
  iconUrl: string | null;
  disabled: boolean;
  checked: boolean;
  children: ShellItem[];
}

export interface Asset {
  name: string;
  bytes: number;
}

export type AssetKind = "font" | "css" | "image";

export interface WindowBudgetSnapshot {
  enabled: boolean;
  capBytes: number;
  windowSecs: number;
  pauseWhenFull: boolean;
  usedBytes: number;
  remainingBytes: number;
}

export interface DataLimitsStatus {
  window: WindowBudgetSnapshot;
  maxSpeedKb: number;
  targetSpeedKb: number;
  bgReadLimitKb: number;
}

export interface Settings {
  general: {
    showHidden: boolean;
    showExtensions: boolean;
    openSearchResultInNewTab: boolean;
    restoreSession: boolean;
    confirmDelete: boolean;
    deleteToTrash: boolean;
    startPage: "home" | "thisPc";
    foldersFirst: boolean;
    nativeProperties: boolean;
    shellExtras: boolean;
    liveRefresh: boolean;
  };
  appearance: {
    theme: string;
    accent: string;
    density: "ultraCompact" | "compact" | "comfortable";
    customCss: string;
    driveChart: "bar" | "donut";
    driveMetric: "used" | "free";
    showDetailsPane: boolean;
    /** 0 details, 1 list, 2 small, 3 medium, 4 large, 5 extra large icons. */
    viewLevel: number;
    sidebarWidth: number;
    sidebarCollapsed: boolean;
    showFrequent: boolean;
    showPinned: boolean;
    showDrives: boolean;
    showDriveSpace: boolean;
    /** A bar under each drive in the navigation pane (off by default); used or free follows `driveMetric`. */
    sidebarDriveSpace: boolean;
    showLocalDrives: boolean;
    showNetworkDrives: boolean;
    hideNetworkAddress: boolean;
    driveNames: Record<string, DriveName>;
    layout: unknown;
    style: Style;
  };
  performance: {
    priority: "dynamic" | "manual";
    maxThreads: number;
    maxCacheMb: number;
    maxCpuPercent: number;
    maxMemoryPercent: number;
    backgroundIndexing: boolean;
    indexDrives: boolean;
    lazyLoading: boolean;
    metadataCaching: boolean;
    thumbnails: boolean;
    thumbnailSize: number;
    predictivePrefetch: boolean;
    reduceOnBattery: boolean;
    backgroundMode: "off" | "gentle" | "aggressive";
    backgroundLocked: boolean;
    keepRunningInBackground: boolean;
    renderBackend: "auto" | "directx12" | "directx11" | "vulkan" | "opengl" | "metal" | "software";
    hardwareAcceleration: boolean;
    gpuRasterization: boolean;
    zeroCopy: boolean;
    vsync: boolean;
    processPriority: "auto" | "low" | "normal" | "high";
    renderingLocked: boolean;
    lockedKeys: string[];
  };
  updates: {
    enabled: boolean;
    checkOnOpen: boolean;
    background: boolean;
    checkHours: number;
    autoDownload: boolean;
    notify: boolean;
    includeUnreleased: boolean;
    repo: string;
    branch: string;
    token: string;
    allowMobileData: boolean;
  };
  transfer: {
    conflict: "ask" | Conflict;
    preserveTimestamps: boolean;
    largeFileThresholdMb: number;
    maxParallel: number;
    rememberDeviceSpeeds: boolean;
    historyLimit: number;
    maxSpeedKb: number;
    targetSpeedKb: number;
    maxMinutes: number;
    onTimeLimit: "stop" | "pause";
    periodCapMb: number;
    periodMinutes: number;
    onPeriodLimit: "pause" | "pace";
    defaultPriority: "low" | "normal" | "high";
    maxActive: number;
    sameDiskTurns: boolean;
    method: "auto" | "native" | "robocopy" | "rsync" | "rclone" | "smb" | "nfs";
    tryOtherMethods: boolean;
    progressIntervalMs: number;
  };
  search: { limit: number; includeHidden: boolean; scopeToCurrentFolder: boolean };
  contextMenu: { hidden: string[] };
  terminal: {
    windowsShell: string;
    linuxTerminal: string;
    macTerminal: string;
    startupCommand: string;
    customCommand: string;
    windowsProfile: string;
    shellProgram: string;
    newTab: boolean;
    useSelectedFolder: boolean;
    defaultFolder: string;
  };
  /** Only options that differ from their defaults (see settings/advanced.ts). */
  advanced: Record<string, unknown>;
  /** Shortcuts that differ from the defaults, by command id. */
  keys: Record<string, string>;
  customActions: CustomAction[];
  /** Button bar / Commands menu entries (Total Commander style). */
  userCommands: UserCommand[];
  /** Saved sets of settings (see settings/presets.ts). */
  profiles: Profile[];
  activeProfile: string;
  /** False until the first-run setup has been completed or skipped. */
  setupDone: boolean;
  /** Off by default. Saves SSH key file path, username and server between sessions. */
  rememberSshLogins?: boolean;
  /** Off by default. Also saves SSH key passphrases/passwords between sessions when consented. */
  rememberSshPassphrase?: boolean;
  /** What the person decided about macOS folder permissions. */
  macAccess: MacAccessSettings;
}

export interface SshCredentialStatus {
  count: number;
  withPassphrase: number;
}

export interface SshCredentialLookup {
  host: string;
  port: number;
  user: string;
  keyFile?: string | null;
  hasPassphrase: boolean;
}

export interface MacAccessSettings {
  /** The permission screen has been shown at least once. */
  asked: boolean;
  /** "Do not show this at startup" was chosen; otherwise the screen returns at each launch until access works. */
  dismissed?: boolean;
  /** Full Disk Access has worked at least once. */
  verified?: boolean;
  /** Kinds of folder allowed one by one, and who macOS thought the app was at the time. */
  granted?: string[];
  grantedFor?: string;
  /** The identity for which the old Full Disk Access entry was cleared automatically. */
  resetFor?: string;
  /** Kinds of folder the person does not want searched, sized or watched in the background. */
  off: string[];
}

export interface AskResult {
  folders: AskedFolder[];
  granted: string[];
  token: string;
}

export interface AskedFolder {
  id: string;
  label: string;
  granted: boolean;
}

export interface AccessCategory {
  id: string;
  label: string;
  where: string;
}

export interface AccessStatus {
  /** This system protects folders the way macOS does. */
  applies: boolean;
  /** The app can open every folder without asking. */
  fullAccess: boolean;
  appPath: string | null;
  categories: AccessCategory[];
  /** Why a permission given to the app where it runs now would not count (run from a download or disk image). */
  problem?: string | null;
  /** "perBuild": no developer signature, so macOS forgets permissions when the app is updated. */
  identity?: "stable" | "perBuild" | "unknown";
  token?: string;
}

export interface Profile {
  id: string;
  name: string;
  description: string;
  builtIn: boolean;
  /** A Settings object without the profile fields. */
  snapshot: Record<string, unknown>;
}

export interface UserCommand {
  id: string;
  label: string;
  icon: string;
  program: string;
  params: string;
  startDir: string;
  runIn: "program" | "terminal";
  onButtonBar: boolean;
  inMenu: boolean;
}

export interface CustomAction {
  id: string;
  label: string;
  program: string;
  args: string;
  appliesTo: "any" | "file" | "folder";
  extensions: string;
  allAtOnce: boolean;
}

export interface CrashLog {
  name: string;
  bytes: number;
  modified: number;
  sent: boolean;
}

export interface Tab {
  id: string;
  location: string;
  groupId: string | null;
  history: string[];
  historyIndex: number;
}

export interface TabGroup {
  id: string;
  name: string;
  color: string;
  collapsed: boolean;
}

export interface Pin {
  path: string;
  label: string;
  builtin: boolean;
  isFile: boolean;
}

export interface Recent {
  path: string;
  isDir: boolean;
  at: number;
}

export interface Session {
  tabs: Tab[];
  groups: TabGroup[];
  activeTab: string | null;
  pins: Pin[] | null;
  recent: Recent[];
  drives: Drive[];
  searches: string[];
}

export interface Budget {
  tier: "full" | "balanced" | "saver" | "manual";
  ioThreads: number;
  indexThreads: number;
  thumbThreads: number;
  slowThumbThreads: number;
  cacheMb: number;
  indexMaxEntries: number;
  listingCacheDirs: number;
  listingCacheRamMb?: number;
  backgroundIndexing: boolean;
  prefetch: boolean;
  thumbnails: boolean;
  progressMs?: number;
  prewarmLimit: number;
  prewarmImages: boolean;
  prefetchLimit: number;
  folderFillLimit: number;
  dirBatchMax: number;
  intensity: number;
  background?: boolean;
}

export interface RenderingStatus {
  requestedBackend: string;
  activeBackend: string;
  launchBackend: string;
  restartRequired: boolean;
  hardwareAcceleration: boolean;
  gpuRasterization: boolean;
  zeroCopy: boolean;
  vsync: boolean;
  availableBackends: string[];
  adapters: string[];
  launchArgs: string;
}

export interface IndexStatus {
  state: "idle" | "loading" | "scanning" | "ready";
  entries: number;
  memoryBytes: number;
  builtAt: number;
  truncated: boolean;
  roots: string[];
  drivesReady: number;
  drivesTotal: number;
}

/** Why Smart Clear lists something, from the plainly disposable to what only the person can judge. */
export type ClearKind = "temp" | "cache" | "thumbnails" | "trash" | "partial" | "logs" | "installers" | "buildLeftovers" | "duplicates" | "oldDownloads" | "largeOld";

export interface ClearItem {
  path: string;
  /** Deleted together with `path`. */
  also: string[];
  name: string;
  size: number;
  /** Last changed or opened, seconds since 1970 (0 when unknown). */
  used: number;
  kind: ClearKind;
  isDir: boolean;
  /** Copies of one file share a number. */
  group: number | null;
  note: string;
}

export interface ClearReport {
  items: ClearItem[];
  totals: { kind: ClearKind; count: number; bytes: number; listed: number }[];
  scanned: number;
  cancelled: boolean;
  lookedIn: string[];
}

export interface ClearOptions {
  oldDays: number;
  largeMb: number;
  duplicates: boolean;
}

export interface ClearProgress {
  scanned: number;
  found: number;
  bytes: number;
  step: string;
}

/** A folder another app (or the command line) asked the app to show, and what to highlight in it. */
export interface Launch {
  folder: string;
  select: string[];
}

/** Where the app stands as the system's file manager. */
export interface DefaultFmStatus {
  supported: boolean;
  active: boolean;
  /** What handled folders before, when known. */
  previous: string | null;
  detail: string;
  /** What still goes to the system's own file manager. */
  limits: string[];
}

export interface MediaTools {
  ffprobe: boolean;
  ffmpeg: boolean;
  mediainfo: boolean;
  preferred: "ffprobe" | "mediainfo" | "ffmpeg" | null;
}

export interface AppInfo {
  os: "windows" | "macos" | "linux" | string;
  version: string;
  separator: string;
  home: string | null;
  budget: Budget;
  system: {
    cpus: number;
    totalRamMb: number;
    availableRamMb: number;
    onBattery: boolean;
    batteryPercent: number | null;
  };
  index: IndexStatus;
  thumbnailTypes: string[];
  rendering?: RenderingStatus;
  mediaTools?: MediaTools;
}

export type TerminalMode = "here" | "home" | "driveRoot" | "admin";

// Jobs this window asked for. Progress reaches every window, but the question "this file already exists, replace it?"
// belongs to the window that started the job and to no other.
const ownJobs = new Set<number>();
const claimListeners = new Set<(id: number) => void>();
export const ownsJob = (id: number): boolean => ownJobs.has(id);
/** Called when this window comes to own a job (it started it, or took it over from a window that was closed). */
export const onJobClaimed = (fn: (id: number) => void): void => void claimListeners.add(fn);
export function adoptJobs(ids: number[]): void {
  for (const id of ids) {
    ownJobs.add(id);
    claimListeners.forEach((f) => f(id));
  }
}
function claimed(started: Promise<number>): Promise<number> {
  return started.then((id) => {
    ownJobs.add(id);
    try {
      void Promise.resolve(invoke<void>("claim_job", { id })).catch(() => {});
    } catch {
      /* the backend only uses this to hand a job over when its window is closed */
    }
    claimListeners.forEach((f) => f(id));
    return id;
  });
}

export const api = {
  /** With a ticket, the folder's items also arrive as `dir-chunk` events while it is read. */
  listDir: (path: string, ticket?: number, refresh?: boolean) => invoke<Listing>("list_dir", { path, ticket, refresh }),
  listDirCancel: (ticket: number) => invoke<void>("list_dir_cancel", { ticket }),
  listDirFrontierWarm: (path: string, maxChildren = 12) => invoke<Listing[]>("list_dir_frontier_warm", { path, maxChildren }),
  folderSizesFrontierWarm: (path: string, maxChildren = 24) => invoke<FrontierWarmSizes>("folder_sizes_frontier_warm", { path, maxChildren }),
  remoteConnect: (server: Server, path?: string, saveLogin?: boolean, savePassphrase?: boolean) =>
    invoke<string>("remote_connect", { server, path: path ?? null, saveLogin: saveLogin ?? null, savePassphrase: savePassphrase ?? null }),
  remoteDisconnect: (location: string) => invoke<void>("remote_disconnect", { location }),
  remoteIsConnected: (location: string) => invoke<boolean>("remote_is_connected", { location }),
  remoteMkdir: (parent: string, name: string) => invoke<string>("remote_mkdir", { parent, name }),
  remoteCreateFile: (parent: string, name: string) => invoke<string>("remote_create_file", { parent, name }),
  remoteRename: (from: string, newName: string) => invoke<string>("remote_rename", { from, newName }),
  /** Copy items out of an archive into a folder, or (open) fetch one file to a temporary place and open it. */
  archiveCopyStart: (sources: string[], dest: string, open = false, remove = false) => claimed(invoke<number>("archive_copy_start", { sources, dest, open, remove })),
  /** Put things into an archive or move them inside it. `op` "move" takes the originals away afterwards. */
  archivePasteStart: (sources: string[], dest: string, op: "copy" | "move") => claimed(invoke<number>("archive_paste_start", { sources, dest, op })),
  archiveDelete: (locs: string[]) => invoke<void>("archive_delete", { locs }),
  archiveRename: (loc: string, newName: string) => invoke<string>("archive_rename", { loc, newName }),
  archiveCreate: (dir: string, name: string, folder: boolean) => invoke<string>("archive_create", { dir, name, folder }),
  /** Unpack items to a staging folder so real files can go on the system clipboard. */
  archiveStage: (sources: string[]) => invoke<string[]>("archive_stage", { sources }),
  /** Fetch server or phone items into real files; the finished job lists them (one per line) in its result. */
  remoteStageStart: (sources: string[], maxMb?: number, allowFolders?: boolean) => claimed(invoke<number>("remote_stage_start", { sources, maxMb: maxMb ?? null, allowFolders: allowFolders ?? null })),
  remoteCopyStart: (sources: string[], dest: string, mv: boolean, open = false) => claimed(invoke<number>("remote_copy_start", { sources, dest, mv, open })),
  remoteRemoveStart: (paths: string[]) => invoke<number>("remote_remove_start", { paths }),
  serversList: () => invoke<SavedServer[]>("servers_list"),
  serversSave: (entry: SavedServer, previousName?: string) => invoke<SavedServer[]>("servers_save", { entry, previousName: previousName ?? null }),
  serversRename: (oldName: string, newName: string) => invoke<SavedServer[]>("servers_rename", { oldName, newName }),
  serversRemove: (name: string) => invoke<SavedServer[]>("servers_remove", { name }),
  serversForgetHost: (host: string, port: number) => invoke<void>("servers_forget_host", { host, port }),
  sshCredentialsStatus: () => invoke<SshCredentialStatus>("ssh_credentials_status"),
  sshCredentialsLookup: (location: string) => invoke<SshCredentialLookup | null>("ssh_credentials_lookup", { location }),
  sshCredentialsClear: (clearKeys: boolean) => invoke<SavedServer[]>("ssh_credentials_clear", { clearKeys }),
  prefetch: (paths: string[]) => invoke<void>("prefetch", { paths }),
  recordVisit: (from: string | null, to: string) => invoke<string[]>("record_visit", { from, to }),
  predictForFolder: (path: string, from: string | null, limit?: number) =>
    invoke<FolderPrediction>("predict_for_folder", { path, from, limit }),
  accessProfile: () => invoke<AccessProfileSummary>("access_profile"),
  statMany: (paths: string[]) => invoke<LiveStat[]>("stat_many", { paths }),
  getDetails: (path: string) => invoke<Details>("get_details", { path }),
  getPermissions: (path: string) => invoke<FilePermissions>("get_permissions", { path }),
  setPermissions: (args: {
    path: string;
    readonly?: boolean;
    unixMode?: number;
    winAccount?: string;
    winKind?: string;
    winLevel?: string;
  }) => invoke<FilePermissions>("set_permissions", args),
  setFileAttributes: (args: { path: string; readonly?: boolean; hidden?: boolean; archive?: boolean }) =>
    invoke<Details>("set_file_attributes", args),
  /** `auto`: measured without being asked, so places that need a permission prompt are refused. */
  folderStats: (path: string, auto = false, forceLive = false) => invoke<FolderStats>("folder_stats", { path, auto, forceLive }),
  multiSelectionStats: (paths: string[], measureFolders: boolean, forceLive = false) =>
    invoke<MultiStats>("multi_selection_stats", { paths, measureFolders, forceLive }),
  hashFile: (path: string) => invoke<string>("hash_file", { path }),
  /** What files that share a name with other kinds (".ts", ".mod"…) really are: a look's name, "default" or "unknown". */
  sniffTypes: (paths: string[]) => invoke<string[]>("sniff_types", { paths }),
  thumbnail: (path: string, size: number, gen?: number) => invoke<ArrayBuffer>("thumbnail", { path, size, gen }),
  thumbsCancelGeneration: () => invoke<number>("thumbs_cancel_generation"),
  /** A whole file, for the app's own viewer (phones that cannot hand a file to another app). */
  readForView: (path: string) => invoke<ArrayBuffer>("read_for_view", { path }),
  getDrives: () => invoke<Drive[]>("get_drives"),
  getDevices: () => invoke<Device[]>("get_devices"),
  networkLink: () => invoke<NetworkLink>("network_link"),
  networkStatus: () => invoke<ConnectionState>("network_status"),
  networkHintSet: (kind: ConnectionKind | null, metered?: boolean, hotspot?: boolean) =>
    invoke<void>("network_hint_set", { kind, metered, hotspot }),
  accessStatus: (recheck = false) => invoke<AccessStatus>("access_status", { recheck }),
  accessOpenPane: (pane: "fullDisk" | "files" | "photos" | "media") => invoke<void>("access_open_pane", { pane }),
  accessRevealApp: () => invoke<void>("access_reveal_app"),
  accessResetGrant: (interactive?: boolean) => invoke<void>("access_reset_grant", { interactive }),
  accessAskFolders: () => invoke<AskResult>("access_ask_folders"),
  restartApp: () => invoke<void>("restart_app"),
  connectDevice: (id: string) => invoke<string | null>("connect_device", { id }),
  openDeviceInSystem: (open: string) => invoke<void>("open_device_in_system", { open }),
  knownFolders: () => invoke<{ label: string; path: string }[]>("known_folders"),
  indexStatus: () => invoke<IndexStatus>("index_status"),
  indexMemoryEstimate: () => invoke<IndexMemoryEstimate>("index_memory_estimate"),
  reindex: () => invoke<void>("reindex"),
  search: (query: string, scope: string | null, id: number) => invoke<SearchResponse>("search", { query, scope, id }),
  analysisSnapshot: (path: string) => invoke<AnalysisResult | null>("analysis_snapshot", { path }),
  analyzeStart: (path: string) => invoke<void>("analyze_start", { path }),
  analyzeCancel: (path: string) => invoke<void>("analyze_cancel", { path }),
  frequentFolders: (limit: number, policy?: { window: number; timeWeight: number; minVisits: number; recencyBias: number }) =>
    invoke<string[]>("frequent_folders", { limit, policy }),
  frequentSeed: (paths: string[], count: number) => invoke<void>("frequent_seed", { paths, count }),
  frequentForget: (path: string) => invoke<void>("frequent_forget", { path }),
  trashPaths: (paths: string[]) => invoke<void>("trash_paths", { paths }),
  restoreFromTrash: (paths: string[]) => invoke<number>("restore_from_trash", { paths }),
  trashList: () => invoke<Bin>("trash_list"),
  trashRestore: (ids: string[], parents: string[]) => invoke<number>("trash_restore", { ids, parents }),
  trashPurge: (ids: string[]) => invoke<number>("trash_purge", { ids }),
  trashEmpty: () => invoke<number>("trash_empty"),
  archiveStart: (action: "compress" | "extract", paths: string[], here = false) => claimed(invoke<number>("archive_start", { action, paths, here })),
  watchDirs: (dirs: string[]) => invoke<void>("watch_dirs", { dirs }),
  checkConflicts: (sources: string[], destDir: string) =>
    invoke<string[]>("check_conflicts", { sources, destDir }),
  transferStart: (spec: TransferSpec) => claimed(invoke<number>("transfer_start", { spec })),
  /** Put files on the system clipboard, so other programs can paste them. */
  clipboardSetFiles: (paths: string[]) => invoke<void>("clipboard_set_files", { paths }),
  clipboardGetFiles: () => invoke<string[]>("clipboard_get_files"),
  /** What another program put on the clipboard: paths, whether it was a Cut, and files that exist only inside that program. */
  clipboardGet: () => invoke<{ paths: string[]; cut: boolean; virtualFiles: boolean }>("clipboard_get"),
  clipboardClear: () => invoke<void>("clipboard_clear"),
  clipboardStageVirtual: () => invoke<string[]>("clipboard_stage_virtual"),
  /** Icon collections: what can be installed (with sizes), an installed one's icons, a look over the network, and removing. */
  iconPacksList: () => invoke<PackList>("icon_packs_list"),
  iconPackRead: (id: string) => invoke<string>("icon_pack_read", { id }),
  /** Search collections that are not installed, over the network: a few matches and the number of matches for each. */
  iconPacksSearch: (ids: string[], query: string, per: number) => invoke<{ hits: { id: string; total: number; pack: string }[]; failed: string | null }>("icon_packs_search", { ids, query, per }),
  iconPackPreview: (id: string, query: string, count: number) => invoke<{ pack: string; total: number }>("icon_pack_preview", { id, query, count }),
  iconPackInstall: (id: string) => invoke<PackList>("icon_pack_install", { id }),
  iconPackRemove: (id: string) => invoke<PackList>("icon_pack_remove", { id }),
  iconPacksClear: () => invoke<PackList>("icon_packs_clear"),
  /** Start the system drag with these files, to drop them into another program. */
  dragOut: (paths: string[]) => invoke<void>("drag_out", { paths }),
  crashReport: (kind: string, message: string) => invoke<void>("crash_report", { kind, message }),
  activityLog: (after?: number) => invoke<ActivitySnapshot>("activity_log", { after }),
  activityClear: () => invoke<void>("activity_clear"),
  activityExport: () => invoke<string>("activity_export"),
  activityNote: (level: "info" | "warn" | "error", area: string, what: string, detail = "") => invoke<void>("activity_note", { level, area, what, detail }),
  crashLogs: () => invoke<CrashLog[]>("crash_logs"),
  crashLogRead: (name: string) => invoke<string>("crash_log_read", { name }),
  crashPreview: (name: string, includeMetrics = true, excludedMetrics: string[] = []) =>
    invoke<BugReportPreview>("crash_preview", { name, includeMetrics, excludedMetrics }),
  crashSend: (name: string, includeMetrics = true, excludedMetrics: string[] = []) =>
    invoke<string>("crash_send", { name, includeMetrics, excludedMetrics }),
  featureRequestStatus: () => invoke<FeatureRequestStatus>("feature_request_status"),
  featureRequestSend: (text: string, includeMetrics: boolean, excludedMetrics: string[]) =>
    invoke<FeatureRequestStatus>("feature_request_send", { text, includeMetrics, excludedMetrics }),
  crashFolder: () => invoke<string>("crash_folder"),
  crashOpenFolder: () => invoke<void>("crash_open_folder"),
  saveTextFile: (name: string, variants: { label: string; ext: string; contents: string }[]) => invoke<string | null>("save_text_file", { name, variants }),
  crashLogSave: (name: string) => invoke<string | null>("crash_log_save", { name }),
  crashLogSaveTo: (name: string, destPath: string) => invoke<string>("crash_log_save_to", { name, destPath }),
  crashLogDelete: (name: string) => invoke<CrashLog[]>("crash_log_delete", { name }),
  crashPrevious: () => invoke<string | null>("crash_previous"),
  transferResolve: (id: number, answer: "skip" | "replace" | "keepBoth", all: boolean) =>
    invoke<void>("transfer_resolve", { id, answer, all }),
  transferForceStop: (id: number) => invoke<void>("transfer_force_stop", { id }),
  updateCheck: () => invoke<UpdateInfo>("update_check"),
  updateStatus: () => invoke<UpdateInfo>("update_status"),
  updateDownload: () => invoke<number>("update_download"),
  updateInstall: () => invoke<void>("update_install"),
  updateDiscard: () => invoke<void>("update_discard"),
  updateInstallManual: () => invoke<void>("update_install_manual"),
  updateForgetFailure: () => invoke<void>("update_forget_failure"),
  transferAdjust: (id: number, what: "speed" | "priority" | "time" | "startNow" | "skipFolder", value?: string, stop?: boolean) =>
    invoke<void>("transfer_adjust", { id, what, value, stop }),
  getDataLimitsStatus: () => invoke<DataLimitsStatus>("get_data_limits_status"),
  resetDataLimitWindow: () => invoke<WindowBudgetSnapshot>("reset_data_limit_window"),
  transferControl: (id: number, action: "pause" | "resume" | "cancel") =>
    invoke<void>("transfer_control", { id, action }),
  checkAccess: (job: Job) => invoke<AccessCheck>("check_access", { job }),
  elevatedStart: (job: Job) => claimed(invoke<number>("elevated_start", { job })),
  deleteStart: (paths: string[], permanent: boolean) => claimed(invoke<number>("delete_start", { paths, permanent })),
  deleteControl: (id: number, action: "cancel") => invoke<void>("delete_control", { id, action }),
  showProperties: (paths: string[]) => invoke<boolean>("show_properties", { paths }),
  openOsProperties: (paths: string[], page?: "General" | "Security") =>
    invoke<boolean>("open_os_properties", { paths, page }),
  historyInfo: () => invoke<HistoryInfo>("history_info"),
  transferMethods: () => invoke<MethodsReport>("transfer_methods"),
  toolRun: (id: number, spec: ToolSpec) => invoke<unknown>("tool_run", { id, spec }),
  toolCancel: (id: number) => invoke<void>("tool_cancel", { id }),
  viewInfo: (path: string) => invoke<ViewInfo>("view_info", { path }),
  /** A piece of a file (at most 4 MB). */
  viewRead: async (path: string, offset: number, len: number): Promise<Uint8Array> => {
    const b64 = await invoke<string>("view_read", { path, offset, len });
    return Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  },
  previewExternal: (path: string, engine: string) => invoke<boolean>("preview_external", { path, engine }),
  viewFind: (id: number, path: string, needle: Uint8Array, start: number, backward: boolean, asciiCi: boolean) => {
    let s = "";
    for (let i = 0; i < needle.length; i++) s += String.fromCharCode(needle[i]);
    return invoke<number | null>("view_find", { id, path, needle: btoa(s), start, backward, asciiCi });
  },
  termInfo: () => invoke<TermInfo>("term_info"),
  termList: () => invoke<TermSession[]>("term_list"),
  termSpawn: (cwd: string, cols: number, rows: number, title: string | null, elevated: boolean) => invoke<string>("term_spawn", { cwd, cols, rows, title, elevated }),
  termAttach: (sid: string) => invoke<{ data: string; info: TermSession }>("term_attach", { sid }),
  termInput: (sid: string, data: string) => invoke<void>("term_input", { sid, data }),
  termResize: (sid: string, cols: number, rows: number) => invoke<void>("term_resize", { sid, cols, rows }),
  termDo: (action: "kill" | "remove" | "clear" | "title" | "cwd", sid: string, title?: string) => invoke<void>("term_do", { action, sid, title: title ?? null }),
  termOpenUrl: (url: string) => invoke<void>("term_open_url", { url }),
  termWindow: (sid: string, x?: number, y?: number) => invoke<void>("open_terminal_window", { sid, x, y }),
  termPopout: (sid: string) => invoke<void>("term_popout", { sid }),
  termTranscript: (sid: string, forget: boolean) => invoke<string | null>("term_transcript", { sid, forget }),
  termSweepTranscripts: (keep: string[]) => invoke<void>("term_sweep_transcripts", { keep }),
  columnValues: (dir: string, names: string[], keys: string[]) => invoke<{ name: string; values: Record<string, string> }[]>("column_values", { dir, names, keys }),
  /** Sign in again to existing network drives (Windows) with a new login: one result per drive. */
  networkRelogin: (mounts: string[], user: string, password: string) => invoke<{ mount: string; ok: boolean; error: string | null }[]>("network_relogin", { mounts, user, password }),
  networkMap: (remote: string, letter: string | null, user?: string, password?: string) => invoke<string | null>("network_map", { remote, letter, user: user || null, password: password || null }),
  networkDisconnect: (mount: string) => invoke<void>("network_disconnect", { mount }),
  driveEject: (mount: string) => invoke<void>("drive_eject", { mount }),
  renameItem: (path: string, newName: string) => invoke<string>("rename_item", { path, newName }),
  renameBatch: (batchId: number, dir: string, rounds: RenameStep[][], tempPrefix?: string) =>
    invoke<RenameBatchResult>("rename_batch", { batchId, dir, rounds, tempPrefix: tempPrefix ?? null }),
  extractVideoFrame: (path: string, percent?: number) =>
    invoke<string>("extract_video_frame", { path, percent: percent ?? null }),
  renameByCopy: (path: string, newName: string) => claimed(invoke<number>("rename_by_copy", { path, newName })),
  createItem: (dir: string, name: string, folder: boolean) =>
    invoke<string>("create_item", { dir, name, folder }),
  /** Resolves with the name of the program used when it was picked as the likely one (the system had none set). */
  openItem: (path: string) => invoke<string | null>("open_item", { path }),
  remoteIsText: (path: string) => invoke<boolean>("remote_is_text", { path }),
  remoteOpenVscode: (path: string) => invoke<void>("remote_open_vscode", { path }),
  openChoices: (path: string) => invoke<OpenChoices>("open_choices", { path }),
  defaultApp: (path: string, icon: boolean) => invoke<Opener>("default_app", { path, icon }),
  installedApps: (path: string) => invoke<OpenApp[]>("installed_apps", { path }),
  openWithApp: (path: string, app: string, always: boolean) => invoke<void>("open_with_app", { path, app, always }),
  openSystemChooser: (path: string) => invoke<void>("open_system_chooser", { path }),
  openTerminal: (path: string, mode: TerminalMode, shell?: string, loginShell?: string) => invoke<void>("open_terminal", { path, mode, shell: shell ?? null, loginShell: loginShell ?? null }),
  getSettings: () => invoke<Settings>("get_settings"),
  setSettings: (settings: Settings) => invoke<void>("set_settings", { settings }),
  getSession: () => invoke<Session>("get_session"),
  saveSession: (session: Session) => invoke<void>("save_session", { session }),
  appInfo: () => invoke<AppInfo>("app_info"),
  smartClearScan: (drive: string | null, options: ClearOptions) => invoke<ClearReport>("smart_clear_scan", { drive, options }),
  smartClearCancel: () => invoke<void>("smart_clear_cancel"),
  takeLaunch: () => invoke<Launch[]>("take_launch"),
  defaultFmStatus: () => invoke<DefaultFmStatus>("default_fm_status"),
  defaultFmSet: (on: boolean) => invoke<DefaultFmStatus>("default_fm_set", { on }),
  shellMenu: (paths: string[], background: boolean, maxAgeSecs?: number) => invoke<ShellItem[]>("shell_menu", { paths, background, maxAgeSecs }),
  shellInvoke: (paths: string[], background: boolean, id: number, label: string) => invoke<void>("shell_invoke", { paths, background, id, label }),
  createShortcut: (path: string) => invoke<string>("create_shortcut", { path }),
  importAsset: (kind: AssetKind, path: string) => invoke<string>("import_asset", { kind, path }),
  listFonts: () => invoke<{ name: string; fixedWidth: boolean }[]>("list_fonts"),
  listAssets: (kind: AssetKind) => invoke<Asset[]>("list_assets", { kind }),
  readAsset: (kind: AssetKind, name: string) => invoke<ArrayBuffer>("read_asset", { kind, name }),
  deleteAsset: (kind: AssetKind, name: string) => invoke<void>("delete_asset", { kind, name }),
  folderFill: (paths: string[]) => invoke<("empty" | "onlyFolders" | "files")[]>("folder_fill", { paths }),
  thumbsPrewarm: (paths: string[], size: number) => invoke<void>("thumbs_prewarm", { paths, size }),
  runProgram: (program: string, args: string[], cwd: string | null) => invoke<void>("run_program", { program, args, cwd }),
  runCustomAction: (id: string, paths: string[]) => invoke<void>("run_custom_action", { id, paths }),
  configFolder: () => invoke<string | null>("config_folder"),
  importSettings: (json: string) => invoke<Settings>("import_settings", { json }),
  resolvePath: (input: string) => invoke<{ path: string; isDir: boolean }>("resolve_path", { input }),
  systemReport: (refresh = false) => invoke<FullReport>("system_report", { refresh }),
  smartctlInstalled: () => invoke<boolean>("smartctl_installed"),
  installSmartmontools: () => invoke<void>("install_smartmontools"),
  refreshMediaTools: () => invoke<MediaTools>("refresh_media_tools"),
  installMediaTool: (tool: "ffmpeg" | "mediainfo") => invoke<MediaTools>("install_media_tool", { tool }),
  tasksList: () => invoke<TasksListing>("tasks_list"),
  tasksSave: (task: Task) => invoke<Task>("tasks_save", { task }),
  tasksDelete: (id: string) => invoke<void>("tasks_delete", { id }),
  tasksRun: (id: string, admin = false) => invoke<void>("tasks_run", { id, admin }),
  tasksCancel: (id: string) => invoke<boolean>("tasks_cancel", { id }),
  tasksPreview: (task: Task) => invoke<Preview>("tasks_preview", { task }),
  tasksHistory: (id: string | null, limit = 200) => invoke<RunRecord[]>("tasks_history", { id, limit }),
  tasksStats: (id: string | null) => invoke<StatsReply>("tasks_stats", { id }),
  tasksClearHistory: (id: string | null) => invoke<void>("tasks_clear_history", { id }),
  tasksExport: (path: string) => invoke<number>("tasks_export", { path }),
  tasksImport: (path: string) => invoke<number>("tasks_import", { path }),
  autostartGet: () => invoke<boolean>("autostart_get"),
  autostartSet: (on: boolean) => invoke<void>("autostart_set", { on }),
  diskSmartAdmin: (device: string) => invoke<FullReport>("disk_smart_admin", { device }),
  resourceUsage: () => invoke<ResourceUsage>("resource_usage"),
  compactMemory: (aggressive = true) => invoke<[number, number]>("compact_memory", { aggressive }),
  webviewMemoryHint: (lowMemory: boolean, suspend: boolean, trimBackend: "none" | "soft" | "aggressive") =>
    invoke<void>("webview_memory_hint", { lowMemory, suspend, trimBackend }),
  locksList: () => invoke<LocksState>("locks_list"),
  lockAdd: (path: string, passcode: string, mainPassword?: string) => invoke<LocksState>("lock_add", { path, passcode, mainPassword }),
  lockUnlock: (path: string, passcode: string) => invoke<boolean>("lock_unlock", { path, passcode }),
  lockRemove: (id: string, secret: string) => invoke<LocksState>("lock_remove", { id, secret }),
  deleteGuardStatus: () => invoke<boolean>("delete_guard_status"),
  deleteGuardSet: (old: string, next: string) => invoke<boolean>("delete_guard_set", { old, new: next }),
  deleteGuardCheck: (secret: string) => invoke<boolean>("delete_guard_check", { secret }),
  lockSetMain: (old: string, next: string) => invoke<LocksState>("lock_set_main", { old, new: next }),
  locksRelock: () => invoke<LocksState>("locks_relock"),
  openTransfersWindow: () => invoke<void>("open_transfers_window"),
  openWindow: (location: string, x?: number, y?: number) => invoke<void>("open_window", { location, x, y }),
  /** Drop a tab on another window's tab bar. True when one took it. */
  shareStart: (path: string, minutes: number, maxDownloads: number, lan: boolean, internet = false) => invoke<ShareInfo>("share_start", { path, minutes, maxDownloads, lan, internet }),
  shareInternetAvailable: () => invoke<boolean>("share_internet_available"),
  shareStop: (id: string) => invoke<void>("share_stop", { id }),
  shareList: () => invoke<ShareInfo[]>("share_list"),
  tabHover: (x: number, y: number, width: number, active: boolean) => invoke<void>("tab_hover", { x, y, width, active }),
  dropTab: (location: string, x: number, y: number, closeSource: boolean) => invoke<boolean>("drop_tab", { location, x, y, closeSource }),
  /** This window was held over another one: hand over what tabs it has (it minimizes), for the other to offer to take. */
  mergeOffer: (target: string, tabs: { id: string; location: string }[]) => invoke<void>("merge_offer", { target, tabs }),
  /** Nothing was taken: bring the dragged window back. */
  mergeCancel: (source: string) => invoke<void>("merge_cancel", { source }),
  /** These tabs of `source` were taken. */
  mergeDone: (source: string, ids: string[]) => invoke<void>("merge_done", { source, ids }),
  openSettingsWindow: () => invoke<void>("open_settings_window"),
  openMetricsWindow: () => invoke<void>("open_metrics_window"),
  reattach: (kind: "settings" | "transfers" | "terminal", payload?: unknown) => invoke<void>("reattach", { kind, payload }),
  metricsSetActive: (client: string, active: boolean) => invoke<void>("metrics_set_active", { client, active }),
  metricsReset: () => invoke<void>("metrics_reset"),
  metricsSnapshot: () => invoke<MetricsSnapshot>("metrics_snapshot"),
  metricsCollectAdmin: () => invoke<PrivilegedMetrics>("metrics_collect_admin"),
  metricsSaveFile: (folder: string, filename: string, content: string, append = false) =>
    invoke<string>("metrics_save_file", { folder, filename, content, append }),
  folderSizesStart: (dir: string, names: string[], refresh: boolean, policy: SizePolicy) => invoke<void>("folder_sizes_start", { dir, names, refresh, policy }),
  cacheUsage: () => invoke<CacheEntry[]>("cache_usage"),
  cacheUsageActive: (watchIds?: string[]) => invoke<CacheEntry[]>("cache_usage_active", { watchIds }),
  directoryStorageProfile: (path: string) => invoke<DirectoryStorageProfile>("directory_storage_profile", { path }),
  clearCache: (id: string) => invoke<void>("clear_cache", { id }),
  clearCacheFor: (path: string) => invoke<ForgetReport>("clear_cache_for", { path }),
};

/** How remembered folder sizes are used. */
export interface SizePolicy {
  remember: boolean;
  freshSecs: number;
  maxEntries: number;
}

export interface FrontierFolderStatsItem {
  path: string;
  stats: FolderStats;
}

export interface FrontierWarmSizes {
  folderSizes: FolderSize[];
  folderStats: FrontierFolderStatsItem[];
}

export interface FolderSize {
  /** A remembered size; a fresh measurement may follow. */
  cached?: boolean;
  dir: string;
  name: string;
  bytes: number;
  files: number;
  /** False when the scan hit its limit: the size is a minimum. */
  complete: boolean;
}

export interface IndexMemoryEstimate {
  diskBytes: number;
  totalEntries: number;
  estimatedFullRamBytes: number;
  inMemoryBytes: number;
  inMemoryEntries: number;
  systemTotalBytes: number;
  systemPercent: number;
}

export interface DirectorySectionProfile {
  id: string;
  label: string;
  items: number;
  featureTotalItems: number;
  inMemoryItems: number;
  memoryPercent: number;
  memoryBytes: number;
  diskBytes: number;
  shareOfFeaturePercent: number;
  shareOfDirectoryPercent: number;
  predictedPossiblePercent: number;
}

export interface DirectoryStorageProfile {
  path: string;
  excluded: boolean;
  totalItems: number;
  inMemoryItems: number;
  memoryPercent: number;
  totalMemoryBytes: number;
  totalDiskBytes: number;
  estimatedPossibleItems: number;
  predictedOverallPercent: number;
  sections: DirectorySectionProfile[];
}

export interface TelemetryMetric {
  id: string;
  label: string;
  value: string;
}

export interface FeatureRequestStatus {
  canSend: boolean;
  lastSentAt: number | null;
  nextAllowedAt: number | null;
  metrics: TelemetryMetric[];
}

export interface BugReportPreview {
  name: string;
  metrics: TelemetryMetric[];
  previewText: string;
}

export interface UpdateLatest {
  /** Where it was found: a published release, or a workflow run's build. */
  source: "release" | "actions";
  version: string | null;
  runId: number;
  artifactId: number;
  sha: string;
  branch: string;
  createdAt: string;
  size: number;
  name?: string;
  downloadUrl?: string;
}

export interface UpdateInfo {
  status: "off" | "current" | "available" | "unknown" | "unsupported" | "error";
  version: string;
  sha: string | null;
  latest: UpdateLatest | null;
  ready: { sha: string; createdAt: string; kind: string } | null;
  message: string;
  /** The last update did not take effect: the app came back as the same build. */
  failed?: { key: string; note: string; installer: string; fromVersion: string; fromSha: string | null } | null;
  tokenSet: boolean;
  lastCheck: number;
}

/** One shell kept by the terminal host. */
export interface TermSession {
  sid: string;
  title: string;
  cwd: string;
  program: string;
  cols: number;
  rows: number;
  alive: boolean;
  exit: number | null;
  elevated: boolean;
  created: number;
  bytes: number;
}

export interface TermInfo {
  appElevated: boolean;
  os: string;
  windowsBuild: number;
  defaultShell: string;
}

// ---- File tools (compare, duplicates, search in files, split…) and the viewer ------------------

export interface DiffRow { kind: "same" | "changed" | "removed" | "added"; aNo: number | null; a: string; bNo: number | null; b: string }
export type FileCompare =
  | { result: "identical"; size: number }
  | { result: "binary"; aSize: number; bSize: number; firstDiff: number | null }
  | { result: "text"; rows: DiffRow[]; changed: number; added: number; removed: number; truncated: boolean };
export interface DirSide { size: number; modified: number; isDir: boolean }
export interface DirDiff { rel: string; status: "leftOnly" | "rightOnly" | "leftNewer" | "rightNewer" | "different" | "typeMismatch"; left: DirSide | null; right: DirSide | null }
/** `leftRoot` / `rightRoot` are the folders really compared (a temporary one when that side is an archive, named in `leftArchive` / `rightArchive`). */
export interface DirCompare { entries: DirDiff[]; same: number; truncated: boolean; leftRoot?: string; rightRoot?: string; leftArchive?: string | null; rightArchive?: string | null }
export interface DupGroup { size: number; files: { path: string; modified: number }[] }
export interface GrepOpts { pattern: string; regex: boolean; caseSensitive: boolean; wholeWord: boolean; masks: string; includeArchives: boolean; includeHidden: boolean; includeBinary: boolean; maxFileSize: number; maxHits: number }
export interface GrepHit { path: string; entry: string | null; line: number; text: string }
export interface GrepSummary { files: number; hits: number; truncated: boolean }
export interface ConvertOpts { format: string; quality: number; maxWidth?: number | null; maxHeight?: number | null; percent?: number | null; outDir?: string | null; suffix: string; overwrite: boolean }
export interface ConvertResult { path: string; out: string | null; error: string | null }
export type ToolSpec =
  | { kind: "split"; src: string; destDir: string; partSize: number }
  | { kind: "join"; first: string; destDir: string }
  | { kind: "encode"; src: string; destDir: string; encoding: "uue" | "xxe" | "base64" }
  | { kind: "decode"; src: string; destDir: string }
  | { kind: "compareFiles"; a: string; b: string; opts: { ignoreWhitespace: boolean; ignoreCase: boolean } }
  | { kind: "compareDirs"; left: string; right: string; opts: { recursive: boolean; byContent: boolean; includeHidden: boolean } }
  | { kind: "duplicates"; roots: string[]; opts: { by: "content" | "nameSize" | "size"; minSize: number; includeHidden: boolean } }
  | { kind: "grep"; roots: string[]; opts: GrepOpts }
  | { kind: "convert"; paths: string[]; opts: ConvertOpts };
export interface ViewInfo { name: string; size: number; modified: number | null }

export interface BackendEvents {
  "tool-progress": { id: number; done: number; total: number; note: string };
  "tool-hits": { id: number; hits: GrepHit[] };
  "term-out": { sid: string; data: string };
  "term-exit": { sid: string; code: number | null };
  "term-sessions": null;
  "update-available": UpdateInfo;
  "update-ready": UpdateInfo;
  "update-failed": UpdateInfo;
  "transfer-progress": Progress;
  "delete-progress": DeleteProgress;
  "rename-progress": RenameProgress;
  "job-adopted": number[];
  "job-finished": JobFinished;
  "analysis-progress": AnalysisProgress;
  "analysis-done": AnalysisResult;
  "analysis-partial": AnalysisResult;
  "analysis-failed": [string, string];
  "dir-updated": Listing;
  "dir-chunk": DirChunk;
  "folder-size": FolderSize;
  "folder-stats-progress": { path: string; stats: FolderStats };
  "folder-stats-updated": { path: string; stats: FolderStats };
  "multi-stats-updated": { key: string; stats: MultiStats };
  "fs-changed": string[];
  "fs-activity": { dirs: string[]; files: string[] };
  "index-status": IndexStatus;
  "budget-changed": Budget;
  "tray-dormant": boolean;
  "rendering-changed": RenderingStatus;
  /** A drive was connected or removed, or the free space moved. */
  "drives-changed": { drives: Drive[]; devices: Device[]; added: string[]; removed: string[] };
  "search-hits": { id: number; hits: Hit[]; scanned: number; done: boolean };
  detached: { kind: "settings" | "transfers" | string; open: boolean };
  reattach: { kind: "settings" | "transfers" | string; payload?: unknown };
  "open-setup": undefined;
  "tab-drop": { location: string; x: number; y: number };
  /** Another window is dragging a tab over this one (x is null once it leaves). */
  "tab-hover": { x: number | null; w: number };
  /** A window is being held over this one (on), or was moved away (off). */
  "merge-hover": { on: boolean };
  /** This window was held still over another: say what tabs it has. */
  "merge-offer-request": { target: string };
  /** Another window was dropped here: these are its tabs. */
  "merge-offer": { source: string; tabs: { id: string; location: string }[] };
  /** The other window took these tabs: let them go. */
  "merge-release": { ids: string[] };
  "settings-changed": Settings;
  "smart-clear-progress": ClearProgress;
  /** Another app asked for a folder; collect it with `takeLaunch`. */
  launch: null;
  "tasks-changed": null;
  "task-started": { id: string; reason: string };
  "task-progress": { id: string; progress: TaskProgress };
  "task-finished": RunRecord;
  "task-notice": string;
  /** An icon collection is being downloaded. */
  "icon-pack-progress": { id: string; phase: "connecting" | "downloading" | "saving"; done: number; total: number };
}

export function on<K extends keyof BackendEvents>(
  event: K,
  handler: (payload: BackendEvents[K]) => void,
): Promise<UnlistenFn> {
  return listen<BackendEvents[K]>(event, (e) => handler(e.payload));
}

// ---- About page ------------------------------------------------------------

export interface Lifespan {
  summary: string;
  yearsLeft: number | null;
  basis: "projection" | "rule of thumb" | string;
}
export interface DiskFact {
  label: string;
  value: string;
}
export interface SmartAttr {
  id: number;
  name: string;
  value: number | null;
  worst: number | null;
  threshold: number | null;
  raw: string;
  failing: boolean;
}
export interface PhysicalDisk {
  device: string;
  facts: DiskFact[];
  attributes: SmartAttr[];
  needsAdmin: boolean;
  name: string;
  model: string;
  kind: string;
  bus: string | null;
  size: number;
  health: string | null;
  temperatureC: number | null;
  powerOnHours: number | null;
  wearPercent: number | null;
  bytesWritten: number | null;
  reallocatedSectors: number | null;
  mediaErrors: number | null;
  lifespan: Lifespan | null;
  source: string;
}
export interface BatteryInfo {
  percent: number;
  state: string;
  healthPercent: number | null;
  cycles: number | null;
  vendor: string | null;
  model: string | null;
  technology: string | null;
  designWh: number | null;
  fullWh: number | null;
  lifespan: Lifespan | null;
}
export interface SystemReport {
  os: { name: string; version: string; kernel: string; arch: string; host: string; uptimeSecs: number; desktop: string | null };
  machine: { manufacturer: string | null; model: string | null; board: string | null; firmware: string | null };
  cpu: { brand: string; vendor: string; physicalCores: number | null; logical: number; mhz: number };
  memory: { total: number; available: number; swapTotal: number; swapUsed: number; modules: string[] };
  gpus: string[];
  battery: BatteryInfo | null;
  disks: PhysicalDisk[];
  software: { processCount: number; biggest: { name: string; memory: number }[]; ownMemory: number };
  notes: string[];
}
export interface FullReport {
  app: {
    version: string;
    license: string;
    profile: string;
    arch: string;
    os: string;
    tauri: string;
    webview: string | null;
    startedSecsAgo: number;
    settingsDir: string;
    cacheDir: string;
  };
  system: SystemReport;
  /** Unix seconds when the hardware was read, if this is a saved copy. */
  cachedAt: number | null;
}

export interface SubprocessUsage {
  pid: number;
  name: string;
  role: string;
  memoryBytes: number;
  cpuPercent: number;
}

export interface ResourceUsage {
  cpuPercent: number;
  memoryBytes: number;
  virtualBytes: number;
  diskReadTotal: number;
  diskWriteTotal: number;
  threads: number;
  cpus: number;
  systemTotalBytes: number;
  systemAvailableBytes: number;
  storedDiskBytes: number;
  cachedMemoryBytes: number;
  webviewMemoryBytes: number;
  webviewCpuPercent: number;
  webviewProcesses: SubprocessUsage[];
}

export interface LockInfo {
  id: string;
  path: string;
  open: boolean;
}
export interface LocksState {
  hasMain: boolean;
  locks: LockInfo[];
}

export interface NetIfaceMetric {
  name: string;
  rxPerSec: number;
  txPerSec: number;
  totalRx: number;
  totalTx: number;
  packetsRx: number;
  packetsTx: number;
  errorsRx: number;
  errorsTx: number;
}

export interface TempMetric {
  label: string;
  celsius: number;
  maxCelsius: number | null;
  criticalCelsius: number | null;
}

export interface DiskVolumeMetric {
  name: string;
  mount: string;
  fs: string;
  kind: string;
  totalBytes: number;
  availableBytes: number;
  readOnly: boolean;
}

export interface RemoteEndpointMetric {
  url: string;
  host: string;
  port: number;
  idleConnections: number;
  rttMs: number | null;
}

export interface OpLatencySummary {
  op: string;
  count: number;
  errors: number;
  lastMs: number;
  avgMs: number;
  p95Ms: number;
  maxMs: number;
  expectedMs: number;
  samplesMs: number[];
}

export interface RecentOpEvent {
  seq: number;
  op: string;
  detail: string;
  durationMs: number;
  ok: boolean;
  ageMs: number;
}

export interface TelemetryReport {
  operations: OpLatencySummary[];
  recent: RecentOpEvent[];
}

export interface MetricsSnapshot {
  sampledAtMs: number;
  isElevated: boolean;
  canElevate: boolean;
  osName: string;
  kernelVersion: string;
  uptimeSecs: number;
  loadAvg: [number, number, number];
  cpuPercent: number;
  perCoreCpu: number[];
  cpuFreqMhz: number;
  physicalCores: number;
  logicalCores: number;
  memoryTotalBytes: number;
  memoryUsedBytes: number;
  memoryAvailableBytes: number;
  swapTotalBytes: number;
  swapUsedBytes: number;
  appPid: number;
  appUptimeSecs: number;
  appCpuPercent: number;
  appMemoryBytes: number;
  appVirtualBytes: number;
  appThreads: number;
  appHandles: number;
  appDiskReadPerSec: number;
  appDiskWritePerSec: number;
  appDiskReadTotal: number;
  appDiskWriteTotal: number;
  netRxPerSec: number;
  netTxPerSec: number;
  netTotalRx: number;
  netTotalTx: number;
  interfaces: NetIfaceMetric[];
  remoteReadPerSec: number;
  remoteWritePerSec: number;
  remoteReadTotal: number;
  remoteWriteTotal: number;
  remotes: RemoteEndpointMetric[];
  indexEntries: number;
  indexMemoryBytes: number;
  indexState: string;
  listingsCached: number;
  listingsMemoryBytes: number;
  folderSizesCached: number;
  folderSizesMemoryBytes: number;
  activeTransfers: number;
  activeDeletes: number;
  activeAnalyses: number;
  activeShares: number;
  watchedDirs: number;
  openTerminals: number;
  thumbWorkersBusy: number;
  thumbWorkersTotal: number;
  slowWorkersBusy: number;
  slowWorkersTotal: number;
  disks: DiskVolumeMetric[];
  temperatures: TempMetric[];
  telemetry: TelemetryReport;
}

export interface AdminKernelMetrics {
  nonPagedPoolBytes: number | null;
  pagedPoolBytes: number | null;
  commitBytes: number | null;
  commitLimitBytes: number | null;
  pageFaultsPerSec: number | null;
  contextSwitchesPerSec: number | null;
  systemCallsPerSec: number | null;
  interruptPercent: number | null;
  dpcPercent: number | null;
}

export interface AdminDiskPerf {
  name: string;
  queueLength: number;
  avgReadMs: number;
  avgWriteMs: number;
  busyPercent: number;
}

export interface AdminSocketSummary {
  tcpEstablished: number;
  tcpListening: number;
  tcpTimeWait: number;
  tcpTotal: number;
  udpEndpoints: number;
}

export interface AdminGpuMetric {
  name: string;
  dedicatedUsedBytes: number;
  sharedUsedBytes: number;
  enginePercent: number | null;
}

export interface AdminThermalZone {
  name: string;
  celsius: number;
}

export interface PrivilegedMetrics {
  collectedAtMs: number;
  elevatedIdentity: string;
  kernel: AdminKernelMetrics;
  physicalDisks: AdminDiskPerf[];
  sockets: AdminSocketSummary;
  thermalZones: AdminThermalZone[];
  gpuAdapters: AdminGpuMetric[];
  notes: string[];
}

export interface PredictedFile {
  path: string;
  name: string;
  confidence: number;
  reason: string;
}

export interface PredictedFolder {
  path: string;
  name: string;
  confidence: number;
  reason: string;
}

export interface FolderPrediction {
  deviated: boolean;
  folders: PredictedFolder[];
  files: PredictedFile[];
}

export interface ProfileItem {
  path: string;
  name: string;
  parent: string;
  score: number;
  hits: number;
  sharePct: number;
}

export interface ProfileTransition {
  from: string;
  to: string;
  probability: number;
  score: number;
}

export interface ProfileExtension {
  ext: string;
  score: number;
  sharePct: number;
}

export interface AccessProfileSummary {
  totalFolderVisits: number;
  totalFileOpens: number;
  trackedFolders: number;
  trackedFiles: number;
  trackedTransitions: number;
  topFolders: ProfileItem[];
  topFiles: ProfileItem[];
  topTransitions: ProfileTransition[];
  topExtensions: ProfileExtension[];
}
