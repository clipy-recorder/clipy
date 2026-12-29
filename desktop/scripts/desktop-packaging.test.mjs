import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { findEntry, LIBRARIES } from "./stage-do-model.mjs";
import { missingLibclangMessage, setupWindowsFfmpeg, WINDOWS_ARCHIVE, windowsFfmpegDir } from "./setup-native-deps.mjs";

const desktopDir = fileURLToPath(new URL("..", import.meta.url));
const readConfig = (name) => JSON.parse(readFileSync(path.join(desktopDir, "src-tauri", name), "utf8"));

test("macOS config has no Windows resources or staging hooks", () => {
  const config = readConfig("tauri.conf.json");
  assert.deepEqual(Object.keys(config.bundle.resources).sort(), [
    "LICENSES/Apache-2.0.txt",
  ]);
  assert.equal(config.build.beforeBuildCommand, "pnpm run build");
  assert.equal(config.build.beforeDevCommand, "pnpm run dev");
  assert.equal(config.build.beforeBundleCommand, undefined);
  assert.deepEqual(config.bundle.macOS.frameworks, ["target/native-deps/Spacedrive.framework"]);
});

test("the libraries of Do's own model are bundled only on request, pinned", () => {
  const frameworks = readConfig("do-model.tauri.conf.json").bundle.macOS.frameworks;
  // A later config replaces the whole list, so this one has the others too.
  const parakeet = readConfig("parakeet.tauri.conf.json").bundle.macOS.frameworks;
  assert.deepEqual(frameworks, [...parakeet, ...LIBRARIES.map(({ name }) => `target/native-deps/do-model/${name}`)]);
  for (const { sha256, archive } of LIBRARIES) {
    assert.match(sha256, /^[0-9a-f]{64}$/);
    assert.match(archive, /^https:\/\/(files\.pythonhosted\.org|storage\.googleapis\.com)\/.*2026/);
  }
  // The app's code opens exactly these.
  const code = readFileSync(path.join(desktopDir, "src-tauri/src/act/control_model.rs"), "utf8");
  for (const { name } of LIBRARIES) assert.ok(code.includes(`"${name}"`), name);
  const skipped = spawnSync(process.execPath, [path.join(desktopDir, "scripts/stage-do-model.mjs")], {
    encoding: "utf8", env: { ...process.env, CLIPY_DO_MODEL: "" },
  });
  assert.equal(skipped.status, 0);
  assert.match(skipped.stdout, /skipped/);
  // Nothing that weakens the app came with them.
  const entitlements = readFileSync(path.join(desktopDir, "src-tauri/entitlements.plist"), "utf8");
  assert.doesNotMatch(entitlements, /disable-library-validation|allow-unsigned|allow-dyld/);
});

test("one file is found in the list at the end of a zip file", () => {
  const entry = (name, offset) => {
    const head = Buffer.alloc(46);
    head.writeUInt32LE(0x02014b50, 0);
    head.writeUInt16LE(8, 10);
    head.writeUInt32LE(5, 20);
    head.writeUInt32LE(9, 24);
    head.writeUInt16LE(name.length, 28);
    head.writeUInt16LE(3, 30);
    head.writeUInt32LE(offset, 42);
    return Buffer.concat([head, Buffer.from(name), Buffer.alloc(3)]);
  };
  const list = Buffer.concat([entry("a/one", 0), entry("a/two", 77)]);
  assert.deepEqual(findEntry(list, "a/two"), { method: 8, packed: 5, size: 9, offset: 77 });
  assert.equal(findEntry(list, "two"), null);
  assert.equal(findEntry(Buffer.alloc(10), "two"), null);
});

test("Windows adds DLLs beside the executable and stages before Rust dev/build", () => {
  const config = readConfig("tauri.windows.conf.json");
  assert.equal(config.bundle.resources["ffmpeg-bin/*.dll"], "./");
  assert.equal(config.bundle.resources["segmentation/*"], "segmentation/");
  // On-device transcription (Settings → Transcription, Dictate) is in the
  // official Windows app too, so it ships the verified sherpa-onnx DLLs.
  assert.equal(config.bundle.resources["sherpa-bin/*.dll"], "./");
  const stage =
    "node scripts/stage-ffmpeg-dlls.mjs && node scripts/stage-segmentation-assets.mjs && node scripts/stage-sherpa-onnx.mjs";
  assert.equal(config.build.beforeBuildCommand, `${stage} && pnpm run build`);
  assert.equal(config.build.beforeDevCommand, `${stage} && pnpm run dev`);
  assert.equal(config.build.beforeBundleCommand, undefined);
});

function segmentationFixture(t) {
  const root = mkdtempSync(path.join(tmpdir(), "clipy-segmentation-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "scripts"));
  copyFileSync(path.join(desktopDir, "scripts/stage-segmentation-assets.mjs"), path.join(root, "scripts/stage-segmentation-assets.mjs"));
  const wasm = path.join(root, "node_modules/@mediapipe/tasks-vision/wasm");
  const dest = path.join(root, "src-tauri/segmentation");
  mkdirSync(wasm, { recursive: true });
  mkdirSync(dest, { recursive: true });
  const run = (platform) => spawnSync(process.execPath, [
    "--input-type=module", "-e",
    `import { syncBuiltinESMExports } from 'node:module';
     Object.defineProperty(process, 'platform', { value: ${JSON.stringify(platform)} });
     syncBuiltinESMExports();
     await import('./scripts/stage-segmentation-assets.mjs');`,
  ], { cwd: root, encoding: "utf8" });
  return { wasm, dest, run };
}

test("segmentation staging is a no-op on macOS", (t) => {
  const { dest, run } = segmentationFixture(t);
  const result = run("darwin");
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readdirSync(dest), []);
});

test("Windows stages the MediaPipe runtime beside the committed models", (t) => {
  const { wasm, dest, run } = segmentationFixture(t);
  writeFileSync(path.join(dest, "selfie_segmenter.tflite"), "model");
  writeFileSync(path.join(dest, "selfie_segmenter.onnx"), "model");
  writeFileSync(path.join(wasm, "vision_wasm_internal.js"), "loader");
  writeFileSync(path.join(wasm, "vision_wasm_internal.wasm"), "binary");
  writeFileSync(path.join(wasm, "vision_wasm_nosimd_internal.wasm"), "unused");
  const result = run("win32");
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readdirSync(dest).sort(), [
    "selfie_segmenter.onnx", "selfie_segmenter.tflite", "vision_wasm_internal.js", "vision_wasm_internal.wasm",
  ]);
});

test("Windows segmentation staging fails without the models or the package", (t) => {
  const { wasm, dest, run } = segmentationFixture(t);
  let result = run("win32");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /selfie_segmenter\.tflite is missing/);
  writeFileSync(path.join(dest, "selfie_segmenter.tflite"), "model");
  result = run("win32");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /selfie_segmenter\.onnx is missing/);
  writeFileSync(path.join(dest, "selfie_segmenter.onnx"), "model");
  result = run("win32");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Run pnpm install/);
  assert.equal(existsSync(path.join(wasm, "vision_wasm_internal.js")), false);
});

function fixture(t) {
  const root = mkdtempSync(path.join(tmpdir(), "clipy-packaging-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "scripts"));
  copyFileSync(path.join(desktopDir, "scripts/stage-ffmpeg-dlls.mjs"), path.join(root, "scripts/stage-ffmpeg-dlls.mjs"));
  const ffmpeg = path.join(root, "ffmpeg");
  const bin = path.join(ffmpeg, "bin");
  mkdirSync(bin, { recursive: true });
  const dest = path.join(root, "src-tauri/ffmpeg-bin");
  // Run the real staging script against temporary files. Only host detection
  // is substituted, so Windows filesystem cases can also run on macOS CI.
  const run = (platform, ffmpegDir = ffmpeg) => spawnSync(process.execPath, [
    "--input-type=module", "-e",
    `import { syncBuiltinESMExports } from 'node:module';
     Object.defineProperty(process, 'platform', { value: ${JSON.stringify(platform)} });
     syncBuiltinESMExports();
     await import('./scripts/stage-ffmpeg-dlls.mjs');`,
  ], { cwd: root, env: { ...process.env, FFMPEG_DIR: ffmpegDir }, encoding: "utf8" });
  return { root, bin, dest, run };
}

test("staging is a no-op on macOS without FFMPEG_DIR", (t) => {
  const { dest, run } = fixture(t);
  const result = run("darwin", "");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(existsSync(dest), false);
});

test("restaging FFmpeg drops DLLs removed from the shared build", (t) => {
  const { bin, dest, run } = fixture(t);
  writeFileSync(path.join(bin, "avutil-59.dll"), "current");
  writeFileSync(path.join(bin, "old-codec.DLL"), "old");
  const first = run("win32");
  assert.equal(first.status, 0, first.stderr);
  assert.ok(existsSync(path.join(dest, "old-codec.DLL")));

  rmSync(path.join(bin, "old-codec.DLL"));
  writeFileSync(path.join(dest, "notes.txt"), "keep");
  const second = run("win32");
  assert.equal(second.status, 0, second.stderr);
  assert.deepEqual(readdirSync(dest).sort(), ["avutil-59.dll", "notes.txt"]);
});

test("Windows stages DLLs on a clean checkout, excluding executables", (t) => {
  const { bin, dest, run } = fixture(t);
  writeFileSync(path.join(bin, "avutil-59.dll"), "first");
  writeFileSync(path.join(bin, "avcodec-61.dll"), "codec");
  writeFileSync(path.join(bin, "ffmpeg.exe"), "exe");
  mkdirSync(path.join(bin, "unused.dll"));
  const result = run("win32");
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readdirSync(dest).sort(), ["avcodec-61.dll", "avutil-59.dll"]);
  assert.equal(readFileSync(path.join(dest, "avutil-59.dll"), "utf8"), "first");
});

test("failed FFmpeg restaging keeps previously staged DLLs until a successful retry", (t) => {
  const { bin, dest, run } = fixture(t);
  writeFileSync(path.join(bin, "old-codec.dll"), "old");
  const first = run("win32");
  assert.equal(first.status, 0, first.stderr);

  rmSync(path.join(bin, "old-codec.dll"));
  writeFileSync(path.join(bin, "new-codec.dll"), "new");
  // A directory at the output path makes the copy fail on every test platform.
  const blocked = path.join(dest, "new-codec.dll");
  mkdirSync(blocked);
  const failed = run("win32");
  assert.equal(failed.status, 1, failed.stderr);
  assert.equal(readFileSync(path.join(dest, "old-codec.dll"), "utf8"), "old");

  rmdirSync(blocked);
  const retry = run("win32");
  assert.equal(retry.status, 0, retry.stderr);
  assert.deepEqual(readdirSync(dest), ["new-codec.dll"]);
  assert.equal(readFileSync(path.join(dest, "new-codec.dll"), "utf8"), "new");
});

test("Windows rejects missing FFmpeg configuration and empty shared builds", (t) => {
  const { root, bin, run } = fixture(t);
  const malformed = path.join(root, "malformed");
  mkdirSync(malformed);
  writeFileSync(path.join(malformed, "bin"), "not a directory");
  mkdirSync(path.join(bin, "unused.dll"));
  for (const [dir, message] of [
    ["", /FFMPEG_DIR is not set[\s\S]*pnpm setup:native-deps/],
    [path.join(root, "missing"), /no bin directory/],
    [malformed, /no bin directory/],
    [path.join(root, "ffmpeg"), /no DLLs/],
  ]) {
    const result = run("win32", dir);
    assert.equal(result.status, 1);
    assert.match(result.stderr, message);
  }
});

test("Windows stages the FFmpeg setup:native-deps unpacked when FFMPEG_DIR is unset", (t) => {
  const { root, bin, dest, run } = fixture(t);
  writeFileSync(path.join(bin, "avutil-59.dll"), "from FFMPEG_DIR");
  const native = path.join(root, "src-tauri/target/native-deps/bin");
  mkdirSync(native, { recursive: true });
  writeFileSync(path.join(native, "avutil-59.dll"), "from native-deps");
  let result = run("win32", "");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(path.join(dest, "avutil-59.dll"), "utf8"), "from native-deps");
  result = run("win32");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(path.join(dest, "avutil-59.dll"), "utf8"), "from FFMPEG_DIR");
});

const WINDOWS_FFMPEG_FILES = ["bin/avcodec-61.dll", "lib/avcodec.lib", "include/libavcodec/avcodec.h"];

/** Runs the Windows FFmpeg setup in a temporary folder, with a download and a tar that only record their calls. */
function windowsFfmpegFixture(t, { files = WINDOWS_FFMPEG_FILES } = {}) {
  const targetDir = mkdtempSync(path.join(tmpdir(), "clipy-ffmpeg-"));
  t.after(() => rmSync(targetDir, { recursive: true, force: true }));
  t.mock.method(console, "log", () => {});
  const native = path.join(targetDir, "native-deps");
  const calls = [];
  const setup = (options = {}) => setupWindowsFfmpeg({
    env: {},
    arch: "x86_64",
    targetDir,
    tar: "tar.exe",
    fetch: async (archive, dir) => {
      calls.push(["fetch", archive, dir]);
    },
    exec: async (file, args, { cwd }) => {
      calls.push(["exec", file, args, cwd]);
      for (const name of files) {
        mkdirSync(path.dirname(path.join(native, name)), { recursive: true });
        writeFileSync(path.join(native, name), name);
      }
    },
    ...options,
  });
  return { targetDir, native, calls, setup };
}

test("Windows setup unpacks the pinned FFmpeg once", async (t) => {
  const { targetDir, native, calls, setup } = windowsFfmpegFixture(t);
  mkdirSync(path.join(native, "bin"), { recursive: true });
  writeFileSync(path.join(native, "bin/avcodec-60.dll"), "another version");
  await setup();
  assert.match(WINDOWS_ARCHIVE.sha256, /^[0-9a-f]{64}$/);
  assert.deepEqual(calls, [
    ["fetch", WINDOWS_ARCHIVE, targetDir],
    ["exec", "tar.exe", ["-xf", WINDOWS_ARCHIVE.name, "-C", "native-deps", "--strip-components", "1"], targetDir],
  ]);
  assert.deepEqual(readdirSync(native).sort(), [".version", "bin", "include", "lib"]);
  assert.deepEqual(readdirSync(path.join(native, "bin")), ["avcodec-61.dll"], "files of another version are gone");

  await setup();
  assert.equal(calls.length, 2, "up to date");
  rmSync(path.join(native, "lib"), { recursive: true });
  await setup();
  assert.equal(calls.length, 4, "an incomplete folder is unpacked again");
  writeFileSync(path.join(native, ".version"), "ffmpeg-7.0-full_build-shared");
  await setup();
  assert.equal(calls.length, 6, "another version is replaced");
});

test("Windows setup leaves FFMPEG_DIR alone, on any CPU", async (t) => {
  const { native, calls, setup } = windowsFfmpegFixture(t);
  await setup({ env: { FFMPEG_DIR: "D:\\ffmpeg" }, arch: "aarch64" });
  assert.deepEqual(calls, []);
  assert.equal(existsSync(native), false);
});

test("Windows setup on ARM explains itself instead of fetching x64 files", async (t) => {
  const { calls, setup } = windowsFfmpegFixture(t);
  await assert.rejects(setup({ arch: "aarch64" }), /no pinned FFmpeg for aarch64 Windows[\s\S]*x64 versions of Node\.js and Rust/);
  assert.deepEqual(calls, []);
});

test("Windows setup records nothing when the download or the unpacking fails", async (t) => {
  const { native, setup } = windowsFfmpegFixture(t, { files: ["bin/avcodec-61.dll"] });
  const marker = path.join(native, ".version");
  await assert.rejects(setup({ fetch: async () => { throw new Error("checksum mismatch"); } }), /checksum mismatch/);
  assert.equal(existsSync(native), false, "nothing is unpacked");
  await assert.rejects(setup({ exec: async () => { throw new Error("tar failed"); } }), /tar failed[\s\S]*set FFMPEG_DIR/);
  assert.equal(existsSync(marker), false);
  await assert.rejects(setup(), /did not unpack to bin, include and lib/);
  assert.equal(existsSync(marker), false);
});

test("the Windows build picks FFMPEG_DIR, then the unpacked FFmpeg, and says what is missing", () => {
  const native = "C:\\clipy\\desktop\\src-tauri\\target\\native-deps";
  const folder = (dir) => ["bin", "include\\libavcodec\\avcodec.h", "lib\\avcodec.lib"].map((name) => `${dir}\\${name}`);
  const pick = (env, present) => windowsFfmpegDir({ env, nativeDeps: native, exists: (file) => present.includes(file) });
  const both = [...folder(native), ...folder("D:\\ffmpeg")];
  assert.equal(pick({ FFMPEG_DIR: "D:\\ffmpeg" }, both), "D:\\ffmpeg");
  assert.equal(pick({}, both), native);
  assert.equal(pick({ FFMPEG_DIR: "" }, both), native);
  assert.throws(() => pick({}, []), /Run `pnpm setup:native-deps`[\s\S]*or set FFMPEG_DIR/);
  // A wrong FFMPEG_DIR is reported, not silently replaced.
  assert.throws(() => pick({ FFMPEG_DIR: "D:\\ffmpeg\\bin" }, both), /FFMPEG_DIR is D:\\ffmpeg\\bin, which has no bin/);
  assert.throws(() => pick({ FFMPEG_DIR: "D:\\x" }, ["D:\\x\\bin"]), /has no include\\libavcodec\\avcodec\.h/);
});

test("a Windows build without libclang gets the pinned winget command", () => {
  const message = (env, ...present) => missingLibclangMessage({ env, exists: (file) => present.includes(file) });
  assert.match(message({}), /C:\\Program Files\\LLVM\\bin[\s\S]*winget install --exact --id LLVM\.LLVM --version 18\.1\.8/);
  assert.equal(message({}, "C:\\Program Files\\LLVM\\bin\\libclang.dll"), null);
  assert.equal(message({ ProgramFiles: "D:\\Programs" }, "D:\\Programs\\LLVM\\bin\\libclang.dll"), null);
  assert.equal(message({ Path: "C:\\Windows;D:\\llvm\\bin" }, "D:\\llvm\\bin\\libclang.dll"), null);
  assert.equal(message({ LIBCLANG_PATH: "D:\\llvm\\bin" }), null);
});

test("Windows refreshes changed DLL bytes even when their size is unchanged", (t) => {
  const { bin, dest, run } = fixture(t);
  writeFileSync(path.join(bin, "avutil-59.dll"), "first");
  assert.equal(run("win32").status, 0);
  writeFileSync(path.join(bin, "avutil-59.dll"), "later");
  const result = run("win32");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(path.join(dest, "avutil-59.dll"), "utf8"), "later");
});

test("the local edition's ad-hoc macOS build skips the hardened runtime", () => {
  // Hardened runtime enforces library validation, and ad-hoc signed FFmpeg
  // dylibs fail it, so the self-built app would crash at launch.
  const local = readConfig("tauri.conf.json");
  assert.equal(local.bundle.macOS.signingIdentity, "-");
  assert.equal(local.bundle.macOS.hardenedRuntime, false);
});

test("the local edition bundles the sherpa-onnx DLLs on Windows only", () => {
  // tauri.conf.json is the local edition's config here: only the Windows
  // overlay adds files.
  assert.deepEqual(readConfig("tauri.conf.json").bundle.resources, { "LICENSES/Apache-2.0.txt": "LICENSES/Apache-2.0.txt" });
  const windows = readConfig("tauri.local.windows.conf.json");
  assert.deepEqual(windows.bundle.resources, { "sherpa-bin/*.dll": "./" });
  const pkg = JSON.parse(readFileSync(path.join(desktopDir, "package.json"), "utf8"));
  assert.equal(pkg.scripts["tauri:dev"], "pnpm run setup:native-deps && node scripts/tauri-local.mjs dev");
  assert.equal(pkg.scripts["tauri:build"], "pnpm run setup:native-deps && node scripts/tauri-local.mjs build");
  const wrapper = readFileSync(path.join(desktopDir, "scripts/tauri-local.mjs"), "utf8");
  assert.match(wrapper, /const CARGO_ARGS = \[\];/);
  assert.match(wrapper, /tauri\.local\.windows\.conf\.json/);
  assert.match(wrapper, /path\.join\(ffmpegDir, "bin"\)/);
  assert.match(wrapper, /\.join\(path\.delimiter\)/);
});

const SHERPA_ARCHIVE = "sherpa-onnx-v2.0.2-win-x64-shared-MT-Release-lib.tar.bz2";

function sherpaFixture(t) {
  const root = mkdtempSync(path.join(tmpdir(), "clipy-sherpa-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "scripts"));
  mkdirSync(path.join(root, "src-tauri/target"), { recursive: true });
  copyFileSync(path.join(desktopDir, "scripts/stage-sherpa-onnx.mjs"), path.join(root, "scripts/stage-sherpa-onnx.mjs"));
  const archives = path.join(root, "archives");
  mkdirSync(archives);
  // The real staging script; only host detection is substituted.
  const run = (platform, archiveDir = archives, targetDir = "", extraEnv = {}) => spawnSync(process.execPath, [
    "--input-type=module", "-e",
    `import { syncBuiltinESMExports } from 'node:module';
     Object.defineProperty(process, 'platform', { value: ${JSON.stringify(platform)} });
     syncBuiltinESMExports();
     const { stageSherpaOnnx } = await import('./scripts/stage-sherpa-onnx.mjs');
     try { console.log(JSON.stringify(await stageSherpaOnnx())); }
     catch (error) { console.error(error.message); process.exit(1); }`,
  ], {
    cwd: root,
    env: { ...process.env, SHERPA_ONNX_ARCHIVE_DIR: archiveDir, CARGO_TARGET_DIR: targetDir, ...extraEnv },
    encoding: "utf8",
  });
  return { root, archives, run };
}

test("sherpa-onnx staging is a no-op off Windows", (t) => {
  const { root, run } = sherpaFixture(t);
  const result = run("darwin");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(existsSync(path.join(root, "src-tauri/sherpa-bin")), false);
});

test("sherpa-onnx staging refuses an archive that does not match the pinned checksum", (t) => {
  const { root, archives, run } = sherpaFixture(t);
  let result = run("win32");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /missing or does not match the pinned SHA-256/);
  writeFileSync(path.join(archives, SHERPA_ARCHIVE), "tampered");
  result = run("win32");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /does not match the pinned SHA-256/);
  assert.equal(existsSync(path.join(root, "src-tauri/sherpa-bin")), false);
});

// The real archive is 8 MB; set SHERPA_ONNX_TEST_ARCHIVE_DIR to a folder that
// holds it to run the full staging path.
const realArchives = process.env.SHERPA_ONNX_TEST_ARCHIVE_DIR;
test("sherpa-onnx staging restores verified import libraries at Cargo's cached link path", {
  skip: !realArchives || !existsSync(path.join(realArchives ?? "", SHERPA_ARCHIVE)),
}, (t) => {
  const { root, run } = sherpaFixture(t);
  const targetDir = path.join(root, "shared-target");
  const cache = path.join(targetDir, "sherpa-onnx-prebuilt");
  const stem = SHERPA_ARCHIVE.replace(/\.tar\.bz2$/, "");
  const libDir = path.join(cache, stem, "lib");
  mkdirSync(libDir, { recursive: true });
  writeFileSync(path.join(libDir, "stale.lib"), "unverified extracted file");
  writeFileSync(path.join(cache, SHERPA_ARCHIVE), "unverified download");
  const result = run("win32", realArchives, targetDir);
  assert.equal(result.status, 0, result.stderr);
  const staged = JSON.parse(result.stdout.trim().split("\n").at(-1));
  assert.equal(staged.archiveDir, path.resolve(realArchives));
  assert.deepEqual(staged.dlls, ["onnxruntime.dll", "sherpa-onnx-c-api.dll"]);
  assert.deepEqual(readdirSync(path.join(root, "src-tauri/sherpa-bin")).sort(), staged.dlls);
  assert.equal(existsSync(path.join(cache, SHERPA_ARCHIVE)), false, "unverified cached archive removed");
  assert.equal(existsSync(path.join(libDir, "stale.lib")), false, "unverified extracted file removed");
  for (const lib of ["sherpa-onnx-c-api.lib", "onnxruntime.lib"]) {
    assert.ok(existsSync(path.join(libDir, lib)), `verified ${lib} staged for the linker`);
  }

  // A restored Rust cache can contain build artifacts without the native archive.
  rmSync(path.join(libDir, "sherpa-onnx-c-api.lib"));
  const restaged = run("win32", realArchives, targetDir);
  assert.equal(restaged.status, 0, restaged.stderr);
  assert.ok(existsSync(path.join(libDir, "sherpa-onnx-c-api.lib")));
});

// Git Bash and MSYS2 put GNU tar first on PATH; it reads `C:\...` as a
// remote host and cannot unpack the archive. A decoy `tar.exe` that fails
// stands in for it, so the staging must not depend on which `tar` is first.
test("sherpa-onnx staging on Windows does not use the first tar on PATH", {
  skip: process.platform !== "win32" || !realArchives || !existsSync(path.join(realArchives ?? "", SHERPA_ARCHIVE)),
}, (t) => {
  const { root, run } = sherpaFixture(t);
  const decoy = path.join(root, "decoy-bin");
  mkdirSync(decoy);
  // where.exe exits with an error for tar's arguments, as GNU tar does here.
  copyFileSync(path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "where.exe"), path.join(decoy, "tar.exe"));
  const pathKey = Object.keys(process.env).find((key) => key.toUpperCase() === "PATH") ?? "PATH";
  const result = run("win32", realArchives, "", { [pathKey]: `${decoy}${path.delimiter}${process.env[pathKey] ?? ""}` });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readdirSync(path.join(root, "src-tauri/sherpa-bin")).sort(), ["onnxruntime.dll", "sherpa-onnx-c-api.dll"]);
});

// Tauri merges src-tauri/tauri.linux.conf.json (the official app's Linux
// packaging) into every Linux build from this repository, the local edition
// included, before tauri-local.mjs adds tauri.local.linux.conf.json. The
// merge is a JSON merge patch, so the two `files` maps combine unless the
// local overlay removes the official entries with null. Without that, Clipy
// Local's .deb also shipped clipy.svg and clipy.xml, and dpkg refused to
// install it beside Clipy ("trying to overwrite ... also in package clipy").
// The public repository has no official tauri.linux.conf.json, so the nulls
// remove nothing there and the test below has nothing to compare.
function mergePatch(target, patch) {
  if (patch === null || typeof patch !== "object" || Array.isArray(patch)) return patch;
  const out = target && typeof target === "object" && !Array.isArray(target) ? { ...target } : {};
  for (const [key, value] of Object.entries(patch)) {
    if (value === null) delete out[key];
    else out[key] = mergePatch(out[key], value);
  }
  return out;
}

const hasOfficialConfig = existsSync(path.join(desktopDir, "src-tauri/tauri.local.conf.json"));
test("A Clipy Local Linux package built here ships no file the official Clipy package ships", {
  skip: !hasOfficialConfig && "there is only one Linux config here",
}, () => {
  const official = mergePatch(readConfig("tauri.conf.json"), readConfig("tauri.linux.conf.json"));
  let local = official;
  for (const overlay of ["tauri.local.conf.json", "tauri.local.linux.conf.json"]) {
    local = mergePatch(local, readConfig(overlay));
  }
  for (const format of ["deb", "rpm", "appimage"]) {
    const officialPaths = Object.keys(official.bundle.linux[format].files ?? {});
    const localPaths = Object.keys(local.bundle.linux[format].files ?? {});
    assert.ok(officialPaths.length > 0, `the official ${format} adds files`);
    assert.ok(localPaths.length > 0, `the local ${format} adds files`);
    const shared = localPaths.filter((p) => officialPaths.includes(p));
    assert.deepEqual(shared, [], `the local ${format} must not ship the official app's files`);
  }
});

test("Linux bundles deb, AppImage and rpm with a .desktop entry, MIME type and every icon size", () => {
  const base = readConfig("tauri.conf.json");
  const linux = readConfig("tauri.linux.conf.json");
  assert.deepEqual(linux.bundle.targets, ["deb", "appimage", "rpm"]);
  // A fixed, space-free binary name: /usr/bin/clipy-local. (The installed
  // entry is still named after the product: "Clipy Local.desktop".)
  assert.equal(linux.mainBinaryName, "clipy-local");

  // .arec gets its own MIME type (a Markdown subclass), never text/markdown
  // itself, which would make Clipy the handler for every Markdown file.
  const [arec] = linux.bundle.fileAssociations;
  assert.deepEqual(arec.ext, ["arec"]);
  assert.equal(arec.mimeType, "text/x-arec");
  const mime = readFileSync(path.join(desktopDir, "src-tauri/linux/clipy-local-mime.xml"), "utf8");
  assert.match(mime, /<mime-type type="text\/x-arec">/);
  assert.match(mime, /<glob pattern="\*\.arec"\/>/);
  assert.match(mime, /<sub-class-of type="text\/markdown"\/>/);

  // The .desktop entry passes files and links on (%U), and claims the MIME
  // type and the deep-link scheme the base config declares.
  const desktop = readFileSync(path.join(desktopDir, "src-tauri/linux/clipy-local.desktop"), "utf8");
  assert.match(desktop, /^Exec=\{\{exec\}\} %U$/m);
  const [scheme] = base.plugins["deep-link"].desktop.schemes;
  const mimeTypes = desktop.match(/^MimeType=(.*)$/m)[1].split(";").filter(Boolean);
  assert.deepEqual(mimeTypes.sort(), [arec.mimeType, `x-scheme-handler/${scheme}`].sort());

  for (const format of ["deb", "rpm"]) {
    const config = linux.bundle.linux[format];
    assert.equal(config.desktopTemplate, "linux/clipy-local.desktop");
    assert.equal(config.files["/usr/share/mime/packages/clipy-local.xml"], "linux/clipy-local-mime.xml");
    assert.equal(config.files["/usr/share/icons/hicolor/scalable/apps/clipy-local.svg"], "app-icon.svg");
    for (const source of Object.values(config.files)) {
      // null removes an official app entry from the merged config (below).
      if (source === null) continue;
      assert.ok(existsSync(path.join(desktopDir, "src-tauri", source)), `${source} exists`);
    }
  }
  assert.equal(linux.bundle.linux.appimage.files["/usr/share/mime/packages/clipy-local.xml"], "linux/clipy-local-mime.xml");

  // deb and rpm use the distribution's FFmpeg (the AppImage carries its own).
  for (const lib of ["libavcodec", "libavformat", "libavutil", "libswscale", "libswresample"]) {
    assert.ok(linux.bundle.linux.deb.depends.some((d) => d.startsWith(lib)), `deb depends on ${lib}`);
    assert.ok(linux.bundle.linux.rpm.depends.some((d) => d.startsWith(`${lib}.so.`)), `rpm requires ${lib}`);
  }

  // Icons for every hicolor size, from 16 to 512 (scalable above).
  const sizes = linux.bundle.icon.map((icon) => path.basename(icon));
  for (const size of ["16x16", "24x24", "32x32", "48x48", "64x64", "128x128", "256x256"]) {
    assert.ok(sizes.includes(`${size}.png`), `${size} icon`);
  }
  assert.ok(sizes.includes("icon.png"), "512 icon");
  // tauri-codegen embeds the first .png as the default window icon, and the
  // tray icon is built from it: 256px stays sharp at every tray and window
  // size (16px would be blurry) at a quarter of the 512's embedded RGBA.
  assert.equal(linux.bundle.icon.find((icon) => icon.endsWith(".png")), "icons/hicolor/256x256.png");
  // Tauri files a `@2x` icon under a `256x256@2` folder no icon theme reads.
  assert.ok(!sizes.some((icon) => icon.includes("@2x")), "no @2x icon on Linux");
  const wrapper = readFileSync(path.join(desktopDir, "scripts/tauri-local.mjs"), "utf8");
  assert.match(wrapper, /const LINUX_EXTRA_ICON_SIZES = \[16, 24, 48, 256\];/);
  assert.match(wrapper, /src-tauri\/icons\/hicolor/);
});

function linuxSherpaFixture(t) {
  const root = mkdtempSync(path.join(tmpdir(), "clipy-sherpa-linux-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "scripts"));
  copyFileSync(path.join(desktopDir, "scripts/stage-sherpa-onnx.mjs"), path.join(root, "scripts/stage-sherpa-onnx.mjs"));
  const run = (archiveDir) => spawnSync(process.execPath, [path.join(root, "scripts/stage-sherpa-onnx.mjs"), "--linux"], {
    cwd: root,
    env: { ...process.env, SHERPA_ONNX_ARCHIVE_DIR: archiveDir, CARGO_TARGET_DIR: path.join(root, "target") },
    encoding: "utf8",
  });
  return { root, run };
}

const LINUX_SHERPA_ARCHIVE = "sherpa-onnx-v2.0.2-linux-x64-static-lib.tar.bz2";

test("Linux sherpa-onnx staging refuses an archive that does not match the pinned checksum", (t) => {
  const { root, run } = linuxSherpaFixture(t);
  const archives = path.join(root, "archives");
  mkdirSync(archives);
  writeFileSync(path.join(archives, LINUX_SHERPA_ARCHIVE), "tampered");
  const result = run(archives);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /does not match the pinned SHA-256 082743c8/);
});

test("Linux sherpa-onnx staging accepts the verified static archive", {
  skip: !realArchives || !existsSync(path.join(realArchives ?? "", LINUX_SHERPA_ARCHIVE)),
}, (t) => {
  const { run } = linuxSherpaFixture(t);
  const result = run(realArchives);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, new RegExp(`SHERPA_ONNX_ARCHIVE_DIR=${path.resolve(realArchives)}`));
});
