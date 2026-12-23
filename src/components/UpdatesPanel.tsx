// Settings > Updates: which build this is, whether a newer one is out, and the buttons to get it.

import { useEffect, useState } from "react";
import { api, on, type ConnectionState, type UpdateInfo, type UpdateLatest } from "../api";
import { useStore } from "../store";
import { formatDate, formatSize, shortVersion } from "../util/format";
import { isMobileOs, openExternalUrl } from "../util/native";
import {
  isUpdateBlockedOnNetwork,
  mergeConnectionState,
  navigatorConnectionKind,
  shouldWarnAboutMobileData,
} from "../util/network";
import { usePulse } from "../util/pulse";
import { Icon } from "./Icons";

const DEFAULT_UPDATE_REPO = "enVIdPluginSuite/file-explorer";

/** Compare dot-separated semver strings cleanly (e.g. "42.0.0" > "41.7.0"). */
export function isVersionNewer(candidate: string, current: string): boolean {
  const parse = (v: string) =>
    v
      .trim()
      .replace(/^v/i, "")
      .split("-")[0]
      .split(".")
      .map((n) => parseInt(n, 10) || 0);
  const a = parse(candidate);
  const b = parse(current);
  const len = Math.max(a.length, b.length);
  for (let i = 0; i < len; i++) {
    const da = a[i] ?? 0;
    const db = b[i] ?? 0;
    if (da !== db) return da > db;
  }
  return false;
}

export interface GithubReleaseLike {
  draft?: boolean;
  prerelease?: boolean;
  tag_name?: string;
  target_commitish?: string;
  published_at?: string;
  created_at?: string;
  html_url?: string;
  assets?: { id?: number; name?: string; size?: number; browser_download_url?: string }[];
}

/** Pick the newest mobile release asset (.apk for Android, .ipa for iOS, or release page fallback). */
export function pickMobileReleaseUpdate(
  releases: GithubReleaseLike[],
  os: string | undefined,
): UpdateLatest | null {
  const wantedExt = os === "ios" ? ".ipa" : ".apk";
  let best: UpdateLatest | null = null;
  for (const r of releases) {
    if (r.draft || r.prerelease) continue;
    const tag = (r.tag_name ?? "").replace(/^v/i, "");
    const assets = Array.isArray(r.assets) ? r.assets : [];
    const match = assets.find((a) => (a.name ?? "").toLowerCase().endsWith(wantedExt));
    const url = match?.browser_download_url || r.html_url;
    if (!url) continue;
    const createdAt = r.published_at || r.created_at || "";
    const candidate: UpdateLatest = {
      source: "release",
      version: tag || null,
      runId: 0,
      artifactId: match?.id ?? 0,
      sha: /^[0-9a-f]{40}$/i.test(r.target_commitish ?? "") ? (r.target_commitish ?? "") : "",
      branch: r.target_commitish ?? "",
      createdAt,
      size: match?.size ?? 0,
      name: match?.name ?? (tag ? `v${tag}` : "Release"),
      downloadUrl: url,
    };
    if (!best || (createdAt && createdAt > best.createdAt)) {
      best = candidate;
    }
  }
  return best;
}

/** Resolve the best browser download / release page URL for Android & iOS updates. */
export function mobileUpdateDownloadUrl(info: UpdateInfo, repo?: string): string {
  const direct = info.latest?.downloadUrl?.trim();
  if (direct && /^https:\/\//i.test(direct)) return direct;
  const clean = (repo || DEFAULT_UPDATE_REPO).trim();
  const safeRepo = /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(clean) ? clean : DEFAULT_UPDATE_REPO;
  return `https://github.com/${safeRepo}/releases/latest`;
}

/** "37.13 (release)" or "f6e5d4c (build)". */
export const latestLabel = (l: UpdateInfo["latest"]) => (!l ? "" : l.source === "release" ? `${l.version ? shortVersion(l.version) : l.sha.slice(0, 7)} (release)` : `${l.sha.slice(0, 7)} (build)`);

function statusSummary(info: UpdateInfo, enabled: boolean | undefined): { tone: "ok" | "accent" | "warn" | "muted"; label: string } {
  if (info.ready) return { tone: "accent", label: "Ready to install" };
  if (info.failed) return { tone: "warn", label: "Install failed" };
  if (info.status === "error") return { tone: "warn", label: "Check failed" };
  if (info.status === "available") return { tone: "accent", label: "Update available" };
  if (info.status === "unknown") return { tone: "muted", label: "Build status unknown" };
  if (enabled === false) return { tone: "muted", label: "Checks turned off" };
  return { tone: "ok", label: "Up to date" };
}

export function UpdatesPanel() {
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [busy, setBusy] = useState<"check" | "download" | "install" | null>(null);
  const [checkAt, setCheckAt] = useState(0);
  const checkSpin = usePulse(checkAt, 850);
  const [error, setError] = useState("");
  const [conn, setConn] = useState<ConnectionState | null>(null);
  const enabled = useStore((s) => s.settings?.updates.enabled);
  const allowMobileData = useStore((s) => s.settings?.updates.allowMobileData === true);
  const os = useStore((s) => s.info?.os);
  const repo = useStore((s) => s.settings?.updates.repo) || DEFAULT_UPDATE_REPO;
  const mobileOs = isMobileOs(os);

  useEffect(() => {
    let alive = true;
    const syncNetwork = async (): Promise<ConnectionState | null> => {
      const hint = navigatorConnectionKind();
      await api.networkHintSet(hint).catch(() => {});
      const native = await api.networkStatus().catch(() => null);
      if (!native) return null;
      const merged = mergeConnectionState(native, hint);
      if (alive) setConn(merged);
      return merged;
    };

    void (async () => {
      const curConn = await syncNetwork();
      const s = await api.updateStatus().catch(() => null);
      if (!alive || !s) return;
      setInfo(s);
      if (enabled !== false && !isUpdateBlockedOnNetwork(curConn, allowMobileData)) {
        void api.updateCheck().then((checked) => alive && setInfo(checked)).catch(() => {});
      }
    })();

    const onChange = () => void syncNetwork();
    window.addEventListener("online", onChange);
    window.addEventListener("offline", onChange);
    const navConn = (navigator as unknown as { connection?: { addEventListener?: (t: string, cb: () => void) => void; removeEventListener?: (t: string, cb: () => void) => void } }).connection;
    navConn?.addEventListener?.("change", onChange);
    const offs = [on("update-ready", setInfo), on("update-available", setInfo), on("update-failed", setInfo)];
    return () => {
      alive = false;
      window.removeEventListener("online", onChange);
      window.removeEventListener("offline", onChange);
      navConn?.removeEventListener?.("change", onChange);
      offs.forEach((o) => void Promise.resolve(o).then((f) => f?.()));
    };
  }, [enabled, allowMobileData, repo]);

  const run = async (kind: "check" | "download" | "install", job: () => Promise<unknown>) => {
    setBusy(kind);
    if (kind === "check") setCheckAt(Date.now());
    setError("");
    try {
      const hint = navigatorConnectionKind();
      await api.networkHintSet(hint).catch(() => {});
      const r = await job();
      if (kind === "check") setInfo(r as UpdateInfo);
      else setInfo(await api.updateStatus());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  };

  const blockedByMobileData = isUpdateBlockedOnNetwork(conn, allowMobileData);
  const warnMobileData = shouldWarnAboutMobileData(conn);

  const openMobileDownload = () => {
    if (!info || blockedByMobileData) return;
    const url = mobileUpdateDownloadUrl(info, repo);
    setError("");
    if (!openExternalUrl(url)) {
      void api.termOpenUrl(url).catch(() => setError(`Could not open ${url}`));
    }
  };

  if (!info) return <p className="muted">Checking update state…</p>;
  const latest = info.latest;
  const when = info.lastCheck ? formatDate(info.lastCheck * 1000) : "Never";
  const newer = info.status === "available" || info.status === "unknown";
  const badge = statusSummary(info, enabled);
  const statusNote =
    blockedByMobileData
      ? "Update checks and downloads are paused on mobile data. Connect to Wi-Fi or enable mobile-data updates below."
      : info.status === "available"
      ? mobileOs
        ? "A newer mobile build is ready. Tap Download update to grab the installer in your browser."
        : "A newer build is ready to download."
      : info.message || (enabled === false ? "Automatic update checks are turned off." : "You are running the latest known build.");

  return (
    <div className="updates-panel">
      <div className="updates-hero">
        <div className="updates-hero-id">
          <div className="updates-version-row">
            <span className="updates-version-badge">v{shortVersion(info.version)}</span>
            <code className="updates-sha">{info.sha ? info.sha.slice(0, 7) : "local build"}</code>
            <span className="updates-status-pill" data-tone={badge.tone}>
              {badge.label}
            </span>
          </div>
          <p className={info.status === "error" ? "error-text updates-note" : "muted updates-note"}>{statusNote}</p>
        </div>
        <div className="updates-actions row-buttons">
          <button
            className="secondary reload-btn"
            data-spinning={busy === "check" ? "loop" : checkSpin}
            disabled={busy != null || enabled === false || blockedByMobileData}
            onClick={() => void run("check", api.updateCheck)}
          >
            <Icon name="refresh" size={13} /> {busy === "check" ? "Checking…" : "Check now"}
          </button>
          {mobileOs ? (
            <button
              className={newer ? "primary" : "secondary"}
              disabled={busy != null || blockedByMobileData}
              onClick={openMobileDownload}
            >
              <Icon name="download" size={13} /> {newer ? "Download update" : "Open releases page"}
            </button>
          ) : (
            newer &&
            !info.ready &&
            !info.failed && (
              <button
                className="primary"
                disabled={busy != null || blockedByMobileData}
                onClick={() => void run("download", api.updateDownload)}
              >
                <Icon name="download" size={13} /> {busy === "download" ? "Starting…" : info.status === "unknown" ? "Install newest build" : "Update now"}
              </button>
            )
          )}
          {info.ready && (
            <>
              <button className="primary" disabled={busy != null} onClick={() => void run("install", api.updateInstall)}>
                Restart to finish updating
              </button>
              <button className="secondary" disabled={busy != null} onClick={() => void run("check", async () => { await api.updateDiscard(); return api.updateStatus(); })}>
                Discard download
              </button>
            </>
          )}
        </div>
      </div>

      {warnMobileData && (
        <div className="updates-mobile-warning" role="alert">
          <strong>{conn?.onMobileData ? "Mobile data active" : "Not connected to Wi-Fi"}</strong>
          <span>
            {conn?.onMobileData
              ? blockedByMobileData
                ? "Checking and downloading updates is disabled while on mobile data to prevent cellular data charges. Connect to Wi-Fi or turn on \"Allow update checks and downloads on mobile data\" below."
                : "Downloading updates over cellular/mobile data may use significant mobile data."
              : "You are not currently connected to a Wi-Fi network. Downloading updates may consume mobile data if this connection is cellular or metered."}
          </span>
        </div>
      )}

      <div className="updates-meta-grid">
        <div className="updates-stat">
          <span className="updates-stat-label">Installed build</span>
          <strong className="updates-stat-val">
            {shortVersion(info.version)} {info.sha ? `(${info.sha.slice(0, 7)})` : "(custom)"}
          </strong>
        </div>
        {latest && (
          <div className="updates-stat">
            <span className="updates-stat-label">Newest build</span>
            <strong className="updates-stat-val">{latestLabel(latest)}</strong>
            <span className="muted updates-stat-sub">
              {formatDate(Date.parse(latest.createdAt))} · {formatSize(latest.size)}
            </span>
          </div>
        )}
        <div className="updates-stat">
          <span className="updates-stat-label">Last checked</span>
          <strong className="updates-stat-val">{when}</strong>
        </div>
      </div>

      {info.failed && (
        <div className="update-failed" role="alert">
          <strong>The last update did not install.</strong>
          <p>{info.failed.note}</p>
          <p className="muted">It is not downloaded again by itself. You can run the installer yourself and watch where it installs, or try the automatic update once more.</p>
          <div className="row-buttons">
            <button className="primary" disabled={busy != null} onClick={() => void run("install", api.updateInstallManual)}>
              Run the installer myself
            </button>
            <button className="secondary" disabled={busy != null} onClick={() => void run("check", async () => { await api.updateForgetFailure(); return api.updateStatus(); })}>
              Try the automatic update again
            </button>
          </div>
        </div>
      )}
      {error && <p className="error-text">{error}</p>}
      {newer && !info.ready && !mobileOs && <p className="muted">The download appears with your other transfers. When it is done you choose whether to restart now or later.</p>}
      {mobileOs && <p className="muted">Mobile systems manage app installation through your browser or installer — tapping Download takes you straight to the newest package.</p>}
    </div>
  );
}
