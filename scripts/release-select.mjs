#!/usr/bin/env node
import {
  appendFileSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { execFileSync } from "node:child_process";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

export const PLATFORMS = [
  { platform: "linux-x64", artifact: "fast-file-explorer-build-linux-x64" },
  { platform: "windows-x64", artifact: "fast-file-explorer-build-windows-x64" },
  { platform: "macos-arm64", artifact: "fast-file-explorer-build-macos-arm64" },
  { platform: "macos-x64", artifact: "fast-file-explorer-build-macos-x64" },
  { platform: "windows-arm64", artifact: "fast-file-explorer-build-windows-arm64" },
  { platform: "linux-arm64", artifact: "fast-file-explorer-build-linux-arm64" },
  { platform: "android", artifact: "fast-file-explorer-android" },
  { platform: "ios-unsigned", artifact: "fast-file-explorer-ios-unsigned" },
];

const INSTALLER_RE = /\.(exe|msi|deb|rpm|appimage|dmg|apk|ipa)$/i;

export function formatDisplayVersion(version) {
  const parts = String(version).trim().split(".");
  if (parts.length === 3 && parts[0] !== "0" && parts[2] === "0") {
    return `${parts[0]}.${parts[1]}`;
  }
  return String(version).trim();
}

export function compareSemverDesc(a, b) {
  const pa = String(a).split(".").map((n) => Number.parseInt(n, 10) || 0);
  const pb = String(b).split(".").map((n) => Number.parseInt(n, 10) || 0);
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i++) {
    const da = pa[i] ?? 0;
    const db = pb[i] ?? 0;
    if (da !== db) return db - da;
  }
  return 0;
}

export function collectInstallerFiles(rootDir) {
  if (!existsSync(rootDir)) return [];
  const out = [];
  const stack = [rootDir];
  while (stack.length > 0) {
    const cur = stack.pop();
    for (const entry of readdirSync(cur, { withFileTypes: true })) {
      const full = join(cur, entry.name);
      if (entry.isDirectory()) {
        stack.push(full);
      } else if (entry.isFile() && INSTALLER_RE.test(entry.name)) {
        out.push(full);
      }
    }
  }
  return out.sort();
}

export function findVersionMeta(rootDir) {
  if (!existsSync(rootDir)) return null;
  const stack = [rootDir];
  while (stack.length > 0) {
    const cur = stack.pop();
    const direct = join(cur, "version.json");
    if (existsSync(direct) && statSync(direct).isFile()) {
      try {
        const parsed = JSON.parse(readFileSync(direct, "utf8"));
        if (parsed && typeof parsed.version === "string" && parsed.version.trim()) {
          return parsed;
        }
      } catch {
        return null;
      }
    }
    for (const entry of readdirSync(cur, { withFileTypes: true })) {
      if (entry.isDirectory()) stack.push(join(cur, entry.name));
    }
  }
  return null;
}

/**
 * Picks fallback artifact candidates sorted newest-first, ignoring expired
 * artifacts and those produced by `excludeRunId`.
 */
export function pickFallbackCandidates(apiArtifacts, { artifactName, excludeRunId, allowedBranches = null }) {
  const excludeStr = excludeRunId == null ? "" : String(excludeRunId);
  return (apiArtifacts || [])
    .filter((a) => {
      if (!a || a.expired) return false;
      if (a.name !== artifactName) return false;
      const runIdStr = a.workflow_run?.id == null ? "" : String(a.workflow_run.id);
      if (excludeStr && runIdStr === excludeStr) return false;
      if (Array.isArray(allowedBranches) && allowedBranches.length > 0) {
        const b = a.workflow_run?.head_branch;
        if (!b || !allowedBranches.includes(b)) return false;
      }
      return true;
    })
    .sort((a, b) => Date.parse(b.created_at || "") - Date.parse(a.created_at || ""));
}

/**
 * Picks the latest version for a single platform when multiple valid builds exist
 * (prefers highest semver, breaking ties by most recent builtAt / current run).
 */
export function pickLatestForPlatform(candidates) {
  const valid = candidates.filter((c) => c && c.version && c.files?.length > 0);
  if (valid.length === 0) return null;
  return [...valid].sort((a, b) => {
    const verCmp = compareSemverDesc(a.version, b.version);
    if (verCmp !== 0) return verCmp;
    if (a.source !== b.source) return a.source === "current" ? -1 : 1;
    return Date.parse(b.builtAt || "") - Date.parse(a.builtAt || "");
  })[0];
}

/**
 * Computes the unique mode version across resolved platform builds.
 * Returns `{ mode: null, reason: "empty" | "tie" }` if there is no unique winner.
 */
export function computeUniqueMode(entries) {
  const valid = (entries || []).filter((e) => e && typeof e.version === "string" && e.version.trim() && e.files?.length > 0);
  if (valid.length === 0) {
    return {
      mode: null,
      displayVersion: null,
      tag: null,
      reason: "empty",
      counts: {},
      matching: [],
      excluded: [],
    };
  }

  const counts = {};
  for (const item of valid) {
    counts[item.version] = (counts[item.version] || 0) + 1;
  }

  const maxCount = Math.max(...Object.values(counts));
  const topVersions = Object.keys(counts).filter((v) => counts[v] === maxCount);
  if (topVersions.length !== 1) {
    return {
      mode: null,
      displayVersion: null,
      tag: null,
      reason: "tie",
      counts,
      matching: [],
      excluded: valid,
    };
  }

  const mode = topVersions[0];
  const displayVersion = formatDisplayVersion(mode);
  return {
    mode,
    displayVersion,
    tag: `v${displayVersion}`,
    reason: "ok",
    counts,
    matching: valid.filter((e) => e.version === mode),
    excluded: valid.filter((e) => e.version !== mode),
  };
}

async function fetchJson(url, token) {
  const res = await fetch(url, {
    headers: {
      Accept: "application/vnd.github+json",
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
      "User-Agent": "fast-file-explorer-release-select",
    },
  });
  if (!res.ok) {
    throw new Error(`GitHub API ${res.status} for ${url}: ${await res.text()}`);
  }
  return res.json();
}

async function downloadArtifactZip(archiveUrl, destZip, token) {
  const first = await fetch(archiveUrl, {
    redirect: "manual",
    headers: {
      Accept: "application/vnd.github+json",
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
      "User-Agent": "fast-file-explorer-release-select",
    },
  });

  let bytes;
  if (first.status >= 300 && first.status < 400) {
    const loc = first.headers.get("location");
    if (!loc) throw new Error(`Redirect without location for ${archiveUrl}`);
    const redirected = await fetch(loc);
    if (!redirected.ok) throw new Error(`Redirect fetch failed ${redirected.status}`);
    bytes = Buffer.from(await redirected.arrayBuffer());
  } else if (first.ok) {
    bytes = Buffer.from(await first.arrayBuffer());
  } else {
    throw new Error(`Artifact download failed ${first.status} for ${archiveUrl}`);
  }
  writeFileSync(destZip, bytes);
}

function unzipArchive(zipPath, destDir) {
  mkdirSync(destDir, { recursive: true });
  execFileSync("unzip", ["-oq", zipPath, "-d", destDir], { stdio: "ignore" });
}

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith("--") && i + 1 < argv.length) {
      out[a.slice(2)] = argv[i + 1];
      i++;
    }
  }
  return out;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const currentDir = resolve(args["current-dir"] || "current-artifacts");
  const outDir = resolve(args["out-dir"] || "release-files");
  const fallbackRoot = resolve(args["fallback-dir"] || "fallback-artifacts");
  const repo = args.repo || process.env.GITHUB_REPOSITORY || "";
  const excludeRunId = args["run-id"] || process.env.GITHUB_RUN_ID || "";
  const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN || "";

  mkdirSync(outDir, { recursive: true });
  const resolved = [];
  const missing = [];

  for (const spec of PLATFORMS) {
    const curArtifactDir = join(currentDir, spec.artifact);
    const curFiles = collectInstallerFiles(curArtifactDir);
    const curMeta = findVersionMeta(curArtifactDir);

    if (curFiles.length > 0 && curMeta?.version) {
      resolved.push({
        platform: spec.platform,
        artifact: spec.artifact,
        version: curMeta.version,
        builtAt: curMeta.builtAt || "",
        source: "current",
        files: curFiles,
      });
      continue;
    }

    let pickedFallback = null;
    if (repo && token) {
      try {
        const apiUrl = `https://api.github.com/repos/${repo}/actions/artifacts?name=${encodeURIComponent(spec.artifact)}&per_page=30`;
        const data = await fetchJson(apiUrl, token);
        const candidates = pickFallbackCandidates(data.artifacts, {
          artifactName: spec.artifact,
          excludeRunId,
        });
        for (const cand of candidates) {
          const candDir = join(fallbackRoot, spec.artifact, String(cand.id));
          const zipPath = join(fallbackRoot, `${spec.artifact}-${cand.id}.zip`);
          mkdirSync(fallbackRoot, { recursive: true });
          try {
            await downloadArtifactZip(cand.archive_download_url, zipPath, token);
            unzipArchive(zipPath, candDir);
            const files = collectInstallerFiles(candDir);
            const meta = findVersionMeta(candDir);
            if (files.length > 0 && meta?.version) {
              pickedFallback = {
                platform: spec.platform,
                artifact: spec.artifact,
                version: meta.version,
                builtAt: meta.builtAt || cand.created_at || "",
                source: `fallback(run:${cand.workflow_run?.id ?? cand.id})`,
                files,
              };
              break;
            }
          } catch (err) {
            console.warn(`Fallback candidate ${cand.id} for ${spec.artifact} skipped: ${err.message}`);
            rmSync(candDir, { recursive: true, force: true });
          }
        }
      } catch (err) {
        console.warn(`Artifact API query failed for ${spec.artifact}: ${err.message}`);
      }
    }

    if (pickedFallback) {
      resolved.push(pickedFallback);
    } else {
      missing.push(spec.platform);
    }
  }

  const selection = computeUniqueMode(resolved);
  const finalFiles = [];
  if (selection.mode) {
    for (const item of selection.matching) {
      for (const f of item.files) {
        const dest = join(outDir, basename(f));
        copyFileSync(f, dest);
        finalFiles.push(dest);
      }
    }
  }

  const summary = {
    shouldPublish: Boolean(selection.mode && finalFiles.length > 0),
    reason: selection.reason,
    mode: selection.mode,
    displayVersion: selection.displayVersion,
    tag: selection.tag,
    counts: selection.counts,
    matching: selection.matching.map((m) => ({ platform: m.platform, version: m.version, source: m.source })),
    excluded: selection.excluded.map((e) => ({ platform: e.platform, version: e.version, source: e.source })),
    missing,
    files: finalFiles,
  };

  if (args["summary-out"]) {
    writeFileSync(resolve(args["summary-out"]), `${JSON.stringify(summary, null, 2)}\n`);
  }

  const ghOut = process.env.GITHUB_OUTPUT;
  if (ghOut) {
    appendFileSync(ghOut, `should_publish=${summary.shouldPublish}\n`);
    appendFileSync(ghOut, `mode=${summary.mode ?? ""}\n`);
    appendFileSync(ghOut, `display_version=${summary.displayVersion ?? ""}\n`);
    appendFileSync(ghOut, `tag=${summary.tag ?? ""}\n`);
    appendFileSync(ghOut, `reason=${summary.reason}\n`);
  }

  console.log(JSON.stringify(summary, null, 2));
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((err) => {
    console.error(err);
    process.exit(1);
  });
}
