// Transfers and deletes. By default each job is a small card; the expand
// button turns the stack into one larger window that holds every job, with a
// speed graph for the selected one.

import { useEffect, useId, useMemo, useRef, useState } from "react";
import { api, type DeleteProgress, type Progress } from "../api";
import { retryFailedItems, retryTransferAsAdmin, useStore, type Sample } from "../store";
import { reportFiles, reportOf } from "../util/jobReport";
import { formatCount, formatDuration, formatEta, formatRate, formatSize } from "../util/format";
import { baseName } from "../util/path";
import { computeTransferTimeSplit } from "../util/transferSplit";
import { failedGroups, folderOf } from "../util/retryFailed";
import { adv } from "../settings/advanced";
import { metricOn } from "../settings/transferMetrics";
import { METHOD_NAME } from "../util/methods";
import { finishMark } from "../util/finishMarker";
import { Select } from "./CustomSelect";
import { MIN_SPAN, filesLabel, graphEnd, niceMax, panView, robustMax, timeLabel, viewRange, zoomView, type View } from "../util/graphScale";
import { attributeDeviceError } from "../util/deviceConnection";
import { Icon } from "./Icons";

const STRATEGY_LABEL: Record<NonNullable<Progress["strategy"]>, string> = {
  rename: "Instant move (same drive)",
  largeSequential: "Large-file mode: few streams, big buffers",
  smallParallel: "Many-small-files mode: many parallel streams",
  mixed: "Mixed mode: large files sequentially, small ones in parallel",
};

const MEDIA_LABEL: Record<string, string> = { ssd: "SSD", hdd: "hard disk", network: "network", removable: "removable", unknown: "unknown drive" };

/** `at` is when a finished job ended (jobs shown from the finished list have it). */
type Job = ({ kind: "transfer"; p: Progress } | { kind: "delete"; p: DeleteProgress }) & { at?: number };

function isActive(j: Job): boolean {
  return j.p.phase === "running" || j.p.phase === "scanning" || (j.kind === "transfer" && j.p.phase === "queued") || (j.kind === "transfer" && j.p.phase === "paused");
}

function titleOf(j: Job): string {
  if (j.kind === "delete") {
    const p = j.p;
    const what = p.selected === 1 ? `"${p.firstName}"` : `${formatCount(p.selected)} items`;
    if (p.action === "update") return p.phase === "done" ? "Update downloaded" : p.phase === "cancelled" ? "Update download cancelled" : p.phase === "failed" ? "Could not download the update" : "Downloading the update";
    if (p.action === "rename-copy") return p.phase === "done" ? `Renamed ${what}` : p.phase === "cancelled" ? "Rename cancelled" : p.phase === "failed" ? `Could not rename ${what}` : p.phase === "scanning" ? `Preparing to rename ${what}…` : `Renaming ${what} by copying`;
    if (p.action === "compress") return p.phase === "done" ? `Compressed ${what}` : p.phase === "cancelled" ? "Compressing cancelled" : p.phase === "failed" ? `Could not compress ${what}` : `Compressing ${what}`;
    if (p.action === "extract") return p.phase === "done" ? `Extracted ${what}` : p.phase === "cancelled" ? "Extracting cancelled" : p.phase === "failed" ? `Could not extract ${what}` : `Extracting ${what}`;
    if (p.action === "upload" || p.action === "download") {
      const [ing, ed, to] = p.action === "upload" ? ["Uploading", "Uploaded", "Upload"] : ["Downloading", "Downloaded", "Download"];
      return p.phase === "done" ? `${ed} ${what}` : p.phase === "cancelled" ? `${to} cancelled` : p.phase === "failed" ? `Could not ${to.toLowerCase()} ${what}` : p.phase === "scanning" ? `Preparing to ${to.toLowerCase()} ${what}…` : `${ing} ${what}`;
    }
    if (p.action === "pack") return p.phase === "done" ? `Put ${what} in the archive` : p.phase === "cancelled" ? "Changing the archive cancelled" : p.phase === "failed" ? `Could not put ${what} in the archive` : p.phase === "scanning" ? `Preparing ${what} for the archive…` : `Putting ${what} in the archive`;
    if (p.action === "unpack") return p.phase === "done" ? `Copied ${what} out of the archive` : p.phase === "cancelled" ? "Copying out cancelled" : p.phase === "failed" ? `Could not copy ${what} out of the archive` : p.phase === "scanning" ? `Preparing to copy ${what} out of the archive…` : `Copying ${what} out of the archive`;
    if (p.action === "stage") return p.phase === "done" ? `${what} ready to paste in other programs` : p.phase === "cancelled" ? "Preparing to paste cancelled" : p.phase === "failed" ? `Could not get ${what} ready to paste` : p.phase === "scanning" ? `Preparing ${what} to paste elsewhere…` : `Fetching ${what} so it can be pasted elsewhere`;
    if (p.action === "open") return p.phase === "failed" || ((p.errors.length > 0 || p.errorCount > 0) && p.phase === "done") ? `Could not open ${what}` : p.phase === "cancelled" ? "Opening cancelled" : p.phase === "done" ? `Opened ${what}` : `Fetching ${what} to open it`;
    if (p.action === "remote-delete") return p.phase === "done" ? `Deleted ${what} from the server` : p.phase === "cancelled" ? "Delete cancelled" : p.phase === "failed" ? `Could not delete ${what}` : `Deleting ${what} from the server`;
    if (p.phase === "scanning") return `Preparing to delete ${what}…`;
    if (p.phase === "done") return `Deleted ${what}`;
    if (p.phase === "cancelled") return "Delete cancelled";
    if (p.phase === "failed") return `Could not delete ${what}`;
    return `${p.permanent ? "Deleting" : "Moving to the bin"}: ${what}`;
  }
  const p = j.p;
  const dest = baseName(p.destDir);
  const verb = p.op === "move" ? ["Moving", "Moved"] : ["Copying", "Copied"];
  if (p.phase === "queued") {
    const what = p.op === "move" ? "Move" : "Copy";
    // Said plainly when it is the hard disk it waits for: that is a choice, and "Start now" overrides it.
    if (p.queuedDisk) return `${what} waiting for the other transfer on ${p.queuedDisk.toUpperCase()} (a hard disk is faster one at a time)`;
    return `${what} waiting for its turn${p.queuedAhead ? ` (${p.queuedAhead} ahead)` : ""}`;
  }
  if (p.phase === "scanning") return `Preparing to ${p.op}…`;
  if (p.phase === "done") return `${verb[1]} ${formatCount(p.filesDone)} item${p.filesDone === 1 ? "" : "s"} to ${dest}`;
  if (p.phase === "cancelled") return `${p.op === "move" ? "Move" : "Copy"} cancelled`;
  if (p.phase === "failed") return `Could not ${p.op} to ${dest}`;
  return `${verb[0]} ${formatCount(p.filesTotal)} item${p.filesTotal === 1 ? "" : "s"} to ${dest}`;
}

function useFraction(j: Job): number {
  return useStore((s) => s.shown[j.p.id] ?? 0);
}

function cancel(j: Job, force = false) {
  const s = useStore.getState();
  if (force) s.forceStop(j.kind, j.p.id);
  else s.requestCancel(j.kind, j.p.id);
}

/** Shown once Cancel has been asked for: a stuck job can be let go of right away. */
function ForceStop({ j }: { j: Job }) {
  const asked = useStore((s) => s.cancelling[j.p.id]);
  if (!asked) return null;
  return (
    <div className="force-stop">
      <span className="muted">Cancelling… waiting for the drive to respond.</span>
      <button className="secondary" title="Stop right now without waiting. What was already copied stays where it is." onClick={(e) => (e.stopPropagation(), cancel(j, true))}>
        Force stop
      </button>
    </div>
  );
}

/** Lets go of every running job (or every one but `keep`) and of the pastes waiting behind them: for when an old job that is stuck holds up the one that matters. */
/** Shown while a drive has not answered when asked what is in a folder: give up on that folder and carry on. */
function SkipFolder({ p }: { p: Progress }) {
  if (!p.readingStalled || p.phase === "done") return null;
  return (
    <div className="skip-folder">
      <span>The drive is not answering for this item.</span>
      <button className="link-button" onClick={() => void api.transferAdjust(p.id, "skipFolder")} title="Give up on what it is waiting for (a folder or a file) and carry on with the rest. Retry failed items tries it again later.">
        Skip this item
      </button>
    </div>
  );
}

function StopAll({ jobs, keep }: { jobs: Job[]; keep?: string }) {
  const waiting = useStore((s) => Object.keys(s.queuedJobs).length);
  const others = jobs.filter((j) => isActive(j) && `${j.kind}-${j.p.id}` !== keep).length;
  if (others + waiting <= (keep ? 0 : 1)) return null;
  return (
    <button
      className="link-button stop-all"
      title={keep ? "Stop every other job right now, so this one is not held up. Anything already copied stays where it is." : "Stop every running job right now and clear the line. Anything already copied stays where it is."}
      onClick={(e) => (e.stopPropagation(), useStore.getState().stopAllJobs(keep))}
    >
      {keep ? "Stop all the other jobs" : "Stop all jobs"}
    </button>
  );
}

function Bar({ fraction, indeterminate }: { fraction: number; indeterminate?: boolean }) {
  if (indeterminate) return <div className="loading-bar" />;
  return (
    <div className="meter" role="progressbar" aria-valuenow={Math.round(fraction * 100)} aria-valuemin={0} aria-valuemax={100}>
      <div className="meter-fill" style={{ width: `${fraction * 100}%` }} />
    </div>
  );
}

/** Live elapsed time so "Getting ready…" never stays frozen at "0 sec" between backend events. */
function useLiveElapsed(active: boolean, backendSecs: number): number {
  const [tick, setTick] = useState(0);
  const synced = useRef({ secs: backendSecs, at: Date.now() });
  useEffect(() => {
    synced.current = { secs: backendSecs, at: Date.now() };
  }, [backendSecs]);
  useEffect(() => {
    if (!active) return;
    const t = setInterval(() => setTick((n) => n + 1), 500);
    return () => clearInterval(t);
  }, [active]);
  void tick;
  if (!active) return backendSecs;
  return Math.max(backendSecs, backendSecs + (Date.now() - synced.current.at) / 1000);
}

function scanningLabel(p: DeleteProgress): string {
  if (p.current && p.current.trim()) return p.current;
  return p.action === "delete" || p.action === "remote-delete" ? "Counting items…" : "Getting ready…";
}

function Issues({ p, retry, retryFailed }: { p: Progress | DeleteProgress; retry?: () => void; retryFailed?: () => void }) {
  const devices = useStore((s) => s.devices);
  const drives = useStore((s) => s.drives);
  const os = useStore((s) => s.info?.os);
  const devicesLoaded = useStore((s) => s.devicesLoaded);
  const drivesLoaded = useStore((s) => s.drivesLoaded);
  const snap = { devices, drives, os, devicesLoaded, drivesLoaded };
  if (p.errorCount === 0 && !("skipped" in p && (p.skipped ?? 0) > 0)) return null;
  const skipped = ("skipped" in p ? p.skipped : 0) ?? 0;
  const first = p.errors[0];
  const unlisted = p.errorCount - p.errors.length;
  const errPaths = [...p.errors.map((e) => e.path).filter(Boolean), ...("destDir" in p ? [p.destDir] : [])];
  return (
    <div className="transfer-issues">
      {skipped > 0 && <span>{formatCount(skipped)} skipped</span>}
      {p.errorCount > 0 && (
        <details open={p.errors.length <= 3}>
          <summary>{p.errorCount === 1 && first ? `Failed: ${baseName(first.path) || first.message}` : `${formatCount(p.errorCount)} item${p.errorCount === 1 ? "" : "s"} failed`}</summary>
          <ul>
            {p.errors.slice(0, 20).map((e, i) => (
              <li key={i} title={e.path}>
                {e.path && <span className="path">{baseName(e.path)}</span>}
                {folderOf(e.path) && <span className="muted"> in </span>}
                {folderOf(e.path) && <span className="path">{folderOf(e.path)}</span>}
                <div className="muted">{attributeDeviceError(e.message, e.path ? [e.path] : errPaths, snap)}</div>
              </li>
            ))}
            {p.errors.length > 20 && <li className="muted">and {p.errors.length - 20} more</li>}
            {unlisted > 0 && <li className="muted">and {formatCount(unlisted)} more that are not listed</li>}
          </ul>
        </details>
      )}
      {(retryFailed || retry) && (
        <div className="transfer-issue-actions">
          {retryFailed && (
            <button className="secondary" onClick={retryFailed} title={unlisted > 0 ? "Tries the items listed above again; the others are not listed" : "Copy only the items that failed again"}>
              Retry failed {p.errors.length === 1 ? "item" : `items (${formatCount(Math.min(p.errors.length, p.errorCount))})`}
            </button>
          )}
          {retry && (
            <button className="secondary" onClick={retry}>
              Retry as administrator
            </button>
          )}
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Small card
// ---------------------------------------------------------------------------

function Card({ job }: { job: Job }) {
  const fraction = useFraction(job);
  const spec = useStore((s) => (job.kind === "transfer" ? s.specs[job.p.id] : undefined));
  const { dismissTransfer, dismissDelete } = useStore.getState();
  const active = isActive(job);
  const queued = job.kind === "transfer" && job.p.phase === "queued";
  const counting = job.kind === "transfer" && !!job.p.counting;
  const scanning = job.p.phase === "scanning" || queued;
  const p = job.p;
  const liveElapsed = useLiveElapsed(active, p.elapsedSecs);
  const needsAdmin = !active && p.errors.some((e) => e.needsElevation);
  const dismiss = () => (job.kind === "delete" ? dismissDelete(p.id) : dismissTransfer(p.id));

  return (
    <div className="transfer-card" data-phase={p.phase}>
      <div className="transfer-head">
        <strong>{titleOf(job)}</strong>
        <div className="transfer-actions">
          {queued && (
            <button className="link-button" onClick={() => void api.transferAdjust(p.id, "startNow")} title="Skip the queue and begin now">
              Start now
            </button>
          )}
          {job.kind === "transfer" && active && !scanning && (
            <button
              className="icon-button"
              aria-label={job.p.phase === "paused" ? "Resume" : "Pause"}
              title={job.p.phase === "paused" ? "Resume" : "Pause"}
              onClick={() => void api.transferControl(p.id, job.p.phase === "paused" ? "resume" : "pause")}
            >
              <Icon name={job.p.phase === "paused" ? "play" : "pause"} size={12} />
            </button>
          )}
          {active && (
            <button className="icon-button" aria-label="Expand" title="Show more details" onClick={() => (useStore.getState().detached.transfers ? void api.openTransfersWindow() : useStore.setState({ transfersOpen: true }))}>
              <Icon name="expand" size={12} />
            </button>
          )}
          {active && (
            <button className="icon-button" data-action="minimize" aria-label="Minimize to the notification button" title="Minimize to the notification button" onClick={() => useStore.setState({ transfersHidden: true })}>
              <Icon name="minimize" size={12} />
            </button>
          )}
          <button className="icon-button" data-action={active ? "cancel" : "dismiss"} aria-label={active ? "Cancel" : "Dismiss"} title={active ? "Cancel (Shift-click to force stop)" : "Dismiss"} onClick={(e) => (active ? cancel(job, e.shiftKey) : dismiss())}>
            <Icon name="close" size={12} />
          </button>
        </div>
      </div>
      {active && <ForceStop j={job} />}
      {active && job.kind === "transfer" && <SkipFolder p={job.p} />}
      {active && (
        <>
          <Bar fraction={fraction} indeterminate={scanning || counting} />
          {job.kind === "transfer" ? (
            <>
              <div className="transfer-stats">
                <span className="eta-line">{job.p.phase === "paused" ? "Paused" : counting ? "Counting files…" : formatEta(job.p.etaSecs)}<EtaNote p={job.p} /></span>
                <span className="transfer-rate">{job.p.phase === "running" ? formatRate(job.p) : ""}</span>
              </div>
              <div className="transfer-stats muted">
                <span>{formatCount(job.p.filesDone)} / {formatCount(job.p.filesTotal)}{counting ? "+" : ""} items</span>
                <span>{formatSize(job.p.bytesDone)} / {formatSize(job.p.bytesTotal)}{counting ? "+" : ""}</span>
              </div>
            </>
          ) : (
            <>
              {job.p.stats && !scanning && (
                <div className="transfer-stats">
                  <span className="eta-line">{formatEta(job.p.stats.etaSecs)}<EtaNote p={{ phase: job.p.phase, etaSecs: job.p.stats.etaSecs, etaConfidence: job.p.stats.etaConfidence }} /></span>
                  <span className="transfer-rate">{jobRate(job.p.stats)}</span>
                </div>
              )}
              {scanning && (
                <div className="transfer-stats">
                  <span className="eta-line">{scanningLabel(job.p)}</span>
                </div>
              )}
              <div className="transfer-stats muted">
                {job.p.bytesTotal > 0 ? <span>{formatSize(job.p.bytesDone)} / {formatSize(job.p.bytesTotal)}</span> : <span>{formatCount(job.p.itemsDone)} / {formatCount(job.p.itemsTotal)} items{scanning ? " found so far" : ""}</span>}
                <span>{formatDuration(liveElapsed)}</span>
              </div>
            </>
          )}
        </>
      )}
      <Issues
        p={p}
        retry={needsAdmin && spec ? () => { dismiss(); void retryTransferAsAdmin(spec); } : undefined}
        retryFailed={job.kind === "transfer" && !active && failedGroups(job.p.errors, spec).length > 0 ? () => void retryFailedItems(job.p, spec).then((started) => started && dismiss()) : undefined}
      />
    </div>
  );
}

// ---------------------------------------------------------------------------
// Graph: files/s and MB/s over time, the time axis fitted to the job so far
// ---------------------------------------------------------------------------


const METHOD_LABEL: Record<string, string> = { robocopy: "Robocopy", rsync: "rsync", rclone: "rclone", smb: "SMB-tuned copy", nfs: "NFS-tuned rsync" };

/** Speed of a delete, archive or server job: items per second and, when known, bytes per second. */
function jobRate(s: { itemsPerSec: number; bytesPerSec: number }): string {
  const items = `${s.itemsPerSec >= 10 ? formatCount(s.itemsPerSec) : s.itemsPerSec.toFixed(1)} items/s`;
  return `${items} · ${formatSize(s.bytesPerSec)}/s`;
}

export function SpeedGraph({ samples, total, etaSecs, bytes = true, fraction = 0, finished = false, ranFor = 0 }: { samples: Sample[]; total: number | null; etaSecs?: number | null; bytes?: boolean; fraction?: number; finished?: boolean; ranFor?: number }) {
  const W = 520;
  const H = 150;
  const pad = { l: 46, r: 56, t: 10, b: 22 };
  const w = W - pad.l - pad.r;
  const h = H - pad.t - pad.b;
  const now = samples.at(-1)?.t ?? 0;
  // The axis runs to where the job is heading (now plus the time left shown beside it), and to its last moment once it is over.
  const end = graphEnd(now, etaSecs, finished, ranFor);
  const last = samples.at(-1);
  // Which stretch is shown: all of it, or a zoomed one (wheel, drag, the buttons). Zoomed on the latest speeds, the view keeps
  // its size and slides along as each new measurement arrives.
  const [view, setView] = useState<View>(null);
  const [from, to] = viewRange(view, now, end, finished);
  const span = to - from;
  const zoomed = view !== null;
  const following = view !== null && view.start === null && !finished;
  const clipId = useId();
  const box = useRef<SVGSVGElement>(null);
  const latest = useRef({ view, now, end, finished });
  latest.current = { view, now, end, finished };
  const drag = useRef<{ x: number; from: number } | null>(null);

  // The wheel zooms around the pointer. It has to be a listener of its own: React's are passive and could not stop the page scrolling.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const r = el.getBoundingClientRect();
      const frac = (((e.clientX - r.left) / r.width) * W - pad.l) / w;
      const c = latest.current;
      setView(zoomView(c.view, Math.exp(Math.sign(e.deltaY) * Math.min(Math.abs(e.deltaY), 120) * 0.004), frac, c.now, c.end, c.finished));
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const zoomBy = (factor: number) => setView(zoomView(view, factor, 1, now, end, finished));
  const showLast = (secs: number) => setView(secs >= end ? null : finished ? { span: secs, start: Math.max(0, end - secs) } : { span: secs, start: null });
  const onDown = (e: React.PointerEvent<SVGSVGElement>) => {
    if (!zoomed) return;
    drag.current = { x: e.clientX, from };
    e.currentTarget.setPointerCapture(e.pointerId);
  };
  const onMove = (e: React.PointerEvent<SVGSVGElement>) => {
    const d = drag.current;
    if (!d) return;
    const r = e.currentTarget.getBoundingClientRect();
    const dt = (-(e.clientX - d.x) / r.width) * (W / w) * span;
    const c = latest.current;
    setView(panView({ span, start: d.from }, dt, c.now, c.end, c.finished));
  };
  const onUp = () => {
    drag.current = null;
  };

  // The typical finish gives way to where this transfer is really heading, and meets the end when it ends.
  const rawMark = !finished && total != null && total > 0 ? finishMark(total, now, etaSecs, fraction) : null;
  const mark = rawMark != null && rawMark >= from && rawMark <= to ? rawMark : null;
  // What is in view, with the sample either side so that the line reaches the edges.
  const inView = useMemo(() => {
    const i = samples.findIndex((s) => s.t >= from);
    const j = samples.findIndex((s) => s.t > to);
    return samples.slice(Math.max(0, (i < 0 ? samples.length : i) - 1), j < 0 ? samples.length : j + 1);
  }, [samples, from, to]);
  // A zoomed view is scaled to what is in it; the whole graph ignores a start-up burst.
  const scale = (pick: (s: Sample) => number, floor: number) => {
    const v = inView.map(pick);
    return niceMax(zoomed && v.length ? Math.max(floor, ...v) * 1.1 : robustMax(samples.map(pick), floor));
  };
  const maxFiles = scale((s) => s.filesPerSec, 0.05);
  const maxBytes = scale((s) => s.bytesPerSec, 1);
  const x = (t: number) => pad.l + ((t - from) / span) * w;
  const line = (pick: (s: Sample) => number, max: number) =>
    inView.map((s, i) => `${i ? "L" : "M"}${x(s.t).toFixed(1)} ${(pad.t + h - (Math.min(pick(s), max) / max) * h).toFixed(1)}`).join(" ");
  const ticks = [0, 0.25, 0.5, 0.75, 1];
  const streak = last && inView.length > 0 && !finished && x(last.t) < pad.l + w;
  return (
    <div className="speed-graph-box">
      <div className="graph-zoom" role="group" aria-label="Zoom the graph">
        {([["1 s", 1], ["10 s", 10], ["1 min", 60]] as const).map(([label, secs]) => (
          <button key={label} className="link-button" data-on={view?.span === secs || undefined} disabled={secs > end} onClick={() => showLast(secs)} title={`Show ${label === "1 s" ? "one second" : label === "10 s" ? "ten seconds" : "one minute"}${finished ? " at the end" : ", following the latest speeds"}`}>
            {label}
          </button>
        ))}
        <button className="link-button" data-on={!zoomed || undefined} onClick={() => setView(null)} title="Show the whole transfer">All</button>
        <button className="icon-button" aria-label="Zoom out" title="Zoom out" disabled={!zoomed} onClick={() => zoomBy(2)}><Icon name="minimize" size={11} /></button>
        <button className="icon-button" aria-label="Zoom in" title="Zoom in (the mouse wheel also zooms, a drag moves along)" disabled={span <= MIN_SPAN} onClick={() => zoomBy(0.5)}><Icon name="plus" size={11} /></button>
        {zoomed && <span className="muted graph-span">{following ? "latest " : ""}{timeLabel(span, span)}{following ? "" : ` from ${timeLabel(from, span)}`}</span>}
      </div>
      <svg ref={box} className="speed-graph" data-zoomed={zoomed || undefined} viewBox={`0 0 ${W} ${H}`} role="img" aria-label="Transfer speed over time" onPointerDown={onDown} onPointerMove={onMove} onPointerUp={onUp} onPointerCancel={onUp} onDoubleClick={() => setView(null)}>
        <defs>
          <clipPath id={clipId}>
            <rect x={pad.l} y={pad.t - 2} width={w} height={h + 4} />
          </clipPath>
        </defs>
        {ticks.map((f) => (
          <g key={f}>
            <line x1={pad.l} x2={pad.l + w} y1={pad.t + h - f * h} y2={pad.t + h - f * h} className="graph-grid" />
            <text x={pad.l - 6} y={pad.t + h - f * h + 3} textAnchor="end" className="graph-label files">
              {filesLabel(maxFiles * f, maxFiles)}
            </text>
            {bytes && (
              <text x={pad.l + w + 6} y={pad.t + h - f * h + 3} className="graph-label bytes">
                {f === 0 ? "0" : formatSize(maxBytes * f).replace(" ", "")}
              </text>
            )}
          </g>
        ))}
        {[0, 0.5, 1].map((f) => (
          <text key={f} x={pad.l + f * w} y={H - 6} textAnchor={f === 0 ? "start" : f === 1 ? "end" : "middle"} className="graph-label">
            {timeLabel(from + span * f, span)}
          </text>
        ))}
        <g clipPath={`url(#${clipId})`}>
          {inView.length > 1 && (
            <>
              {bytes && <path d={line((s) => s.bytesPerSec, maxBytes)} className="graph-line bytes" />}
              <path d={line((s) => s.filesPerSec, maxFiles)} className="graph-line files" />
              {zoomed && span <= 20 && inView.map((s) => <circle key={s.t} cx={x(s.t)} cy={pad.t + h - (Math.min(s.bytesPerSec, maxBytes) / maxBytes) * h} r={1.6} className="graph-head bytes" />)}
            </>
          )}
          {streak && last && inView.length > 1 && (
            <>
              {([["bytes", last.bytesPerSec, maxBytes], ["files", last.filesPerSec, maxFiles]] as const).filter(([k]) => bytes || k === "files").map(([k, v, max]) => {
                const y = pad.t + h - (Math.min(v, max) / max) * h;
                return (
                  <g key={k}>
                    <line x1={x(last.t)} x2={pad.l + w} y1={y} y2={y} className={`graph-streak ${k}`} />
                    <circle cx={x(last.t)} cy={y} r={2.5} className={`graph-head ${k}`} />
                  </g>
                );
              })}
            </>
          )}
          {mark != null && mark > 0 && <line x1={x(mark)} x2={x(mark)} y1={pad.t} y2={pad.t + h} className="graph-typical" />}
        </g>
        <text x={pad.l} y={pad.t - 1} className="graph-label files" fontSize="9">files/s</text>
        {bytes && <text x={pad.l + w} y={pad.t - 1} textAnchor="end" className="graph-label bytes" fontSize="9">MB/s</text>}
      </svg>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Expanded window
// ---------------------------------------------------------------------------

/** Says how far to trust the time left: rough at first, then improving, then briefly "settled" before it goes away. */
function EtaNote({ p }: { p: Pick<Progress, "phase" | "etaSecs" | "etaConfidence"> }) {
  const conf = p.etaConfidence ?? 1;
  const [showSettled, setShowSettled] = useState(false);
  const wasRough = useRef(false);
  const settled = conf >= 0.85;
  useEffect(() => {
    if (!settled) {
      wasRough.current = true;
      setShowSettled(false);
      return;
    }
    if (!wasRough.current) return;
    setShowSettled(true);
    const t = setTimeout(() => setShowSettled(false), 3500);
    return () => clearTimeout(t);
  }, [settled]);
  if (p.phase !== "running" || p.etaSecs == null) return null;
  if (settled) return showSettled ? <span className="eta-note" data-level="good">Estimate settled</span> : null;
  return (
    <span className="eta-note" data-level={conf < 0.5 ? "rough" : "improving"} title="The time left is a guess until the transfer speed settles.">
      {conf < 0.5 ? "Rough estimate" : "Getting more accurate"}
    </span>
  );
}

const PRIORITY = ["low", "normal", "high"] as const;

/** Speed limit, priority and time limit of one transfer, changeable while it runs. */
function TransferControls({ p }: { p: Progress }) {
  const [speed, setSpeed] = useState(String(Math.round((p.limitBps ?? 0) / 1024)));
  const [minutes, setMinutes] = useState(String(Math.round((p.maxSecs ?? 0) / 60)));
  const [stop, setStop] = useState(useStore.getState().settings?.transfer.onTimeLimit === "stop");
  const apply = (what: "speed" | "time", v: string) => void api.transferAdjust(p.id, what, String(Math.max(0, Math.round(Number(v) || 0))), what === "time" ? stop : undefined);
  return (
    <dl className="details-list transfer-facts transfer-controls">
      <dt>Priority</dt>
      <dd>
        <Select
          ariaLabel="Priority of this transfer"
          value={PRIORITY[p.priority ?? 1]}
          options={[
            { value: "high", label: "High: first in the queue" },
            { value: "normal", label: "Normal" },
            { value: "low", label: "Low: last, and gives way to other programs" },
          ]}
          onChange={(v) => void api.transferAdjust(p.id, "priority", v)}
        />
      </dd>
      <dt>Speed limit</dt>
      <dd>
        <input type="number" min={0} step={256} aria-label="Speed limit in kilobytes per second" value={speed} onChange={(e) => setSpeed(e.target.value)} onBlur={() => apply("speed", speed)} onKeyDown={(e) => e.key === "Enter" && apply("speed", speed)} />
        <span className="muted"> KB/s ({Number(speed) > 0 ? `${(Number(speed) / 1024).toFixed(1)} MB/s` : "no limit"})</span>
      </dd>
      <dt>Time limit</dt>
      <dd>
        <input type="number" min={0} aria-label="Time limit in minutes" value={minutes} onChange={(e) => setMinutes(e.target.value)} onBlur={() => apply("time", minutes)} onKeyDown={(e) => e.key === "Enter" && apply("time", minutes)} />
        <span className="muted"> min, then </span>
        <Select
          ariaLabel="At the time limit"
          value={stop ? "stop" : "pause"}
          options={[
            { value: "pause", label: "pause" },
            { value: "stop", label: "stop" },
          ]}
          onChange={(v) => {
            setStop(v === "stop");
            void api.transferAdjust(p.id, "time", String(Math.round(Number(minutes) || 0)), v === "stop");
          }}
        />
        {p.timedOut && <span className="muted"> · limit reached</span>}
      </dd>
    </dl>
  );
}

/** A value that is looked at no more often than every `ms` milliseconds, so a fast stream of updates can be shown calmly. */
function useSampled<T>(value: T, ms: number): T {
  const [shown, setShown] = useState(value);
  const latest = useRef(value);
  latest.current = value;
  useEffect(() => {
    const t = setInterval(() => setShown(latest.current), ms);
    return () => clearInterval(t);
  }, [ms]);
  return shown;
}

/** Milliseconds between refreshes of the list of files: the setting, or what the performance preset says. */
function activeRefreshMs(settings: ReturnType<typeof useStore.getState>["settings"], tier: string | undefined): number {
  const chosen = adv<string>(settings, "transfer.activeFilesRefreshMs");
  if (chosen && chosen !== "auto") return Math.max(50, Number(chosen) || 250);
  return tier === "full" ? 200 : tier === "saver" ? 1000 : 400;
}

const clock = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

function ActiveFiles({ p }: { p: Progress }) {
  const settings = useStore((s) => s.settings);
  const tier = useStore((s) => s.budget?.tier);
  const files = useSampled(p.activeFiles ?? [], activeRefreshMs(settings, tier));
  if (!files.length) return null;
  return (
    <ul className="active-files" aria-label="Files being copied now">
      {files.map((f) => (
        <li key={f.path} title={f.path}>
          <span className="file-name">{baseName(f.path)}</span>
          <span className="muted">{formatSize(f.size)}</span>
        </li>
      ))}
    </ul>
  );
}

function TransferDetail({ p, endedAt }: { p: Progress; endedAt?: number }) {
  const fraction = useStore((s) => s.shown[p.id] ?? 0);
  const series = useStore((s) => s.series[p.id]) ?? [];
  const settings = useStore((s) => s.settings);
  const on = (id: string) => metricOn(settings, id);
  const [more, setMore] = useState(true);
  const active = isActive({ kind: "transfer", p });
  const liveElapsed = useLiveElapsed(active, p.elapsedSecs);
  const remainingItems = Math.max(0, p.filesTotal - p.filesDone);
  const counting = !!p.counting;
  const typical = p.prediction?.typicalSecs;
  const started = useRef((endedAt ?? Date.now()) - p.elapsedSecs * 1000);
  const methodName = p.method ? METHOD_NAME[p.method] : null;
  const current = p.current || p.activeFiles?.[0]?.path || "";
  const finishAt = active && p.phase === "running" && p.etaSecs != null ? clock(Date.now() + p.etaSecs * 1000) : null;
  const byFiles = p.filesTotal > 0 ? Math.round((p.filesDone / p.filesTotal) * 100) : 0;
  const byBytes = p.bytesTotal > 0 ? Math.round((p.bytesDone / p.bytesTotal) * 100) : 0;
  return (
    <div className="transfer-detail">
      <div className="percent">
        <strong>{counting ? `Counting files… ${formatCount(p.filesTotal)} found` : p.phase === "scanning" ? (p.current || "Preparing transfer…") : `${Math.round(fraction * 100)}% complete`}</strong>
        <span className="muted">{active ? (p.phase === "paused" ? "Paused" : formatRate(p)) : ""}</span>
      </div>
      <Bar fraction={fraction} indeterminate={p.phase === "scanning" || counting} />
      {active && <SkipFolder p={p} />}
      {on("graph") && (
        <>
          <SpeedGraph samples={series} total={typical ?? null} etaSecs={p.etaSecs} fraction={fraction} finished={!active} ranFor={liveElapsed} />
          <div className="graph-legend">
            <span className="files">● Files per second</span>
            <span className="bytes">● Megabytes per second</span>
            {typical ? <span className="typical">┆ Typical finish</span> : null}
          </div>
        </>
      )}
      {active && on("controls") && <TransferControls p={p} />}
      {on("activeFiles") && active && <ActiveFiles p={p} />}
      <dl className="details-list transfer-facts">
        {on("method") && methodName && (
          <>
            <dt>Method</dt>
            <dd>{methodName}</dd>
          </>
        )}
        {on("stage") && (
          <>
            <dt>Stage</dt>
            <dd>{p.phase === "scanning" ? "Counting files" : p.phase === "queued" ? "Waiting for its turn" : p.phase === "paused" ? "Paused" : p.phase === "running" ? "Copying" : p.phase}</dd>
          </>
        )}
        {on("name") && (
          <>
            <dt>Name</dt>
            <dd className="path">{current ? baseName(current) : "—"}</dd>
          </>
        )}
        {on("timeRemaining") && (
          <>
            <dt>Time remaining</dt>
            <dd className="eta-line">{counting ? "Counting files first…" : active ? formatEta(p.etaSecs).replace(" left", "") : "—"}<EtaNote p={p} /></dd>
          </>
        )}
        {on("finishAt") && (
          <>
            <dt>Finishes at</dt>
            <dd>{finishAt ?? "—"}</dd>
          </>
        )}
        {on("copied") && (
          <>
            <dt>Copied</dt>
            <dd>{formatSize(p.bytesDone)} of {formatSize(p.bytesTotal)}{counting ? " so far" : ""}</dd>
          </>
        )}
        {on("itemsRemaining") && (
          <>
            <dt>Items remaining</dt>
            <dd>{counting ? `${formatCount(remainingItems)} found so far` : `${formatCount(remainingItems)} (${formatSize(Math.max(0, p.bytesTotal - p.bytesDone))})`}</dd>
          </>
        )}
        {on("filesDone") && (
          <>
            <dt>Files done</dt>
            <dd>{formatCount(p.filesDone)} of {formatCount(p.filesTotal)}</dd>
          </>
        )}
        {on("progressByFiles") && (
          <>
            <dt>Progress</dt>
            <dd>{byFiles}% of the files · {byBytes}% of the data</dd>
          </>
        )}
        {on("speed") && (
          <>
            <dt>Speed</dt>
            <dd>{p.phase === "running" ? `${formatSize(p.bytesPerSec)}/s · ${p.filesPerSec >= 10 ? formatCount(p.filesPerSec) : p.filesPerSec.toFixed(1)} files/s` : "—"}</dd>
          </>
        )}
        {on("timeSplit") && (() => {
          const split = computeTransferTimeSplit(p);
          return (
            <>
              <dt>Data vs metadata</dt>
              <dd title={split.breakdown ?? split.summary}>
                <div className="split-row">
                  <div className="split-bar" aria-label={split.summary}>
                    <span className="split-seg-data" style={{ width: `${split.dataPct}%` }} />
                    <span className="split-seg-meta" style={{ width: `${split.metaPct}%` }} />
                  </div>
                  <span>{split.summary}</span>
                  {split.measured && split.metadataBound && (
                    <span className="split-badge">Metadata-bound ({split.metaPct}%)</span>
                  )}
                </div>
              </dd>
            </>
          );
        })()}
      </dl>
      <button className="link-button" onClick={() => setMore(!more)}>
        {more ? "Fewer details" : "More details"}
      </button>
      {more && (
        <dl className="details-list transfer-facts">
          {on("algorithm") && (
            <>
              <dt>Algorithm</dt>
              <dd>{p.strategy ? STRATEGY_LABEL[p.strategy] : "Choosing…"}{p.method && p.method !== "native" ? ` · via ${METHOD_LABEL[p.method] ?? p.method}` : ""}</dd>
            </>
          )}
          {on("streams") && p.plan && (
            <>
              <dt>Streams</dt>
              <dd>
                {p.plan.smallWorkers} small-file · {p.plan.largeWorkers} large-file · {formatSize(p.plan.bufferBytes)} buffer
                {p.plan.tryClone ? " · instant copy-on-write when possible" : ""}
              </dd>
            </>
          )}
          {on("from") && p.route && (
            <>
              <dt>From</dt>
              <dd>{p.route.srcName || p.route.src || "this computer"} <span className="muted">({MEDIA_LABEL[p.route.srcMedia]})</span></dd>
            </>
          )}
          {on("to") && p.route && (
            <>
              <dt>To</dt>
              <dd>{p.route.dstName || p.route.dst || "this computer"} <span className="muted">({MEDIA_LABEL[p.route.dstMedia]})</span></dd>
            </>
          )}
          {on("destFolder") && (
            <>
              <dt>Destination folder</dt>
              <dd className="path">{p.destDir}</dd>
            </>
          )}
          {on("totalSize") && (
            <>
              <dt>Total size</dt>
              <dd>{formatSize(p.bytesTotal)} in {formatCount(p.filesTotal)} files</dd>
            </>
          )}
          {on("avgFileSize") && p.filesTotal > 0 && (
            <>
              <dt>Average file size</dt>
              <dd>{formatSize(p.bytesTotal / p.filesTotal)}</dd>
            </>
          )}
          {on("startedAt") && (
            <>
              <dt>Started at</dt>
              <dd>{clock(started.current)}</dd>
            </>
          )}
          {on("typicalTime") && (
            <>
              <dt>Typical time</dt>
              <dd>
                {p.prediction
                  ? `${formatDuration(p.prediction.typicalSecs)} for similar transfers (${p.prediction.samples} past${p.prediction.sameRoute ? ", including this route" : ""})`
                  : "No earlier transfer on this route yet; this one will be remembered"}
              </dd>
            </>
          )}
          {on("confidence") && (
            <>
              <dt>Estimate confidence</dt>
              <dd>{Math.round((p.etaConfidence ?? 0) * 100)}%</dd>
            </>
          )}
          {on("averageSpeed") && (
            <>
              <dt>Average speed</dt>
              <dd>{formatSize(p.avgBytesPerSec)}/s · {p.avgFilesPerSec.toFixed(1)} files/s</dd>
            </>
          )}
          {on("peakSpeed") && (
            <>
              <dt>Peak speed</dt>
              <dd>{formatSize(p.peakBytesPerSec)}/s · {p.peakFilesPerSec.toFixed(1)} files/s</dd>
            </>
          )}
          {on("timeSplit") && (() => {
            const split = computeTransferTimeSplit(p);
            return split.breakdown ? (
              <>
                <dt>Metadata breakdown</dt>
                <dd>{split.breakdown}</dd>
              </>
            ) : null;
          })()}
          {on("skippedErrors") && (
            <>
              <dt>Skipped / errors</dt>
              <dd>{formatCount(p.skipped)} skipped · {formatCount(p.errorCount)} failed</dd>
            </>
          )}
          {on("elapsed") && (
            <>
              <dt>Elapsed</dt>
              <dd>{formatDuration(liveElapsed)}</dd>
            </>
          )}
          {on("nowAt") && current && (
            <>
              <dt>Now at</dt>
              <dd className="path">{current}</dd>
            </>
          )}
        </dl>
      )}
    </div>
  );
}

function DeleteDetail({ p }: { p: DeleteProgress }) {
  const fraction = useStore((s) => s.shown[p.id] ?? 0);
  const series = useStore((s) => s.series[p.id]) ?? [];
  const [more, setMore] = useState(true);
  const stats = p.stats;
  const active = isActive({ kind: "delete", p });
  const liveElapsed = useLiveElapsed(active, p.elapsedSecs);
  const typical = stats?.typicalSecs ?? null;
  const hasBytes = p.bytesTotal > 0 || (stats?.peakBytesPerSec ?? 0) > 0;
  const noun = p.action === "delete" || p.action === "remote-delete" ? "Items" : p.action === "compress" || p.action === "extract" ? "Files" : "Items";
  return (
    <div className="transfer-detail">
      <div className="percent">
        <strong>{p.phase === "scanning" ? scanningLabel(p) : `${Math.round(fraction * 100)}% complete`}</strong>
        <span className="muted">{active && stats && p.phase === "running" ? jobRate(stats) : ""}</span>
      </div>
      <Bar fraction={fraction} indeterminate={p.phase === "scanning"} />
      {stats && (
        <>
          <SpeedGraph samples={series} total={typical} etaSecs={stats.etaSecs} bytes={hasBytes} fraction={fraction} finished={!active} ranFor={liveElapsed} />
          <div className="graph-legend">
            <span className="files">● Items per second</span>
            {hasBytes && <span className="bytes">● Megabytes per second</span>}
            {typical ? <span className="typical">┆ Typical finish</span> : null}
          </div>
        </>
      )}
      <dl className="details-list transfer-facts">
        {stats && (
          <>
            <dt>Time remaining</dt>
            <dd className="eta-line">{active ? formatEta(stats.etaSecs).replace(" left", "") : "—"}<EtaNote p={{ phase: p.phase, etaSecs: stats.etaSecs, etaConfidence: stats.etaConfidence }} /></dd>
          </>
        )}
        {p.bytesTotal > 0 && (
          <>
            <dt>{p.action === "delete" ? "Removed" : "Copied"}</dt>
            <dd>{formatSize(p.bytesDone)} of {formatSize(p.bytesTotal)}</dd>
          </>
        )}
        {(p.action === "delete" || p.action === "remote-delete") && (
          <>
            <dt>Items</dt>
            <dd>{formatCount(p.itemsDone)} of {formatCount(p.itemsTotal)}</dd>
            {p.action === "delete" && (
              <>
                <dt>Method</dt>
                <dd>{p.permanent ? "Permanent delete" : "Moved to the Recycle Bin / Trash"}</dd>
              </>
            )}
          </>
        )}
        {(p.action === "compress" || p.action === "extract") && p.itemsTotal > 0 && (
          <>
            <dt>{noun}</dt>
            <dd>{formatCount(p.itemsDone)} of {formatCount(p.itemsTotal)}</dd>
          </>
        )}
        <dt>Elapsed</dt>
        <dd>{formatDuration(liveElapsed)}</dd>
        {p.current && (
          <>
            <dt>Now at</dt>
            <dd className="path">{p.current}</dd>
          </>
        )}
      </dl>
      {stats && (
        <>
          <button className="link-button" onClick={() => setMore(!more)}>
            {more ? "Fewer details" : "More details"}
          </button>
          {more && (
            <dl className="details-list transfer-facts">
              <dt>Typical time</dt>
              <dd>
                {typical != null
                  ? `${formatDuration(typical)} for similar jobs (${stats.samples} past)`
                  : "No similar jobs recorded yet; this one will be remembered"}
              </dd>
              <dt>Average speed</dt>
              <dd>{jobRate({ itemsPerSec: stats.avgItemsPerSec, bytesPerSec: stats.avgBytesPerSec })}</dd>
              <dt>Peak speed</dt>
              <dd>{jobRate({ itemsPerSec: stats.peakItemsPerSec, bytesPerSec: stats.peakBytesPerSec })}</dd>
            </dl>
          )}
        </>
      )}
    </div>
  );
}

function ReattachButton() {
  return (
    <button className="secondary reattach" title="Put this back inside the main window" onClick={() => void api.reattach("transfers").catch((e) => useStore.getState().showToast(String(e)))}>
      <Icon name="popin" size={13} /> Reattach to window
    </button>
  );
}

/** Save a finished job as a file: a page with its graph, a text report, or data. */
async function saveReport(j: Job) {
  const st = useStore.getState();
  const op = j.kind === "transfer" ? st.specs[j.p.id]?.op : undefined;
  const r = reportOf(j, st.series[j.p.id] ?? [], op);
  try {
    const where = await api.saveTextFile(r.title.slice(0, 60), reportFiles(r));
    if (where) st.showToast(`Saved to ${where}`);
  } catch (e) {
    st.showToast(String(e));
  }
}

function Window({ jobs, detached, past }: { jobs: Job[]; detached?: boolean; past?: boolean }) {
  const pick = useStore((s) => s.finishedPick);
  const [picked, setPicked] = useState<string | null>(past ? pick : null);
  // Asked to show another finished job (a different notification's button) while this is already open.
  useEffect(() => {
    if (past && pick) setPicked(pick);
  }, [past, pick]);
  const spec = useStore((s) => s.specs);
  const { dismissTransfer, dismissDelete, forgetFinished } = useStore.getState();
  const keyOf = (j: Job) => `${j.kind}-${j.p.id}`;
  const open = jobs.find((j) => keyOf(j) === picked) ?? jobs.find(isActive) ?? jobs[0];
  const title = past ? `Finished (${jobs.length})` : jobs.length === 1 ? titleOf(jobs[0]) : `${jobs.length} jobs`;
  return (
    <div className="transfer-window" data-detached={detached || undefined} role="dialog" aria-label="Transfers">
      <div className="transfer-window-head">
        <strong>{title}</strong>
        {detached && <ReattachButton />}
        {!past && <StopAll jobs={jobs} />}
        {past && (
          <button className="link-button" onClick={() => forgetFinished()} title="Forget these until the app is closed anyway">
            Clear
          </button>
        )}
        {!detached && (
          <span className="transfer-window-buttons">
            {!past && <button
              className="icon-button"
              aria-label="Open in its own window"
              title="Open in its own window: move it anywhere and resize it"
              onClick={() => {
                useStore.setState({ transfersOpen: false });
                void api.openTransfersWindow().catch((e) => useStore.getState().showToast(String(e)));
              }}
            >
              <Icon name="popout" size={13} />
            </button>}
            {!past && (
              <button className="icon-button" data-action="minimize" aria-label="Minimize to the notification button" title="Minimize to the notification button" onClick={() => useStore.setState({ transfersHidden: true })}>
                <Icon name="minimize" size={13} />
              </button>
            )}
            <button className="icon-button" aria-label={past ? "Close" : "Collapse to small cards"} title={past ? "Close" : "Collapse"} onClick={() => useStore.setState(past ? { finishedOpen: false } : { transfersOpen: false })}>
              <Icon name="collapse" size={13} />
            </button>
          </span>
        )}
      </div>
      <div className="transfer-window-body">
        {jobs.map((j) => {
          const expanded = keyOf(j) === keyOf(open);
          const active = isActive(j);
          return (
            <section key={keyOf(j)} className="transfer-section" data-open={expanded || undefined}>
              <div className="transfer-row" onClick={() => setPicked(keyOf(j))}>
                <Icon name={expanded ? "expand" : "chevron"} size={11} />
                <span className="grow file-name">{titleOf(j)}</span>
                {j.at && <span className="muted transfer-ended" title="When it finished">{new Date(j.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}</span>}
                {!expanded && active && <SmallBar job={j} />}
                {j.kind === "transfer" && active && j.p.phase !== "scanning" && j.p.phase !== "queued" && (
                  <button
                    className="icon-button"
                    aria-label={j.p.phase === "paused" ? "Resume" : "Pause"}
                    title={j.p.phase === "paused" ? "Resume" : "Pause"}
                    onClick={(e) => (e.stopPropagation(), void api.transferControl(j.p.id, j.p.phase === "paused" ? "resume" : "pause"))}
                  >
                    <Icon name={j.p.phase === "paused" ? "play" : "pause"} size={12} />
                  </button>
                )}
                {j.at && (
                  <button className="link-button" aria-label="Save as a file" title="Save this as a file: a page with the graph, a text report, or data" onClick={(e) => (e.stopPropagation(), void saveReport(j))}>
                    Save…
                  </button>
                )}
                <button
                  className="icon-button"
                  data-action={active ? "cancel" : "dismiss"}
                  aria-label={active ? "Cancel" : "Dismiss"}
                  title={active ? "Cancel (Shift-click to force stop)" : j.at ? "Forget this" : "Dismiss"}
                  onClick={(e) => (e.stopPropagation(), active ? cancel(j, e.shiftKey) : j.at ? forgetFinished(keyOf(j)) : j.kind === "delete" ? dismissDelete(j.p.id) : dismissTransfer(j.p.id))}
                >
                  <Icon name="close" size={12} />
                </button>
              </div>
              {active && <ForceStop j={j} />}
              {expanded && active && <div className="stop-all-row" data-in-card><StopAll jobs={jobs} keep={keyOf(j)} /></div>}
              {expanded && (j.kind === "transfer" ? <TransferDetail p={j.p} endedAt={j.at} /> : <DeleteDetail p={j.p} />)}
              <Issues
                p={j.p}
                retry={j.kind === "transfer" && !active && j.p.errors.some((e) => e.needsElevation) && spec[j.p.id] ? () => { const s = spec[j.p.id]; dismissTransfer(j.p.id); void retryTransferAsAdmin(s); } : undefined}
                retryFailed={j.kind === "transfer" && !active && failedGroups(j.p.errors, spec[j.p.id]).length > 0 ? () => { const jp = j.p; void retryFailedItems(jp, spec[jp.id]).then((started) => started && dismissTransfer(jp.id)); } : undefined}
              />
            </section>
          );
        })}
      </div>
    </div>
  );
}

function SmallBar({ job }: { job: Job }) {
  const f = useFraction(job);
  return (
    <div className="mini-meter">
      <div style={{ width: `${f * 100}%` }} />
    </div>
  );
}

function useJobs(): Job[] {
  const transfers = useStore((s) => s.transfers);
  const deletes = useStore((s) => s.deletes);
  return useMemo<Job[]>(
    () =>
      [
        ...Object.values(transfers).map((p) => ({ kind: "transfer" as const, p })),
        ...Object.values(deletes).map((p) => ({ kind: "delete" as const, p })),
      ].sort((a, b) => a.p.id - b.p.id),
    [transfers, deletes],
  );
}

/** Jobs that ended cleanly, newest first. They stay in memory until the app is closed. */
function useFinished(): Job[] {
  const finished = useStore((s) => s.finished);
  return useMemo<Job[]>(() => Object.values(finished).sort((a, b) => b.at - a.at) as Job[], [finished]);
}

/** The content of the separate transfers window. */
export function DetachedTransfers() {
  const jobs = useJobs();
  const past = useFinished();
  if (!jobs.length && past.length) return <Window jobs={past} detached past />;
  if (!jobs.length) {
    return (
      <div className="transfer-window" data-detached>
        <div className="transfer-window-head">
          <strong>Transfers</strong>
          <ReattachButton />
        </div>
        <p className="muted" style={{ padding: 16 }}>
          Nothing is copying or deleting right now. Jobs appear here as they start and stay until finished.
        </p>
      </div>
    );
  }
  return <Window jobs={jobs} detached />;
}

/** Pastes waiting for a delete they would collide with. */
function Waiting() {
  const queued = useStore((s) => s.queuedJobs);
  const starting = useStore((s) => s.startingJobs);
  const entries = Object.entries(queued);
  if (!entries.length && !Object.keys(starting).length) return null;
  return (
    <div className="transfer-window transfer-queued" role="status">
      {Object.entries(starting).map(([id, q]) => (
        <section key={`s${id}`} className="transfer-section">
          <div className="transfer-row">
            <div className="loading-bar" style={{ width: 28 }} />
            <span className="grow file-name">
              {q.title}
              <span className="muted"> · Starting…</span>
            </span>
          </div>
        </section>
      ))}
      {entries.map(([id, q]) => (
        <section key={id} className="transfer-section">
          <div className="transfer-row">
            <Icon name="info" size={12} />
            <span className="grow file-name">
              {q.title}
              <span className="muted"> · {q.detail}</span>
            </span>
            <button className="icon-button" aria-label="Remove from the line" title="Remove from the line" onClick={() => useStore.getState().unqueue(Number(id))}>
              <Icon name="close" size={12} />
            </button>
          </div>
        </section>
      ))}
    </div>
  );
}

export function Transfers() {
  const open = useStore((s) => s.transfersOpen);
  const detached = useStore((s) => s.detached.transfers);
  const waiting = useStore((s) => Object.keys(s.queuedJobs).length + Object.keys(s.startingJobs).length > 0);
  const jobs = useJobs();
  const past = useFinished();
  const pastOpen = useStore((s) => s.finishedOpen) && past.length > 0;
  const hidden = useStore((s) => s.transfersHidden);
  if (detached && !pastOpen) return null;
  const running = jobs.length > 0 || waiting;
  if (!running && !pastOpen) return null;
  // Tucked into the notification button: only what was asked for (the finished list) stays.
  if (hidden && !pastOpen) return null;
  return (
    <div className="transfers" data-open={open || pastOpen || undefined} aria-live="polite">
      {!detached && waiting && <Waiting />}
      {!detached && jobs.length > 0 && !(open && !pastOpen) && <div className="stop-all-row"><StopAll jobs={jobs} /></div>}
      {!detached && jobs.length > 0 && (open && !pastOpen ? <Window jobs={jobs} /> : jobs.map((j) => <Card key={`${j.kind}-${j.p.id}`} job={j} />))}
      {/* What finished: the list when asked for (even while other jobs run). The way back to it is the notices' bell. */}
      {pastOpen && <Window jobs={past} past />}
    </div>
  );
}
