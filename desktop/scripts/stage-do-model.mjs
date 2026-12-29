/**
 * Stage the two libraries that run Do's own model on a Mac (the "Gemma 4 E2B
 * Skyfall" model, `src-tauri/src/act/control_model.rs`):
 *
 *     liblitert-lm.dylib                   Google LiteRT-LM, from its PyPI wheel
 *     libLiteRtDispatch_AppleCoreAI.dylib  LiteRT's Apple Core AI dispatch
 *                                          library, from the archive that
 *                                          Google's PyPI package names
 *
 * The app is signed with the hardened runtime and checks every library it
 * opens, so these cannot be downloaded later: they are in the app and signed
 * with it, or the setting never shows. `do-model.tauri.conf.json` bundles
 * them from `src-tauri/target/native-deps/do-model/`.
 *
 * Off unless CLIPY_DO_MODEL=1 (or `--force`), so a release build is the same
 * as before until someone turns it on. Everything is pinned: the addresses
 * and the SHA-256 of what is staged (the same files Skyfall 0.4.0 ships,
 * https://github.com/PycKamil/skyfall, config/runtime.lock).
 */

import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { argv, env, exit } from "node:process";
import { fileURLToPath } from "node:url";
import { inflateRawSync } from "node:zlib";

export const LIBRARIES = [
  {
    name: "liblitert-lm.dylib",
    sha256: "2cf700abd2b3ccce104a8728689c2e2e9ca2bdcbc530707f3ae6f132ad56c5a8",
    // PyPI: litert-lm-api-nightly 0.21.0.dev20261217, macOS arm64.
    archive:
      "https://files.pythonhosted.org/packages/52/6d/2341e0fb16e79f9e7cd694ed283cd36585b295746e27b3a6275e50ee41cd/litert_lm_api_nightly-0.21.0.dev20261217-py3-none-macosx_12_0_arm64.whl",
    entry: "litert_lm/liblitert-lm.dylib",
  },
  {
    name: "libLiteRtDispatch_AppleCoreAI.dylib",
    sha256: "cbc11f6b32e828cf7664760e52b01db5e51fd0e012e2a0dfea034b26bb388f91",
    // Named by PyPI: ai-edge-litert-sdk-apple-coreai-nightly 2.6.0.dev20261218.
    archive: "https://storage.googleapis.com/litert/binaries/nightly/archive/litert_prebuilts_20261218.zip",
    entry: "macos_arm64/libLiteRtDispatch_AppleCoreAI.dylib",
  },
];

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const DEST = path.join(HERE, "..", "src-tauri", "target", "native-deps", "do-model");
/** Larger than either library; an entry that says more is refused. */
const MAX_ENTRY_BYTES = 128 * 1024 * 1024;

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

/** Bytes `from` to `to` (not included) of `url`, and how long the file is. */
async function range(url, from, to) {
  const response = await fetch(url, { headers: { Range: `bytes=${from}-${to - 1}` }, redirect: "error" });
  if (response.status !== 206) throw new Error(`${url}: HTTP ${response.status}, not part of the file`);
  const total = Number(response.headers.get("content-range")?.split("/")[1]);
  return { bytes: Buffer.from(await response.arrayBuffer()), total };
}

/**
 * Finds `name` in the list at the end of a zip file: how it is packed, its
 * size and where it is.
 */
export function findEntry(list, name) {
  for (let at = 0; at + 46 <= list.length && list.readUInt32LE(at) === 0x02014b50; ) {
    const [nameLength, extraLength, commentLength] = [28, 30, 32].map((field) => list.readUInt16LE(at + field));
    if (list.toString("utf8", at + 46, at + 46 + nameLength) === name) {
      return {
        method: list.readUInt16LE(at + 10),
        packed: list.readUInt32LE(at + 20),
        size: list.readUInt32LE(at + 24),
        offset: list.readUInt32LE(at + 42),
      };
    }
    at += 46 + nameLength + extraLength + commentLength;
  }
  return null;
}

/** One file out of a zip file on a server, without the rest: 600 MB in one case. */
async function fetchEntry(url, name) {
  const { total } = await range(url, 0, 1);
  if (!Number.isSafeInteger(total) || total < 22) throw new Error(`${url}: no length`);
  const tail = (await range(url, Math.max(0, total - 65_557), total)).bytes;
  const end = tail.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  if (end < 0) throw new Error(`${url}: not a zip file`);
  const [listSize, listAt] = [tail.readUInt32LE(end + 12), tail.readUInt32LE(end + 16)];
  const found = findEntry((await range(url, listAt, listAt + listSize)).bytes, name);
  if (!found) throw new Error(`${name} is not in ${url}`);
  if (found.size > MAX_ENTRY_BYTES || found.packed > MAX_ENTRY_BYTES) throw new Error(`${name} is too large`);
  const head = (await range(url, found.offset, found.offset + 30)).bytes;
  const start = found.offset + 30 + head.readUInt16LE(26) + head.readUInt16LE(28);
  const packed = (await range(url, start, start + found.packed)).bytes;
  if (found.method === 0) return packed;
  if (found.method !== 8) throw new Error(`${name} is packed in a way this script does not know`);
  return inflateRawSync(packed, { maxOutputLength: MAX_ENTRY_BYTES });
}

/** Downloads what is not there yet. Nothing is written before its hash fits. */
export async function stageDoModel(dest = DEST) {
  mkdirSync(dest, { recursive: true });
  for (const { name, sha256: expected, archive, entry } of LIBRARIES) {
    const to = path.join(dest, name);
    if (existsSync(to) && sha256(readFileSync(to)) === expected) {
      console.log(`[stage-do-model] ${name} is there`);
      continue;
    }
    rmSync(to, { force: true });
    const bytes = await fetchEntry(archive, entry);
    if (sha256(bytes) !== expected) throw new Error(`checksum mismatch for ${name}; it was not staged`);
    const partial = `${to}.partial-${process.pid}`;
    writeFileSync(partial, bytes, { mode: 0o755 });
    renameSync(partial, to);
    console.log(`[stage-do-model] ${name}: ${(bytes.length / 1024 / 1024).toFixed(1)} MB`);
  }
  return dest;
}

if (argv[1] && path.resolve(argv[1]) === fileURLToPath(import.meta.url)) {
  if (env.CLIPY_DO_MODEL !== "1" && !argv.includes("--force")) {
    console.log("[stage-do-model] skipped (CLIPY_DO_MODEL is not 1)");
    exit(0);
  }
  try {
    await stageDoModel();
  } catch (error) {
    console.error(`[stage-do-model] ${error instanceof Error ? error.message : error}`);
    exit(1);
  }
}
