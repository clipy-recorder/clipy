// @ts-check

/**
 * Puts the FFmpeg the recorder links against in `src-tauri/target/native-deps/`.
 *
 * macOS: fetches a prebuilt FFmpeg framework and unpacks it there. The
 * archive is Spacedrive's `native-deps` release (pinned version, SHA-256
 * checked before it is unpacked). Two places read the result:
 *   - `bundle.macOS.frameworks` in `tauri.conf.json` copies the framework
 *     into the app bundle;
 *   - `FFMPEG_DIR` in `src-tauri/.cargo/config.toml` points ffmpeg-sys-next
 *     at its headers and libraries when compiling.
 *
 * Windows (x64): fetches gyan.dev's FFmpeg 7.1 shared build (pinned version,
 * SHA-256 checked before it is unpacked), so `native-deps` directly holds
 * `bin`, `include` and `lib`. It includes libx264 and the import libraries
 * the MSVC linker needs.
 *
 * Both run again only when the pinned version or architecture changes (a
 * `.version` file records the last unpack).
 *
 * Linux: links `native-deps/include` and `native-deps/lib` to the system
 * FFmpeg that pkg-config reports (Debian and Ubuntu keep it under a multiarch
 * directory that ffmpeg-sys-next would not otherwise find), so the same
 * `FFMPEG_DIR` works there.
 *
 * On Windows and Linux, an `FFMPEG_DIR` you set yourself is used instead.
 */

import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, realpathSync } from "node:fs";
import { mkdir, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { basename, dirname, join, resolve, win32 } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

import { tarCommand } from "./stage-sherpa-onnx.mjs";

const run = promisify(execFile);
/** @param {string} msg */
const log = (msg) => console.log(`[setup-native-deps] ${msg}`);

const RELEASE = "v0.25";
const BASE_URL = `https://github.com/spacedriveapp/native-deps/releases/download/${RELEASE}`;
/** @type {Record<string, { name: string, sha256: string }>} Archive name and SHA-256 per CPU. */
const ARCHIVES = {
  aarch64: {
    name: "native-deps-aarch64-darwin-apple.tar.xz",
    sha256: "59c42dbf4dd2009c1d04c049df8d8e25f79fd2d245531e3d269d83407116c895",
  },
  x86_64: {
    name: "native-deps-x86_64-darwin-apple.tar.xz",
    sha256: "138f2bab8214d8971d043c1d42eb09039743b144c07a33fc6c76f774414407ce",
  },
};
/**
 * Windows x64. The .7z of the same release holds the same files; the .zip is
 * used because the tar.exe in every supported Windows can unpack it.
 */
const WINDOWS_STEM = "ffmpeg-7.1-full_build-shared";
export const WINDOWS_ARCHIVE = {
  stem: WINDOWS_STEM,
  name: `${WINDOWS_STEM}.zip`,
  url: `https://github.com/GyanD/codexffmpeg/releases/download/7.1/${WINDOWS_STEM}.zip`,
  sha256: "fedf38dbdd00fa189da06afb0abba69a19312412e05fa2e8e89b3c06aafebcdc",
};
/** The files a usable Windows FFmpeg folder has: headers for bindgen, the import library for the linker, the DLL to ship. */
const WINDOWS_REQUIRED = ["include\\libavcodec\\avcodec.h", "lib\\avcodec.lib", "bin\\avcodec-61.dll"];
/** bindgen reads FFmpeg's headers correctly with this LLVM (desktop/README.md, "FFmpeg"). */
export const LLVM_INSTALL_COMMAND = "winget install --exact --id LLVM.LLVM --version 18.1.8";
/** Only FFmpeg's own libraries and headers are kept from the framework. */
const KEEP = /^(libav|libsw|libpostproc)/;

const srcTauri = resolve(dirname(fileURLToPath(import.meta.url)), "..", "src-tauri");
const targetDir = join(srcTauri, "target");
const outDir = join(targetDir, "native-deps");
const marker = join(outDir, ".version");

function cpu() {
  const fromTriple = process.env.RUST_TARGET_TRIPLE?.split("-")[0];
  if (fromTriple) return fromTriple;
  return process.arch === "arm64" ? "aarch64" : "x86_64";
}

/** @param {string} file */
async function sha256(file) {
  return createHash("sha256").update(await readFile(file)).digest("hex");
}

/** @param {string} url @param {string} dest */
async function download(url, dest) {
  log(`downloading ${url}`);
  const res = await fetch(url);
  if (!res.ok) throw new Error(`download failed: HTTP ${res.status}`);
  const body = Buffer.from(await res.arrayBuffer());
  await writeFile(dest, body);
  log(`downloaded ${(body.length / 1048576).toFixed(1)} MB`);
}

/**
 * Returns `archive` in `dir`, downloading it unless a verified copy is there.
 * Throws when the download does not match the pinned SHA-256.
 * @param {{ name: string, url: string, sha256: string }} archive @param {string} dir
 */
async function fetchArchive(archive, dir) {
  await mkdir(dir, { recursive: true });
  const file = join(dir, archive.name);
  if (existsSync(file) && (await sha256(file)) === archive.sha256) return file;
  await download(archive.url, file);
  const actual = await sha256(file);
  if (actual !== archive.sha256) {
    await rm(file, { force: true });
    throw new Error(`checksum mismatch for ${archive.name}: expected ${archive.sha256}, got ${actual}`);
  }
  return file;
}

/** Removes everything in `dir` whose name does not match KEEP. @param {string} dir */
async function prune(dir) {
  if (!existsSync(dir)) return;
  for (const name of await readdir(dir)) {
    if (!KEEP.test(name)) await rm(join(dir, name), { recursive: true, force: true });
  }
}

/** macOS refuses to load unsigned dylibs; an ad-hoc signature is enough for local builds. @param {string} dir */
async function signDylibs(dir) {
  if (!existsSync(dir)) return;
  const identity = process.env.APPLE_SIGNING_IDENTITY || "-";
  const keychain = process.env.APPLE_KEYCHAIN ? ["--keychain", process.env.APPLE_KEYCHAIN] : [];
  const entries = await readdir(dir, { recursive: true, withFileTypes: true });
  const dylibs = entries.filter((e) => e.isFile() && e.name.endsWith(".dylib")).map((e) => join(e.parentPath, e.name));
  await Promise.all(
    dylibs.map((file) =>
      run("codesign", [...keychain, "-s", identity, "-f", file]).catch((err) => {
        console.warn(`[setup-native-deps] could not sign ${file}: ${err.message}`);
      }),
    ),
  );
}

/** Points `outDir` at the FFmpeg development files pkg-config knows about. */
async function linkSystemFfmpeg() {
  /** @param {string} variable */
  const pkgVar = async (variable) => {
    try {
      return (await run("pkg-config", [`--variable=${variable}`, "libavcodec"])).stdout.trim();
    } catch {
      throw new Error("FFmpeg development files not found: install them first (see desktop/README.md, Linux)");
    }
  };
  const include = await pkgVar("includedir");
  const lib = await pkgVar("libdir");
  // Debian and Ubuntu report /usr/include, but the headers are in the multiarch directory.
  const headers = [join(include, basename(lib)), include].find((dir) => existsSync(join(dir, "libavcodec", "avcodec.h")));
  if (!headers) throw new Error(`libavcodec/avcodec.h is not under ${include}`);

  await rm(outDir, { recursive: true, force: true });
  await mkdir(outDir, { recursive: true });
  await symlink(headers, join(outDir, "include"));
  await symlink(lib, join(outDir, "lib"));
  log(`linked system FFmpeg (${headers}, ${lib})`);
}

/**
 * Windows: unpacks the pinned FFmpeg into `<targetDir>/native-deps`.
 * @param {{
 *   env?: NodeJS.ProcessEnv, arch?: string, targetDir?: string, tar?: string,
 *   fetch?: typeof fetchArchive,
 *   exec?: (file: string, args: string[], options: { cwd: string }) => Promise<unknown>,
 * }} [options]
 */
export async function setupWindowsFfmpeg({
  env = process.env,
  arch = cpu(),
  targetDir: target = targetDir,
  tar = tarCommand(),
  fetch: fetchPinned = fetchArchive,
  exec = run,
} = {}) {
  if (env.FFMPEG_DIR) {
    log(`using FFmpeg from FFMPEG_DIR (${env.FFMPEG_DIR})`);
    return;
  }
  if (arch !== "x86_64") {
    throw new Error(
      `no pinned FFmpeg for ${arch} Windows: Clipy Local builds for x64. ` +
        "On Windows on ARM, use the x64 versions of Node.js and Rust (rustup default stable-x86_64-pc-windows-msvc).",
    );
  }
  const dest = join(target, "native-deps");
  const stampFile = join(dest, ".version");
  const complete = () => WINDOWS_REQUIRED.every((file) => existsSync(join(dest, ...file.split("\\"))));
  if (existsSync(stampFile) && (await readFile(stampFile, "utf8")) === WINDOWS_ARCHIVE.stem && complete()) {
    log(`up to date (${WINDOWS_ARCHIVE.stem})`);
    return;
  }

  await fetchPinned(WINDOWS_ARCHIVE, target);
  await rm(dest, { recursive: true, force: true });
  await mkdir(dest, { recursive: true });
  log(`unpacking into ${dest}`);
  try {
    // Relative paths: GNU tar reads `C:\...` as a remote host, and tar.exe
    // can fail on folder names outside the system code page.
    await exec(tar, ["-xf", WINDOWS_ARCHIVE.name, "-C", "native-deps", "--strip-components", "1"], { cwd: target });
  } catch (err) {
    throw new Error(
      `could not unpack ${WINDOWS_ARCHIVE.name} with ${tar}: ${/** @type {Error} */ (err).message}\n` +
        "  It needs the tar.exe that Windows 10 (1803) and later have in System32. You can also unpack\n" +
        `  ${join(target, WINDOWS_ARCHIVE.name)} yourself and set FFMPEG_DIR to the folder that holds bin, include and lib.`,
    );
  }
  if (!complete()) throw new Error(`${WINDOWS_ARCHIVE.name} did not unpack to bin, include and lib in ${dest}`);
  await writeFile(stampFile, WINDOWS_ARCHIVE.stem);
  log(`done (${WINDOWS_ARCHIVE.stem})`);
}

/**
 * The FFmpeg folder a Windows build uses: `FFMPEG_DIR` when set, otherwise
 * the one `pnpm setup:native-deps` unpacked. Throws when it is not usable.
 * @param {{ env: NodeJS.ProcessEnv, nativeDeps?: string, exists?: (file: string) => boolean }} options
 */
export function windowsFfmpegDir({ env, nativeDeps = outDir, exists = existsSync }) {
  const dir = env.FFMPEG_DIR || nativeDeps;
  const missing = ["bin", ...WINDOWS_REQUIRED.slice(0, 2)].find((entry) => !exists(win32.join(dir, entry)));
  if (!missing) return dir;
  throw new Error(
    env.FFMPEG_DIR
      ? `FFMPEG_DIR is ${dir}, which has no ${missing}. Point it at the folder of an FFmpeg 7 shared build ` +
          "that holds bin, include and lib, or unset it and run `pnpm setup:native-deps`."
      : "FFmpeg is not set up. Run `pnpm setup:native-deps` to download it, " +
          "or set FFMPEG_DIR to an FFmpeg 7 shared build (the folder that holds bin, include and lib).",
  );
}

/**
 * What to tell a Windows builder who has no libclang, or null when there is
 * one where bindgen looks (LIBCLANG_PATH, PATH, Program Files).
 * @param {{ env: NodeJS.ProcessEnv, exists?: (file: string) => boolean }} options
 */
export function missingLibclangMessage({ env, exists = existsSync }) {
  if (env.LIBCLANG_PATH) return null;
  const pathKey = Object.keys(env).find((key) => key.toLowerCase() === "path") ?? "PATH";
  const dirs = [
    win32.join(env.ProgramFiles || "C:\\Program Files", "LLVM", "bin"),
    ...(env[pathKey] ?? "").split(";").filter(Boolean),
  ];
  if (dirs.some((dir) => exists(win32.join(dir, "libclang.dll")))) return null;
  return (
    `libclang.dll was not found in ${dirs[0]} or on PATH. Compiling the FFmpeg bindings needs LLVM; install it with:\n` +
    `  ${LLVM_INSTALL_COMMAND}\n` +
    "If LLVM 18 is somewhere else, set LIBCLANG_PATH to its bin folder."
  );
}

async function main() {
  if (process.platform === "win32") return setupWindowsFfmpeg();
  if (process.platform === "linux") {
    if (process.env.FFMPEG_DIR) {
      log("using FFmpeg from FFMPEG_DIR");
      return;
    }
    return linkSystemFfmpeg();
  }
  if (process.platform !== "darwin") {
    log(`nothing to do on ${process.platform}`);
    return;
  }
  const arch = cpu();
  const archive = ARCHIVES[arch];
  if (!archive) throw new Error(`no native-deps archive for ${arch}`);

  const stamp = `${RELEASE}-${arch}`;
  if (existsSync(marker) && (await readFile(marker, "utf8")) === stamp) {
    log(`up to date (${stamp})`);
    return;
  }

  const archivePath = await fetchArchive({ ...archive, url: `${BASE_URL}/${archive.name}` }, targetDir);

  await rm(outDir, { recursive: true, force: true });
  await mkdir(outDir, { recursive: true });
  log(`unpacking into ${outDir}`);
  await run("tar", ["-xf", archivePath, "-C", outDir]);

  // The archive's top-level lib/ and include/ are symlinks into this
  // framework, so it keeps its upstream name.
  const framework = join(outDir, "Spacedrive.framework");
  await prune(join(framework, "Libraries"));
  await prune(join(framework, "Headers"));
  await rm(join(framework, "Resources", "Models"), { recursive: true, force: true });
  await signDylibs(join(framework, "Libraries"));

  await writeFile(marker, stamp);
  log(`done (${stamp})`);
}

// Compare real paths: Node resolves symlinks in `import.meta.url` but not in argv.
const invokedDirectly = (() => {
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
})();

if (invokedDirectly) {
  main().catch((err) => {
    console.error(`[setup-native-deps] ${err.message}`);
    process.exit(1);
  });
}
