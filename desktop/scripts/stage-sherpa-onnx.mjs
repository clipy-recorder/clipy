/**
 * Stage sherpa-onnx for the local edition on Windows (Clipy Local).
 *
 * The local edition links `clipy-local-stt` with sherpa-onnx's *shared*
 * libraries (crates/clipy-local-stt/README.md, "Windows linking risk"), so
 * two DLLs must sit beside `clipy-desktop.exe` on the user's machine, like the
 * FFmpeg DLLs (scripts/stage-ffmpeg-dlls.mjs):
 *
 *     onnxruntime.dll, sherpa-onnx-c-api.dll
 *
 * `sherpa-onnx-sys`'s build script downloads its prebuilt archive from GitHub
 * without checking a checksum. This script downloads the same pinned archive
 * itself (or takes it from SHERPA_ONNX_ARCHIVE_DIR), checks its SHA-256
 * against the value pinned here and in the crate README, then:
 *
 * - removes an unverified archive from the build script's cache and replaces
 *   its extracted libraries with the verified copy at Cargo's cached link path;
 * - copies the two DLLs into `src-tauri/sherpa-bin/`, which
 *   `tauri.local.windows.conf.json` bundles next to the executable;
 * - returns the archive folder, which `scripts/tauri-local.mjs` passes to the
 *   build as SHERPA_ONNX_ARCHIVE_DIR.
 *
 * No-op on non-Windows hosts (macOS keeps Apple Speech) unless `--force`.
 * Run directly, it prints `SHERPA_ONNX_ARCHIVE_DIR=<folder>`.
 *
 * Linux links sherpa-onnx *statically* (the crate's `static` feature), so
 * nothing ships beside the binary there. `stageLinuxSherpaOnnxArchive()` (or
 * `--linux`) only puts the verified static archive in a folder for
 * SHERPA_ONNX_ARCHIVE_DIR, so the build script never downloads an unchecked
 * copy; `scripts/tauri-local.mjs` calls it on Linux.
 */

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync, createReadStream, createWriteStream, existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync,
  renameSync, rmSync,
} from "node:fs";
import path from "node:path";
import { pipeline } from "node:stream/promises";
import { Readable } from "node:stream";
import { fileURLToPath } from "node:url";
import { argv, env, exit, platform } from "node:process";

/** Must equal the exact `sherpa-onnx-sys` version in crates/clipy-local-stt/Cargo.toml. */
export const SHERPA_ONNX_VERSION = "2.0.2";
export const ARCHIVE = `sherpa-onnx-v${SHERPA_ONNX_VERSION}-win-x64-shared-MT-Release-lib.tar.bz2`;
/** crates/clipy-local-stt/README.md, "Build-time download, proxies and pinning". */
export const ARCHIVE_SHA256 = "14db8ff397f56e4b102e958a2f29c3a13a2eb40643a3a4d0373b65b2b82c4bb3";
export const ARCHIVE_URL =
  `https://github.com/k2-fsa/sherpa-onnx/releases/download/v${SHERPA_ONNX_VERSION}/${ARCHIVE}`;
/** What ships beside the exe. `onnxruntime_providers_shared.dll` is for GPU providers only. */
export const DLLS = ["onnxruntime.dll", "sherpa-onnx-c-api.dll"];
const IMPORT_LIBS = ["onnxruntime.lib", "sherpa-onnx-c-api.lib"];
/** Linux x64, linked statically. crates/clipy-local-stt/README.md pins the same SHA-256. */
export const LINUX_ARCHIVE = `sherpa-onnx-v${SHERPA_ONNX_VERSION}-linux-x64-static-lib.tar.bz2`;
export const LINUX_ARCHIVE_SHA256 = "082743c80ec9d3fd739df174b9e46ab08ac77c9f57a1d2b09977a7fd5324727d";
export const LINUX_ARCHIVE_URL =
  `https://github.com/k2-fsa/sherpa-onnx/releases/download/v${SHERPA_ONNX_VERSION}/${LINUX_ARCHIVE}`;

const HERE = path.dirname(fileURLToPath(import.meta.url));
const TAURI_DIR = path.join(HERE, "..", "src-tauri");
const STEM = ARCHIVE.replace(/\.tar\.bz2$/, "");

async function sha256(file) {
  const hash = createHash("sha256");
  await pipeline(createReadStream(file), hash);
  return hash.digest("hex");
}

async function verified(file, expected = ARCHIVE_SHA256) {
  return existsSync(file) && (await sha256(file)) === expected;
}

async function download(dest, { url = ARCHIVE_URL, name = ARCHIVE, expected = ARCHIVE_SHA256 } = {}) {
  const partial = `${dest}.partial-${process.pid}`;
  const response = await fetch(url, { redirect: "follow" });
  if (!response.ok || !response.body) {
    throw new Error(`download of ${name} failed (HTTP ${response.status})`);
  }
  try {
    await pipeline(Readable.fromWeb(response.body), createWriteStream(partial));
    if ((await sha256(partial)) !== expected) {
      throw new Error(`checksum mismatch for the downloaded ${name}; nothing was staged`);
    }
    renameSync(partial, dest);
  } finally {
    rmSync(partial, { force: true });
  }
}

async function removeUnverifiedCachedArchive(cache) {
  const cachedArchive = path.join(cache, ARCHIVE);
  if (existsSync(cachedArchive) && !(await verified(cachedArchive))) {
    console.warn(`[stage-sherpa-onnx] removing an unverified ${cachedArchive}`);
    rmSync(cachedArchive, { force: true });
  }
}

/**
 * The tar that can unpack `archive` on this host. On Windows that is the
 * bsdtar in System32 (Windows 10 1803 and later), not whichever `tar` comes
 * first on PATH: from Git Bash or MSYS2 that is GNU tar, which reads the
 * archive path `C:\...` as a file on the remote host `C` ("Cannot connect to
 * C: resolve failed"), so staging failed for anyone building from those
 * shells.
 */
export function tarCommand() {
  if (platform !== "win32") return "tar";
  const systemTar = path.join(env.SystemRoot ?? env.windir ?? "C:\\Windows", "System32", "tar.exe");
  return existsSync(systemTar) ? systemTar : "tar";
}

function stageLibraries(archive, cache, destDir) {
  mkdirSync(cache, { recursive: true });
  const temp = mkdtempSync(path.join(cache, ".sherpa-extract-"));
  try {
    const result = spawnSync(tarCommand(), ["-xjf", archive, "-C", temp], { encoding: "utf8" });
    if (result.status !== 0) {
      throw new Error(`could not unpack ${ARCHIVE}: ${result.stderr || result.error}`);
    }
    const unpacked = path.join(temp, STEM);
    for (const name of [...DLLS, ...IMPORT_LIBS]) {
      if (!existsSync(path.join(unpacked, "lib", name))) {
        throw new Error(`${name} is missing from ${ARCHIVE}`);
      }
    }

    // Cargo can reuse the build-script output that already points to this directory.
    const extracted = path.join(cache, STEM);
    rmSync(extracted, { recursive: true, force: true });
    renameSync(unpacked, extracted);

    rmSync(destDir, { recursive: true, force: true });
    mkdirSync(destDir, { recursive: true });
    for (const dll of DLLS) {
      copyFileSync(path.join(extracted, "lib", dll), path.join(destDir, dll));
    }
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}

/**
 * Stage the archive and the DLLs. Returns `{ archiveDir, dlls }`, or null on
 * a non-Windows host without `force`.
 */
export async function stageSherpaOnnx({ force = false } = {}) {
  if (platform !== "win32" && !force) {
    console.log(`[stage-sherpa-onnx] platform=${platform}, skipping (Windows only)`);
    return null;
  }
  const targetDir = env.CARGO_TARGET_DIR ? path.resolve(env.CARGO_TARGET_DIR) : path.join(TAURI_DIR, "target");
  mkdirSync(targetDir, { recursive: true });
  const archiveDir = env.SHERPA_ONNX_ARCHIVE_DIR
    ? path.resolve(env.SHERPA_ONNX_ARCHIVE_DIR)
    : path.join(targetDir, "sherpa-onnx-archives");
  const archive = path.join(archiveDir, ARCHIVE);
  if (!(await verified(archive))) {
    if (env.SHERPA_ONNX_ARCHIVE_DIR) {
      throw new Error(
        `${archive} is missing or does not match the pinned SHA-256 ${ARCHIVE_SHA256}. ` +
          "Fix the file or unset SHERPA_ONNX_ARCHIVE_DIR to download it.",
      );
    }
    mkdirSync(archiveDir, { recursive: true });
    rmSync(archive, { force: true });
    console.log(`[stage-sherpa-onnx] downloading ${ARCHIVE_URL}`);
    await download(archive);
  }
  const cache = path.join(targetDir, "sherpa-onnx-prebuilt");
  await removeUnverifiedCachedArchive(cache);
  const destDir = path.join(TAURI_DIR, "sherpa-bin");
  stageLibraries(archive, cache, destDir);
  console.log(`[stage-sherpa-onnx] ${ARCHIVE} verified; ${DLLS.join(", ")} staged in ${destDir}`);
  return { archiveDir, dlls: readdirSync(destDir).sort() };
}

/**
 * Linux: the verified static archive in a folder for SHERPA_ONNX_ARCHIVE_DIR
 * (an existing SHERPA_ONNX_ARCHIVE_DIR must already hold it). Returns
 * `{ archiveDir }`.
 */
export async function stageLinuxSherpaOnnxArchive() {
  const targetDir = env.CARGO_TARGET_DIR ? path.resolve(env.CARGO_TARGET_DIR) : path.join(TAURI_DIR, "target");
  const archiveDir = env.SHERPA_ONNX_ARCHIVE_DIR
    ? path.resolve(env.SHERPA_ONNX_ARCHIVE_DIR)
    : path.join(targetDir, "sherpa-onnx-archives");
  const archive = path.join(archiveDir, LINUX_ARCHIVE);
  if (!(await verified(archive, LINUX_ARCHIVE_SHA256))) {
    if (env.SHERPA_ONNX_ARCHIVE_DIR) {
      throw new Error(
        `${archive} is missing or does not match the pinned SHA-256 ${LINUX_ARCHIVE_SHA256}. ` +
          "Fix the file or unset SHERPA_ONNX_ARCHIVE_DIR to download it.",
      );
    }
    mkdirSync(archiveDir, { recursive: true });
    rmSync(archive, { force: true });
    console.log(`[stage-sherpa-onnx] downloading ${LINUX_ARCHIVE_URL}`);
    await download(archive, { url: LINUX_ARCHIVE_URL, name: LINUX_ARCHIVE, expected: LINUX_ARCHIVE_SHA256 });
  }
  console.log(`[stage-sherpa-onnx] ${LINUX_ARCHIVE} verified in ${archiveDir}`);
  return { archiveDir };
}

// Compare real paths: Node resolves symlinks in `import.meta.url` but not in
// argv (macOS's temp folder, /var -> /private/var, would never match).
const invokedDirectly = (() => {
  try {
    return Boolean(argv[1]) && realpathSync(argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
})();

if (invokedDirectly) {
  try {
    const staged = argv.includes("--linux")
      ? await stageLinuxSherpaOnnxArchive()
      : await stageSherpaOnnx({ force: argv.includes("--force") });
    if (staged) console.log(`SHERPA_ONNX_ARCHIVE_DIR=${staged.archiveDir}`);
  } catch (error) {
    console.error(`[stage-sherpa-onnx] ${error.message}`);
    exit(1);
  }
}
