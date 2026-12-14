#!/usr/bin/env node
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");

export function formatDisplayVersion(version) {
  const parts = String(version).trim().split(".");
  if (parts.length === 3 && parts[0] !== "0" && parts[2] === "0") {
    return `${parts[0]}.${parts[1]}`;
  }
  return String(version).trim();
}

export function buildArtifactMeta({
  platform,
  artifact,
  version,
  sha = process.env.GITHUB_SHA || "",
  runId = process.env.GITHUB_RUN_ID || "",
  branch = process.env.GITHUB_REF_NAME || "",
  builtAt = new Date().toISOString(),
}) {
  return {
    version,
    displayVersion: formatDisplayVersion(version),
    platform,
    artifact,
    sha,
    runId: String(runId),
    branch,
    builtAt,
  };
}

function main() {
  const [platform, artifact, outDirArg] = process.argv.slice(2);
  if (!platform || !artifact || !outDirArg) {
    console.error("Usage: node scripts/write-artifact-meta.mjs <platform> <artifactName> <outDir>");
    process.exit(2);
  }
  const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
  const meta = buildArtifactMeta({
    platform,
    artifact,
    version: pkg.version,
  });
  const outDir = resolve(outDirArg);
  mkdirSync(outDir, { recursive: true });
  const outPath = join(outDir, "version.json");
  writeFileSync(outPath, `${JSON.stringify(meta, null, 2)}\n`);
  console.log(`Wrote ${outPath} (${meta.artifact} @ ${meta.version})`);
}

if (process.argv[1] && import.meta.url === new URL(`file://${resolve(process.argv[1]).replace(/\\/g, "/")}`).href) {
  main();
}
