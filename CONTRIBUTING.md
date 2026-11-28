# Contributing to Clipy

Thanks for helping. This repository holds the packages that turn a screen recording into an AREC
file on your own machine, and the Clipy desktop app built from them.

## Ways to help

- Pick an issue labelled `good first issue` or `help wanted`. Comment on it
  first so two people do not build the same thing.
- Report a bug in the code here with the "Bug in the code here" template. A
  short screen recording of the problem helps a lot.
- Try the Chrome extension, the iPhone or Android app or the web app, and
  report anything that does not work as you expected with the "Bug in a Clipy
  app" template. Record it with Clipy and paste the share link; the Clipy team
  reproduces it and replies in the issue.
- Suggest a feature for any Clipy app or for the code here with the feature
  template, starting from the problem you want solved.
- Improve the docs. Small fixes are welcome without an issue.
- Share what your agent watched or recorded in
  [Discussions](https://github.com/clipy-recorder/clipy/discussions) (Show
  and tell). Real uses tell us what to build next.

Security problems go through [SECURITY.md](SECURITY.md), not public issues.

## Your first contribution in about 15 minutes

1. Fork the repository and clone your fork.
2. `pnpm install --frozen-lockfile && pnpm test` (Node.js 20.19 or newer).
   The package suites run on macOS, Windows and Linux.
3. Pick an issue labelled
   [`good first issue`](https://github.com/clipy-recorder/clipy/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22)
   and comment "I'd like to take this". If nobody else has claimed it, it is
   yours; a maintainer confirms in the thread.
4. Make the change on a branch, run the tests again, and open a pull request
   that says what changed and how you tested it.

No issue that fits? Docs fixes, clearer error messages, more tests and new
examples in `plugins/` are always welcome without one.

## What to expect from us

- A first response on every issue and pull request within a working day.
- A claimed issue stays yours for seven days. If you need longer, say so in
  the thread; if it goes quiet, we ask before opening it up again.
- Review comments say what would make the change mergeable, not just what is
  wrong.
- Every merged pull request is credited by name in the release notes, and
  shows on the contributors graph in the README.
- Questions are welcome in the issue thread or in
  [Discussions](https://github.com/clipy-recorder/clipy/discussions); answers
  there help the next person too.

## Layout

| Path | What it is | Tooling |
|---|---|---|
| `packages/moments` | Picks the moments worth a screenshot | TypeScript, Vitest |
| `packages/config` | Provider and transcription settings | TypeScript, Vitest |
| `packages/capture` | Screen capture with ffmpeg | TypeScript, Vitest |
| `packages/transcribe` | Speech to timestamped segments | TypeScript, Vitest |
| `plugins/` | Claude Code plugins and skills: `/watch`, `/record` and the Record with Clipy button | Markdown skills, TypeScript |
| `desktop/` | The Clipy desktop app | Tauri 2 (Rust) and React |

The packages form one pnpm workspace at the root. `desktop/` is its own pnpm
project with its own lockfile.

## Packages

You need Node.js 20.19 or newer and pnpm (the version in `package.json`,
`packageManager`; `corepack enable` picks it up).

```bash
pnpm install --frozen-lockfile
pnpm run typecheck
pnpm test
```

The capture package's real-recording tests run only on Linux with Xvfb and an
ffmpeg that has x11grab and libx264 (`sudo apt-get install ffmpeg xvfb xauth
libxtst6`); elsewhere they are skipped and the rest of the suite still runs.
The other packages run anywhere.

`packages/moments/src/generated/` is generated from the code the hosted
Clipy uses, so both pick moments the same way. Propose changes to it in a
pull request as usual; a maintainer applies the change at its source so the
next sync keeps it.

## Desktop app

You need Rust 1.88 or newer, Node.js 20.19 or newer and pnpm. On macOS, Xcode or
the Command Line Tools. On Windows, Visual Studio Build Tools with the C++
workload and a shared FFmpeg 7 build with `FFMPEG_DIR` pointing at it. Full
build notes are in [desktop/README.md](desktop/README.md).

```bash
cd desktop
pnpm install --frozen-lockfile
pnpm tauri:icon
pnpm setup:native-deps            # macOS: downloads the FFmpeg framework
pnpm exec tsc --noEmit
bash scripts/test-rust.sh --locked --lib
node --test scripts/desktop-packaging.test.mjs scripts/speech-permissions.test.mjs
pnpm tauri:dev                    # run the desktop app
```

The crates in `desktop/src-tauri/crates/` have their own `cargo test`.

## Troubleshooting

### Node.js and pnpm

- **Wrong Node.js or pnpm version:** Both the root packages and `desktop/` require **Node.js 20.19 or newer**. Enable Corepack so `pnpm` automatically uses the version pinned in each `packageManager` field (`pnpm@10.18.0` at the root, `pnpm@10.34.5` in `desktop/`):

  ```bash
  corepack enable
  ```

- **Separate pnpm workspaces:** The repository root (`pnpm-workspace.yaml`) and `desktop/` (`desktop/pnpm-workspace.yaml`) are separate `pnpm` projects with separate lockfiles. Running `pnpm install --frozen-lockfile` at the root does not install `desktop/` dependencies—run it inside `desktop/` as well before building or testing the desktop app:

  ```bash
  cd desktop
  pnpm install --frozen-lockfile
  ```

### Root packages and Linux capture tests

- **Normal monorepo sync message:** Running scripts in `packages/moments` or `packages/config` runs `scripts/sync-from-monorepo.mjs` and prints:

  ```text
  [sync] monorepo lib/ not found, keeping existing generated files
  ```

  This is expected in the open-source repository. If it fails saying `typescript is not installed`, install dependencies at the repository root first:

  ```bash
  pnpm install --frozen-lockfile
  ```

- **Linux capture tests skipped or failing:** The real-recording tests in `packages/capture` only run on Linux when `Xvfb` and `ffmpeg` (with `x11grab` and `libx264`) are installed; otherwise they are skipped. Install the CI dependencies on Debian/Ubuntu with:

  ```bash
  sudo apt-get update && sudo apt-get install -y --no-install-recommends ffmpeg xvfb xauth libxtst6
  ```

  - Without `xauth` (installable with `sudo apt install xauth`), virtual display access-control tests are skipped and `Xvfb` starts without access control.
  - Without `libxtst6` or `python3`, simulated clicks and pointer position recording do not run.
  - On **Wayland** with `DISPLAY` unset, `x11grab` cannot capture the screen; use an X11 session, XWayland, or `Xvfb` (under XWayland, native Wayland windows record as black).

### Desktop app (`desktop/`)

- **Missing icons or wrong Cargo features:** Inside `desktop/`, generate the icons once from `src-tauri/app-icon.svg` before building or running Rust checks so `src-tauri/icons/` exists:

  ```bash
  pnpm tauri:icon
  ```

  Use `pnpm tauri:dev` and `pnpm tauri:build` rather than running `tauri` or `cargo` with custom flags:

  ```bash
  pnpm tauri:dev
  pnpm tauri:build
  ```

  The default `local` feature is required, and building with `--features cloud` or `--no-default-features` fails by design (the official app sources are not in this repository).

- **FFmpeg version mismatch (FFmpeg 8 fails):** `desktop/` targets the **FFmpeg 7 ABI**. FFmpeg 8 removed `libavcodec/avfft.h`, which breaks `ffmpeg-sys-next` bindgen compilation.

#### macOS

- **Missing toolchain:** Install Xcode or the Xcode Command Line Tools (`build.rs` uses `xcrun` and `swiftc`). Running the app requires macOS 12.3 or newer.
- **Missing FFmpeg framework or `dyld` errors in tests:** Run `setup:native-deps` inside `desktop/` before your first `pnpm tauri:dev` (or install Homebrew `ffmpeg@7`):

  ```bash
  pnpm setup:native-deps
  ```

  Run Rust tests via `test-rust.sh` instead of bare `cargo test` so `DYLD_FALLBACK_LIBRARY_PATH` points to `src-tauri/target/native-deps/Spacedrive.framework/Libraries`:

  ```bash
  bash scripts/test-rust.sh --locked --lib
  ```

  If encoder tests need `ffprobe`, install `ffmpeg`:

  ```bash
  brew install ffmpeg
  ```

- **Testing `clipy-local-stt` offline or on macOS:** Run the crate tests inside `desktop/src-tauri/crates/clipy-local-stt` with `--no-default-features` so Cargo does not try to download the `sherpa-onnx` archive:

  ```bash
  cargo test --locked --no-default-features
  ```

- **Permissions stop working after a rebuild:** Self-built apps are signed ad hoc, so macOS resets Screen Recording and Accessibility grants on rebuild. Toggle **Clipy Local** off and back on in **System Settings > Privacy & Security**.

#### Windows

- **Missing C++ build tools:** Install Visual Studio Build Tools with the **Desktop development with C++** workload.
- **FFmpeg errors (`FFMPEG_DIR`, `no DLLs`, or `avutil-59.dll was not found`):** Download a **shared** FFmpeg 7 build with `libx264` (not a static build, which has no `.dll` files), set `FFMPEG_DIR` to the extracted folder containing `bin`, `include`, and `lib`, and add its `bin` folder to `PATH`.
- **Running `cargo check` directly without `pnpm tauri:dev` or `pnpm tauri:build`:** `tauri-build` checks bundled resources in `build.rs`, so prepare the frontend and stage native resources inside `desktop/` first:

  ```bash
  pnpm install --frozen-lockfile
  pnpm tauri:icon
  pnpm run build
  node scripts/stage-ffmpeg-dlls.mjs
  node scripts/stage-segmentation-assets.mjs
  node scripts/stage-sherpa-onnx.mjs
  ```

  Then run Cargo in `desktop/src-tauri`:

  ```bash
  cargo check --locked
  ```

- **`sherpa-onnx-sys` TLS proxy failure (`invalid peer certificate: UnknownIssuer`):** Download `sherpa-onnx-v2.0.2-win-x64-shared-MT-Release-lib.tar.bz2`, verify its SHA-256 (`14db8ff397f56e4b102e958a2f29c3a13a2eb40643a3a4d0373b65b2b82c4bb3`), and set `SHERPA_ONNX_ARCHIVE_DIR` to the folder containing it.

## Pull requests

- Keep each pull request to one change. Say what it does and how you tested
  it. Screenshots or a short recording help for anything visible.
- CI runs the package tests on Linux, the desktop tests on macOS, and a
  compile check on Windows. Run the relevant
  ones locally first.
- Keep the privacy promise: with no model provider and on-device
  transcription, nothing leaves the machine. A change that sends data
  anywhere new needs a line in the "Where your data goes" table of the
  README.
- Do not add telemetry, analytics or calls to any Clipy service.
- New dependencies need a reason in the pull request. Prefer small, widely
  used crates and packages with a licence compatible with Apache-2.0.

## Licence and sign-off

This repository is licensed under Apache-2.0. By opening a pull request you agree
that your contribution is licensed under the same terms (section 5 of the
licence). There is no contributor licence agreement and no sign-off line to
add.

## Hiring

We also use real issues from this repository in our hiring process.
Candidates work on distinct issues in their own forks, and shortlisted
candidates open pull requests here like anyone else, under the
`hiring-cohort` label. Everyone's contribution is reviewed the same way.

## Conduct

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
