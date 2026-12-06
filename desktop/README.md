# Clipy Local, the desktop app

A menu-bar app for macOS and a system-tray app for Windows that records your
screen, camera and voice and turns each take into an AREC file on your own
machine: the video, the transcript, the moments that matter and a screenshot
of each, ready for an AI agent to read. No account, nothing uploaded.

The app is called **Clipy Local** (`Clipy Local.app` on macOS, "Clipy Local"
in the Windows Start menu, in the menu bar or tray, and in System Settings
when macOS asks for permissions). You build it yourself from this
repository. It is built with Tauri 2 (Rust) and a Vite + React window.

Clipy Local is not the Clipy app. The full Clipy app, with share links anyone
can watch, AI with no keys to manage, search across all your recordings and
team workspaces, is available on multiple platforms:

- [Desktop app (macOS and Windows)](https://clipy.online/download)
- [iPhone and iPad (App Store)](https://apps.apple.com/app/clipy-screen-recorder/id6836756677)
- [Android (Google Play)](https://play.google.com/store/apps/details?id=online.clipy.android)
- [Web app](https://clipy.online/)

The desktop app and Clipy Local can be installed side by side.
## Build it

You need Rust 1.88 or newer, Node.js 20.19 or newer and pnpm. On macOS, Xcode or
the Command Line Tools (macOS 12.3 or newer to run the app; with Command Line
Tools only, `scripts/tauri-local.mjs` and `scripts/test-rust.sh` automatically
use `scripts/xcodebuild-cidre-shims.sh`). On Windows, use Visual Studio Build
Tools 2022 with the **Desktop development with C++** workload and a Windows 10
or 11 SDK. You also need LLVM 18 and FFmpeg 7 shared libraries; the
reproducible setup is below. Linux compiles but does not record yet (see
[Linux](#linux)).

```bash
cd desktop
pnpm install --frozen-lockfile
pnpm setup:native-deps  # once: macOS downloads the FFmpeg framework, Linux links the system FFmpeg
pnpm tauri:dev        # run it
pnpm tauri:build      # build the app bundle or installer
```

On macOS, `pnpm tauri:build` writes `Clipy Local.app` and the `.dmg` installer
under `src-tauri/target/release/bundle/`. Open the `.dmg` and drag Clipy Local
to Applications to use it day to day. `pnpm tauri:dev` runs the app outside a
bundle, so macOS asks for Screen Recording and microphone access on behalf of
your terminal instead of Clipy Local.

The first `pnpm tauri:dev` or `pnpm tauri:build` generates the app icons from
`src-tauri/app-icon.svg`; `pnpm tauri:icon` does it on its own.

The local edition is the default: `cargo build` and `pnpm tauri:build` need no
feature flags, and `src-tauri/tauri.conf.json` is the local edition's config
(app name Clipy Local, identifier `online.clipy.local`, `clipy-local://`
links, no updater). The `cloud` feature in `Cargo.toml` is the official
Clipy app; its sources are not in this repository and building with it stops
with an error that says so.

### FFmpeg

The recorder encodes through FFmpeg 7.

- macOS: `pnpm tauri:build` runs `pnpm setup:native-deps`, which downloads a
  prebuilt FFmpeg framework into `src-tauri/target/native-deps/`. Run it once
  yourself before the first `pnpm tauri:dev`. Without it, Homebrew's
  `ffmpeg@7` works for compiling (`src-tauri/.cargo/config.toml`).
- Windows: the Rust FFmpeg bindings also need libclang. The current dependency
  stack is verified with LLVM 18.1.8; do not use winget's unversioned latest
  LLVM (LLVM 23 produces invalid opaque FFmpeg structs with bindgen 0.70).
  In PowerShell, install the pinned LLVM and FFmpeg shared builds and set
  `FFMPEG_DIR` for this shell and future shells:

  ```powershell
  winget install --exact --id LLVM.LLVM --version 18.1.8
  winget install --exact --id Gyan.FFmpeg.Shared --version 7.1.1

  $avcodec = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" `
    -Recurse -File -Filter avcodec.lib |
    Where-Object FullName -Like '*Gyan.FFmpeg.Shared*' |
    Select-Object -First 1
  if (-not $avcodec) { throw 'The FFmpeg shared development files were not found' }

  $env:FFMPEG_DIR = Split-Path -Parent (Split-Path -Parent $avcodec.FullName)
  [Environment]::SetEnvironmentVariable('FFMPEG_DIR', $env:FFMPEG_DIR, 'User')
  ```

  `FFMPEG_DIR` must be the folder containing `bin`, `include` and `lib`, not
  the `bin` folder itself. The pinned Gyan build includes libx264 for H.264
  recording. The build wrapper adds its `bin` folder to the dev app's `PATH`
  and copies the DLLs beside the installed app. If bindgen still reports that
  it cannot find `libclang.dll`, open a new terminal or set
  `LIBCLANG_PATH=C:\Program Files\LLVM\bin`.
- Linux: the distribution's FFmpeg development files (FFmpeg 6.1 on Ubuntu
  24.04 is enough to compile). `pnpm setup:native-deps` links them into
  `src-tauri/target/native-deps/`.

### Linux

Clipy Local compiles on Linux, and CI checks it on Ubuntu 24.04, but it does
not record there yet: starting a recording says so. On Ubuntu 24.04, install
Tauri's prerequisites, ALSA and FFmpeg's development files:

```bash
sudo apt-get install libwebkit2gtk-4.1-dev libxdo-dev libssl-dev \
  libayatana-appindicator3-dev librsvg2-dev libasound2-dev \
  libavcodec-dev libavdevice-dev libavfilter-dev libavformat-dev \
  libavutil-dev libswresample-dev libswscale-dev
pnpm setup:native-deps
(cd src-tauri && cargo check --locked)
```

You also need a C toolchain, `pkg-config` and `clang` (for bindgen), which
`build-essential`, `pkg-config` and `clang` provide.

### macOS permissions

A self-built app is signed ad hoc. macOS ties the Screen Recording and
Accessibility permissions to the signature, so after each rebuild you may
need to switch Clipy Local off and on again in System Settings, Privacy &
Security.

### Windows installation and permissions

`pnpm tauri:build` writes an NSIS installer under
`src-tauri/target/release/bundle/nsis/`. The self-built installer is unsigned,
so SmartScreen may show **Windows protected your PC**. For an artifact you
built from this checkout, choose **More info**, verify the app and publisher
details, then choose **Run anyway**. Do not bypass this warning for an
installer you did not build or otherwise trust.

Allow desktop apps to use the microphone under **Settings > Privacy &
security > Microphone**. Enable camera access there as well if you want to
record a webcam.

### Smoke-test the app

Install and launch the result, choose a display and microphone, and record at
least 30 seconds while speaking. Stop the take and wait for local processing
to finish. Open the take from Clipy Local's home screen; **Show in Explorer**
reveals its `recording.arec`. Open that AREC in Clipy Local and confirm the
video plays and the spoken audio is present.

## Test it

What runs where, as `.github/workflows/ci.yml` runs it. Run everything from
`desktop/` after the build setup above for your OS.

**Every OS** (no native dependencies):

```bash
pnpm exec tsc --noEmit
pnpm test
node --test scripts/*.test.mjs   # tests that need macOS skip themselves elsewhere
```

**The four standalone crates**, exactly as CI runs them on macOS and
Windows. They are pure Rust; `clipy-local-stt` is tested without its default
features, which build the sherpa-onnx engine:

```bash
(cd src-tauri/crates/clipy-local-edition && cargo test --locked)
(cd src-tauri/crates/clipy-local-meetings && cargo test --locked)
(cd src-tauri/crates/clipy-local-moments && cargo test --locked)
(cd src-tauri/crates/clipy-local-stt && cargo test --locked --no-default-features)
```

**macOS only.** `scripts/test-rust.sh` finds (and if needed downloads) the
FFmpeg framework and runs the app's Rust tests; the AREC check uses the
staged desktop build:

```bash
bash scripts/test-rust.sh --locked --lib
node --test scripts/arec-validator.test.mjs
```

**Windows.** In PowerShell, with `FFMPEG_DIR` set as in the build steps.
Build the window, stage the FFmpeg DLLs, the segmentation runtime and
sherpa-onnx, then run the app's Rust tests with the staged DLLs on `PATH`:

```powershell
pnpm run build
node scripts/stage-ffmpeg-dlls.mjs
node scripts/stage-segmentation-assets.mjs
$line = node scripts/stage-sherpa-onnx.mjs | Where-Object { $_ -like 'SHERPA_ONNX_ARCHIVE_DIR=*' }
$env:SHERPA_ONNX_ARCHIVE_DIR = $line.Split('=', 2)[1]
cd src-tauri
$env:PATH = "$PWD\ffmpeg-bin;$PWD\sherpa-bin;$env:PATH"
cargo test --locked --lib --bins
```

Use PowerShell for `stage-sherpa-onnx.mjs`: in Git Bash the first `tar` on
`PATH` is GNU tar, which cannot unpack the archive from a `C:\` path.
`scripts/test-rust.sh` is for macOS and stops with a pointer here elsewhere.

**Linux.** Clipy Local does not record on Linux, so CI only compiles it and
checks the one Linux capture response, after the Linux setup above:

```bash
(cd src-tauri && cargo check --locked)
(cd src-tauri && cargo test --locked --lib commands::linux_capture_reports_unsupported_in_the_picker_and_preflight -- --exact)
```

For the three crates CI also runs `cargo fmt --check` and
`cargo clippy --locked --all-targets -- -D warnings` on Linux.

## Drive it from an agent

On macOS, the official Clipy CLI records through Clipy Local with `--local`,
so an agent can start a take, act, and read the result. Keep Clipy Local
running, then:

```bash
clipy record --local --source mac-screen --for 60
clipy session start --local --source mac-screen    # then clipy mark "...", then:
clipy session stop --local
```

Each prints the path of the take's `recording.arec` last. `clipy sources
--local --source mac-screen` lists the windows and displays it can record, for
`--window` and `--display`. The CLI talks to Clipy Local over a Unix socket in
its app data folder that only your user can open; nothing goes over the
network. The first take an agent starts asks for your consent in the app.

## Where recordings are stored

By default, Clipy Local stores each take in its app data folder (`local-recordings` inside `app_data_dir()`). You can choose another folder—such as an external drive—in **Settings → Preferences → Recordings folder**, or click **Restore default** at any time.

- **Follows the chosen folder:** each take's `<id>` directory containing `recording.mp4` (including the growing fragmented MP4 while recording), `recording.arec` (and `.tmp` writes), `frames/`, intermediate `audio/` chunks, capture sidecars (`recording.cursor.json`, `recording.input-events.json`, `recording.record-info.json`), `status.json`, `capture.json`, `metadata.json`, `transcript.json`, `moments.json`, `frames.json`, `frame-gaps.json`, `disclosure.json`, `meeting.json`, `meeting-notes.md`, `processing-diagnostic.json`, and per-take markers (`keep`, `unkept-at`, `agent-marks.json`, `agent-details.json`, `agent-take`, `talk-take`, `cancelled`).
- **Stays in app data:** `settings.json`, `local-retention-days`, `local-recordings-folder.json`, `ui-locale`, `local-keys.json`, downloaded speech models, clipboard/dictation history, and agent bridge files (socket/pipe discovery, token, consent, and active mark journal).
- **Existing takes & safety:** changing the folder never moves or deletes existing recordings; the Local library shows takes from both the default location and previously used custom folders, and retention sweeps also move expired (unkept) takes in previously used folders to the Trash/Recycle Bin when those folders are available. Broad locations (such as your home folder, a drive root, or Clipy's app-data directory and its parent) are refused, and webview asset access is scoped to verified individual take folders rather than the entire custom root. Before starting a take, Clipy checks that the active folder exists, is writable, and has at least 5 GB free. If a custom folder is missing, disconnected, read-only, or full, Clipy refuses to start with a clear error and a way to pick another folder or restore the default—never falling back silently. On macOS, access across launches is retained via a security-scoped bookmark rather than broad disk access.

## What stays on your machine

Everything, unless you choose otherwise in Settings:

| Choice | What leaves your machine |
|---|---|
| No model provider, on-device transcription | Nothing. |
| A model provider for spoken moments (OpenRouter, OpenAI, Gemini, Groq or a custom URL) | The transcript text, the labels of what you clicked and a bounded sample of pointer and key events go to that provider. Video and screenshots do not. With OpenRouter, requests also name the app (`HTTP-Referer: https://clipy.online`, `X-Title: Clipy`). |
| Ollama or LM Studio | Nothing: the model runs on your machine. |
| A transcription key (OpenRouter, OpenAI, Groq, Deepgram, AssemblyAI, ElevenLabs or Gemini) | The audio goes to that provider. With OpenRouter it goes to openrouter.ai, which passes it to the transcription model you name (Whisper large v3 turbo unless you pick another). |

macOS transcribes with Apple's on-device speech recognition unless you choose
a provider with your own key in Settings, Preferences, AI and transcription;
on macOS 26 and later, macOS may download Apple's speech model for your
language the first time (no audio is sent). On Windows Clipy Local downloads its speech model by
itself, once, a few seconds after it first starts: "English, fast" (about
104 MB, from GitHub) on a PC set to English, "All languages" (about 161 MB,
from Hugging Face) on a PC set to another language. The download fetches the
model files only; no audio or recording is sent. A take that ends before the
download finishes waits for it, so the first recording has a transcript too.
Cancel the download or remove the model in Settings and it stops downloading
by itself. Instead of a model you can choose a provider with your own key,
OpenRouter included, in Settings, Preferences, AI and transcription. Clipy Local
has no telemetry.

## Contributing

Build and test steps, the pull request checklist and how issues are labelled
are in [CONTRIBUTING.md](../CONTRIBUTING.md) at the root of this repository.

## Licence

Apache-2.0, like the rest of this repository.
