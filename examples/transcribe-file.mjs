#!/usr/bin/env node
// Transcribes a video or audio file on this machine: downloads the
// english-fast model with downloadModel if modelStatus says it is missing
// (free, one time, nothing leaves your machine), transcribes with kind: "local",
// and prints segments with times.
//
// With --none, it uses kind: "none" to measure duration without transcribing
// and prints the resulting gap.
//
// Run it from the repository root:
//   pnpm install --frozen-lockfile
//   pnpm --filter @clipy/transcribe build
//   node examples/transcribe-file.mjs <file> [--none]

import { existsSync } from "node:fs";
import { resolve } from "node:path";

let transcribeModule;
try {
  transcribeModule = await import("@clipy/transcribe");
} catch {
  try {
    transcribeModule = await import("../packages/transcribe/dist/index.js");
  } catch (err) {
    if (err?.code !== "ERR_MODULE_NOT_FOUND") throw err;
    console.error(
      "@clipy/transcribe is not built yet. Run `pnpm install --frozen-lockfile && pnpm --filter @clipy/transcribe build` first.",
    );
    process.exit(1);
  }
}

const { transcribe, downloadModel, modelStatus, formatBytes, LOCAL_MODELS } = transcribeModule;

function printUsage() {
  console.log(`Usage: node examples/transcribe-file.mjs <file> [--none]

Transcribe an audio or video file using local on-device speech models.

Arguments:
  <file>        Path to a media file (mp4, wav, m4a, etc.)

Options:
  --none        Skip transcription (kind: "none") and report the gap over the file
  -h, --help    Show this help message
`);
}

const rawArgs = process.argv.slice(2);
let isNone = false;
let filePath = null;

for (const arg of rawArgs) {
  if (arg === "--help" || arg === "-h") {
    printUsage();
    process.exit(0);
  } else if (arg === "--none") {
    isNone = true;
  } else if (!arg.startsWith("-") && filePath === null) {
    filePath = arg;
  }
}

if (!filePath) {
  console.error("Error: missing input file.\n");
  printUsage();
  process.exit(1);
}

const fullPath = resolve(filePath);
if (!existsSync(fullPath)) {
  console.error(`Error: file not found: ${fullPath}`);
  process.exit(1);
}

// 20223 ms becomes 00:20.223 (or 1:02:20.223 for >1 hour)
function clock(ms) {
  const total = Math.max(0, Math.round(ms));
  const hours = Math.floor(total / 3600000);
  const minutes = String(Math.floor((total % 3600000) / 60000)).padStart(2, "0");
  const seconds = String(Math.floor((total % 60000) / 1000)).padStart(2, "0");
  const millis = String(total % 1000).padStart(3, "0");
  return hours > 0 ? `${hours}:${minutes}:${seconds}.${millis}` : `${minutes}:${seconds}.${millis}`;
}

const MODEL = "english-fast";

if (!isNone) {
  const status = modelStatus(MODEL);
  if (!status.installed) {
    const spec = LOCAL_MODELS?.[MODEL];
    const sizeInfo = spec?.sizeBytes && formatBytes ? ` (${formatBytes(spec.sizeBytes)})` : "";
    console.log(`Downloading ${MODEL} model${sizeInfo} (free, one-time)...`);

    let lastDownloadPct = -1;
    await downloadModel(MODEL, {
      onProgress: (fraction) => {
        const pct = Math.round(fraction * 100);
        if (pct !== lastDownloadPct) {
          lastDownloadPct = pct;
          process.stdout.write(`\rDownloading ${MODEL}: ${pct}%`);
        }
      },
    });
    process.stdout.write("\nModel downloaded.\n");
  }
}

const config = isNone ? { kind: "none" } : { kind: "local", model: MODEL };

let lastProgressMsg = "";
const onProgress = (p) => {
  const pct = Math.round(p.fraction * 100);
  const msg = `[${p.stage}] ${pct}%`;
  if (msg !== lastProgressMsg) {
    lastProgressMsg = msg;
    if (process.stdout.isTTY) {
      process.stdout.write(`\rProgress: ${msg}   `);
    } else {
      console.log(`Progress: ${msg}`);
    }
  }
};

const result = await transcribe(fullPath, config, { onProgress });
if (process.stdout.isTTY && lastProgressMsg) {
  process.stdout.write("\n");
}

if (result.segments.length > 0) {
  for (const seg of result.segments) {
    const speaker = seg.speaker ? ` [Speaker ${seg.speaker}]` : "";
    console.log(`[${clock(seg.startMs)} -> ${clock(seg.endMs)}]${speaker} ${seg.text}`);
  }
}

if (result.gaps.length > 0) {
  for (const gap of result.gaps) {
    console.log(`[${clock(gap.startMs)} -> ${clock(gap.endMs)}] gap: ${gap.reason}`);
  }
}
