# Clipy Local, the desktop app

A menu-bar app for macOS and a system-tray app for Windows and Linux that
records your screen, camera and voice and turns each take into an AREC file on your own
machine: the video, the transcript, the moments that matter and a screenshot
of each, ready for an AI agent to read. No account, nothing uploaded.

The app is called **Clipy Local** (`Clipy Local.app` on macOS, "Clipy Local"
in the Windows Start menu and the Linux app grid, `clipy-local` on a Linux
command line, in the menu bar or tray, and in System Settings when macOS asks
for permissions). You build it yourself from this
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
or 11 SDK, on x64, plus LLVM 18.1.8:

```powershell
winget install --exact --id LLVM.LLVM --version 18.1.8
```

On Linux, install the packages in [Linux](#linux) first. Then, on every OS:

```bash
git clone https://github.com/clipy-recorder/clipy
cd clipy/desktop
pnpm install --frozen-lockfile
pnpm tauri:dev        # run it
pnpm tauri:build      # build the app bundle, installer or Linux packages
```

Both commands set FFmpeg up first (see [FFmpeg](#ffmpeg)). The first build
compiles every dependency, so it takes a while and several GB of disk: a Linux
debug build is about 6 GB in `src-tauri/target/`.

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

The recorder encodes through FFmpeg 7. `pnpm tauri:dev` and `pnpm tauri:build`
run `pnpm setup:native-deps`, which puts it in `src-tauri/target/native-deps/`;
run that yourself before calling `cargo` directly. Downloads are pinned and
checked against a SHA-256, and happen once.

- macOS: downloads a prebuilt FFmpeg framework. Without it, Homebrew's
  `ffmpeg@7` works for compiling (`src-tauri/.cargo/config.toml`).
- Windows (x64): downloads gyan.dev's FFmpeg 7.1 shared build (about 70 MB),
  which includes libx264 for H.264 recording. The build wrapper adds its `bin`
  folder to the dev app's `PATH` and copies the DLLs beside the installed app.
  To use your own FFmpeg 7 shared build instead, set `FFMPEG_DIR` to the
  folder containing `bin`, `include` and `lib`, not the `bin` folder itself.

  The Rust FFmpeg bindings also need libclang, which LLVM installs. The
  current dependency stack is verified with LLVM 18.1.8; do not use winget's
  unversioned latest LLVM (LLVM 23 produces invalid opaque FFmpeg structs with
  bindgen 0.70). If bindgen reports that it cannot find `libclang.dll`, open a
  new terminal or set `LIBCLANG_PATH=C:\Program Files\LLVM\bin`.
- Linux: links the distribution's FFmpeg development files (FFmpeg 6.1 on
  Ubuntu 24.04 is enough to compile), or uses `FFMPEG_DIR` when it is set.

### Linux

Clipy Local runs on Linux as a tray app. On an X11 session it records the
whole screen, one window or a region, the microphone and system audio
(PipeWire or PulseAudio), and a V4L2 camera, transcribes on your computer,
and answers the agent bridge (`clipy ... --local`). Wayland: in progress.
CI builds and tests it on Ubuntu 24.04.

**X11 and Wayland.** Clipy Local reads the screen, the pointer and clicks
through X11. Choose an "Xorg" or "X11" session at the login screen
(`echo $XDG_SESSION_TYPE` prints `x11`). Under a Wayland session, recording
through the desktop's own "share your screen" dialog is in progress; until it
lands, log in with X11 to record. Setup in the app tells you which session
you are in.

There are no permissions to grant, unlike macOS: any X11 app can read the
screen, and the microphone and camera are ordinary devices. Your user needs
to be able to open `/dev/video*` for the camera (the `video` group on most
distributions).

**Ubuntu 24.04 and Debian 13.** Tauri's prerequisites, ALSA, PipeWire, X11,
FFmpeg's development files, and the GStreamer plugins the AppImage carries
(linuxdeploy needs `patchelf` to bundle them):

```bash
sudo apt-get install build-essential pkg-config clang libclang-dev file \
  libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev \
  libasound2-dev libpipewire-0.3-dev libspa-0.2-dev \
  libx11-dev libxcb1-dev libxi-dev libxtst-dev libxrandr-dev libxfixes-dev \
  libavcodec-dev libavdevice-dev libavfilter-dev libavformat-dev \
  libavutil-dev libswresample-dev libswscale-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav patchelf
```

**Fedora 40 and later.** FFmpeg comes from `ffmpeg-free` (or RPM Fusion's
`ffmpeg-devel`):

```bash
sudo dnf install gcc gcc-c++ pkgconf-pkg-config clang clang-devel file \
  webkit2gtk4.1-devel libxdo-devel openssl-devel libayatana-appindicator-gtk3-devel librsvg2-devel \
  alsa-lib-devel pipewire-devel \
  libX11-devel libxcb-devel libXi-devel libXtst-devel libXrandr-devel libXfixes-devel \
  ffmpeg-free-devel \
  gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugin-libav patchelf
```

**Build and run.** Then, from `desktop/`:

```bash
pnpm install --frozen-lockfile
pnpm tauri:dev           # run it
pnpm tauri:build         # the .deb, AppImage and .rpm
```

`pnpm tauri:build` downloads and checks the sherpa-onnx archive for
on-device transcription itself, and writes three packages under
`src-tauri/target/release/bundle/`:

- `deb/Clipy Local_<version>_amd64.deb`: `sudo apt-get install ./Clipy\ Local_*.deb`.
  It depends on the distribution's FFmpeg libraries, so build it on the
  release you install it on (the packages CI builds are for Ubuntu 24.04).
  It recommends `gstreamer1.0-libav`: WebKitGTK plays the recordings in the
  library and viewer through GStreamer, which needs it for H.264 and AAC.
- `rpm/Clipy Local-<version>-1.x86_64.rpm`: `sudo dnf install ./Clipy\ Local-*.rpm`.
  It requires the FFmpeg libraries it was built against by soname; build it
  on Fedora for Fedora.
- `appimage/Clipy Local_<version>_amd64.AppImage`: carries its own FFmpeg
  and GTK libraries, and the GStreamer plugins installed where it is built
  (the GStreamer packages above), which play the recordings. `chmod +x` it
  and run it; without FUSE, add `--appimage-extract-and-run`. Building the AppImage without FUSE needs
  `APPIMAGE_EXTRACT_AND_RUN=1`.

Each installs a `Clipy Local` entry in the app grid, the icons, the
`clipy-local://` link handler and the `.arec` file type, so double-clicking a
recording opens it in Clipy Local. Start it from the app grid or with
`clipy-local`. On GNOME the tray icon needs the AppIndicator extension
(installed by default on Ubuntu); the first item in its menu opens Clipy
Local's window, which is what a click on the icon does elsewhere.

On Linux Clipy Local does not download a speech model by itself yet: choose
one in Settings, Preferences, AI and transcription, or a provider with your
own key.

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
(**Show in Finder** on macOS, **Show in folder** on Linux) reveals its
`recording.arec`. Open that AREC in Clipy Local and confirm the
video plays and the spoken audio is present.

On macOS and Linux, `scripts/agent-bridge-smoke.py` then makes a take the way
an agent does, through the running app's agent bridge (allow the consent
dialog the first time), and checks the MP4 and the AREC it returns.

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

**Windows.** In PowerShell. Build the window, set FFmpeg up, stage the FFmpeg DLLs, the segmentation runtime and
sherpa-onnx, then run the app's Rust tests with the staged DLLs and the
FFmpeg build's `bin` folder on `PATH` (the encoder smoke test checks its
output with `ffprobe`):

```powershell
pnpm run build
pnpm setup:native-deps
$ffmpeg = if ($env:FFMPEG_DIR) { $env:FFMPEG_DIR } else { "$PWD\src-tauri\target\native-deps" }
node scripts/stage-ffmpeg-dlls.mjs
node scripts/stage-segmentation-assets.mjs
$line = node scripts/stage-sherpa-onnx.mjs | Where-Object { $_ -like 'SHERPA_ONNX_ARCHIVE_DIR=*' }
$env:SHERPA_ONNX_ARCHIVE_DIR = $line.Split('=', 2)[1]
cd src-tauri
$env:PATH = "$PWD\ffmpeg-bin;$PWD\sherpa-bin;$ffmpeg\bin;$env:PATH"
cargo test --locked --lib --bins
```

Stop `pnpm tauri:dev` first. The running app has the sherpa-onnx DLLs in
`target\debug` open, so the build cannot replace them ("being used by another
process"). To keep the app running, set `$env:CARGO_TARGET_DIR` to a folder
outside `desktop\` before staging; the tests then build there.

Use PowerShell for `stage-sherpa-onnx.mjs`: in Git Bash the first `tar` on
`PATH` is GNU tar, which cannot unpack the archive from a `C:\` path.
`scripts/test-rust.sh` is for macOS and stops with a pointer here elsewhere.

**Linux.** After the Linux setup above, stage the sherpa-onnx archive and
run the app's Rust tests. The X11 tests need a display: `CLIPY_X11_TEST_DISPLAY`
names one to use (they skip without it), here a virtual one:

```bash
pnpm run build
pnpm setup:native-deps
eval "$(node scripts/stage-sherpa-onnx.mjs --linux | grep '^SHERPA_ONNX_ARCHIVE_DIR=' | sed 's/^/export /')"
Xvfb :99 -screen 0 1920x1080x24 +extension RANDR -nolisten tcp &
export DISPLAY=:99 CLIPY_X11_TEST_DISPLAY=:99
(cd src-tauri && cargo test --locked --lib)
node --test scripts/arec-validator.test.mjs
(cd src-tauri/crates/clipy-local-stt && cargo test --locked)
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

## What stays on your machine

Your recordings, unless you choose otherwise in Settings:

| Choice | What leaves your machine |
|---|---|
| No model provider, on-device transcription | Nothing from your recordings. |
| Opening Clipy Local | One request to clipy.online for the offer card on the home screen, in the app's language. It carries no recording, account, cookie or device ID; like any web request, it shows your IP address. |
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
