import type { Progress } from "../api";

export interface TransferTimeSplit {
  dataPct: number;
  metaPct: number;
  measured: boolean;
  metadataBound: boolean;
  summary: string;
  breakdown: string | null;
}

function fmtSubSec(secs: number): string {
  if (!Number.isFinite(secs) || secs <= 0) return "0 ms";
  if (secs < 1) return `${Math.max(1, Math.round(secs * 1000))} ms`;
  if (secs < 60) return `${secs.toFixed(1)} s`;
  const m = Math.floor(secs / 60);
  const s = Math.round(secs % 60);
  return `${m}m ${s}s`;
}

/**
 * Computes the data-vs-metadata time breakdown for a transfer, preferring real
 * wall-clock microsecond counters over the heuristic ETA model when available.
 */
export function computeTransferTimeSplit(p: Pick<Progress, "overheadShare" | "dataSecs" | "metaSecs" | "metaBreakdown" | "timeSplitMeasured">): TransferTimeSplit {
  const data = Math.max(0, p.dataSecs ?? 0);
  const meta = Math.max(0, p.metaSecs ?? 0);
  const total = data + meta;
  const measured = Boolean(p.timeSplitMeasured) && total > 0.0001;

  const rawMetaShare = measured
    ? meta / total
    : Math.max(0, Math.min(1, Number.isFinite(p.overheadShare) ? p.overheadShare : 0));
  const metaPct = Math.max(0, Math.min(100, Math.round(rawMetaShare * 100)));
  const dataPct = 100 - metaPct;
  const metadataBound = metaPct >= 50;

  const summary = measured
    ? `${dataPct}% file data · ${metaPct}% file metadata`
    : `~${dataPct}% file data · ~${metaPct}% file metadata (estimated)`;

  const bd = p.metaBreakdown;
  const breakdown =
    measured && bd
      ? `Folders ${fmtSubSec(bd.dirsSecs)} · Open/close/stat ${fmtSubSec(bd.openCloseSecs)} · Attributes ${fmtSubSec(bd.attrsSecs)}`
      : null;

  return { dataPct, metaPct, measured, metadataBound, summary, breakdown };
}
