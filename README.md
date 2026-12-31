<p align="center">
	<img width="150" height="150" src=".github/assets/clipy-logo.png" alt="Clipy logo">
</p>

<h1 align="center">Clipy</h1>

<p align="center">
	The open-source, AI-native screen recorder. Let any AI agent, from ChatGPT and Claude to Claude Code, Codex and Cursor, watch any video and see your screen.
</p>

<p align="center">
	<a href="#set-up-everything-with-one-command">Quick start</a>
	 |
	<a href="https://clipy.online/docs/clipy-local">Clipy Local docs</a>
	 |
	<a href="https://arecformat.org/spec">AREC format</a>
	 |
	<a href="https://github.com/clipy-recorder/clipy/discussions">Discussions</a>
	 |
	<a href="CONTRIBUTING.md">Contribute</a>
	 |
	<a href="https://clipy.online">Website</a>
</p>

## Set up everything with one command

```bash
npx -y @clipy/cli@latest setup
```

Then show your AI agent how it's done: record your screen, talk it through,
press Enter, and Claude Code opens with the recording and gets to work. No
account needed.

> **Show and tell.** Rename one invoice while you say *"this is how I name
> these, do the rest of the folder the same way."* Claude reads what you said,
> what you clicked and a screenshot of each step, then does the rest.

It says what it will install, waits for your Enter, and sets up the Clipy app,
the `clipy` command, ffmpeg, on-device speech, and the agents it finds on your
computer: `/record`, `/watch` and a Record button in Claude Code, and the Clipy
skill in Codex, Cursor, Windsurf and OpenCode. Run it again any time, and take
it all out with `npx -y @clipy/cli@latest setup --undo`.
[What it does on each system](#what-setup-does).

Want less than everything?

| Command | What it installs | Account |
| --- | --- | --- |
| `npx -y @clipy/cli@latest setup` | Everything above, the Clipy app included | Not needed |
| `npx -y @clipy/cli@latest setup --no-app` | Everything but the app | Not needed |
| `npx -y @clipy/cli@latest setup claude` | Claude Code's connection to your Clipy account: plugins, skill and MCP server. Also `codex`, `cursor`, `windsurf`, `opencode` | Signs you in |
| `npm i -g @clipy/cli` | The `clipy` command only | Not needed to [record locally](#record-locally) |

<p align="center">
	<a href="https://www.npmjs.com/package/@clipy/cli"><img src="https://img.shields.io/npm/v/@clipy/cli?label=%40clipy%2Fcli" alt="npm"></a>
	<a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="License: Apache-2.0"></a>
	<a href="https://github.com/clipy-recorder/clipy/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22"><img src="https://img.shields.io/github/issues/clipy-recorder/clipy/good%20first%20issue?label=good%20first%20issues&color=7057ff" alt="Good first issues"></a>
	<a href="https://github.com/clipy-recorder/clipy/discussions"><img src="https://img.shields.io/github/discussions/clipy-recorder/clipy?label=discussions" alt="Discussions"></a>
</p>

<p align="center">
    <a href="https://x.com/clipyhq">X</a>
    |
    <a href="https://www.linkedin.com/company/clipyonline/">LinkedIn</a>
    |
    <a href="https://www.producthunt.com/products/clipy-2">Product Hunt</a>
    |
    <a href="https://www.facebook.com/people/Clipy/61571411081419/">Facebook</a>
    |
    <a href="https://apps.apple.com/app/clipy-screen-recorder/id6836756677">iPhone & iPad</a>
    |
    <a href="https://play.google.com/store/apps/details?id=online.clipy.android">Android</a>
</p>

<p align="center">
	<a href="https://chromewebstore.google.com/detail/clipy-screen-recorder-for/kpoeghpnpjdaglohmnemgkljahinendl"><img src=".github/assets/add-to-chrome.svg" width="400" alt="Add Clipy to Chrome, free to start"></a>
</p>

<p align="center">
	<b>Highly recommended: start with the Chrome extension.</b><br>
	It is the quickest way to get a feel for Clipy. Record a bug, share the link, and see how your team and your AI agent act on it. Free to start.
</p>

## Start here

| You want to | You need | Go to |
| --- | --- | --- |
| Get all of it at once | Node.js 18.17 or newer | [Set up everything](#set-up-everything-with-one-command) |
| Let your AI agent watch a video or your screen | Claude Code, Codex, Cursor or any agent that reads files | [Give your AI agent eyes](#give-your-ai-agent-eyes-in-30-seconds) |
| Record on your own machine from the command line | Node.js 18.17 or newer and ffmpeg | [Record locally](#record-locally) |
| Build the desktop app | Rust, Node.js 20.19 or newer and pnpm | [Build the desktop app](#build-the-desktop-app) |
| Replace Loom for yourself or your team | A browser | [Switch from Loom](#switch-from-loom) |

Prefer a ready-made app? [Get Clipy](#get-clipy) for macOS, Windows, Chrome,
iPhone or Android. Hosted Clipy adds share links, search across your recordings
and a team library: 7-day free trial, no card needed.

## Table of contents

- [Set up everything with one command](#set-up-everything-with-one-command)
- [Start here](#start-here)
- [What setup does](#what-setup-does)
- [Give your AI agent eyes in 30 seconds](#give-your-ai-agent-eyes-in-30-seconds)
- [How it works](#how-it-works)
- [What Clipy is](#what-clipy-is)
- [Watch: Clipy open source in 90 seconds](#watch-clipy-open-source-in-90-seconds)
- [Why Clipy](#why-clipy)
- [Switch from Loom](#switch-from-loom)
- [Screenshots](#screenshots)
- [Get Clipy](#get-clipy)
- [Record with the Clipy app](#record-with-the-clipy-app)
- [Try Clipy and help shape it](#try-clipy-and-help-shape-it)
- [Self-hosting](#self-hosting)
  - [Record locally](#record-locally)
  - [Troubleshooting](#troubleshooting)
  - [Deployment options](#deployment-options)
  - [Build the desktop app](#build-the-desktop-app)
- [Drive it from an agent](#drive-it-from-an-agent)
- [Try the moment planner](#try-the-moment-planner)
- [What is in this repository](#what-is-in-this-repository)
- [Where your data goes](#where-your-data-goes)
- [FAQ](#faq)
- [Contribute](#contribute)
- [License](#license)

## What setup does

`npx -y @clipy/cli@latest setup` needs Node.js 18.17 or newer. It lists every
step before it starts, leaves alone what you already have, and carries on when
one step can't be done on your computer.

| | macOS 13 or newer | Windows 10 or newer | Linux |
| --- | --- | --- | --- |
| Clipy app | In Applications | For your user, no administrator needed | The AppImage, on an x86_64 desktop |
| `clipy` command | With npm | With npm | With npm |
| ffmpeg, if missing | With Homebrew, if you have it | With winget, which asks you to accept its terms | With apt, dnf or pacman, which asks for your password |
| On-device speech | About 139 MB | About 139 MB | About 139 MB |
| Your coding agents | Plugins or skill | Plugins or skill | Plugins or skill |
| First recording | Through the Clipy app | Through the Clipy app | With the CLI, on X11 |

- **The app** is the released build. Setup checks Clipy's signature on the
  download before it runs any of it, and on a Mac Apple's signature too. Setup
  shows its version and size first, and `--no-app` leaves it out.
- **Your clicks:** the app opens its own short setup. Sign in, or choose
  **Use without an account** to keep every recording on your computer. Signed
  in, the audio goes to Clipy for a faster, more accurate transcript;
  [`--on-device` turns that off](#keep-recordings-on-your-computer). macOS
  then asks you to allow Screen Recording, Accessibility and Microphone.
- **An agent can run it for you:** ask Claude Code, Codex or Cursor to run
  `npx -y @clipy/cli@latest setup --dry-run`, which only lists what it would
  install, and then the same with `--yes`. Afterwards type `/record` in Claude
  Code to show it something.
- **What you already have stays:** plugins you or your organization installed
  are not installed twice, and a Clipy skill you already have is kept.
- **Undo:** `npx -y @clipy/cli@latest setup --undo` removes what setup
  installed and nothing that was there before, and puts back a skill it kept.
  Your recordings stay.
- **Share links and your library:** `npx -y @clipy/cli@latest setup claude`
  signs you in and connects Claude Code to your Clipy account.

Prefer to do it step by step? Every part is below.

## Give your AI agent eyes in 30 seconds

In Claude Code:

```text
/plugin marketplace add clipy-recorder/clipy
/plugin install watch@clipy
```

Then hand it any video and ask:

```text
/watch https://www.youtube.com/watch?v=<id> what are the setup steps?
/watch https://www.loom.com/share/<id> list every bug the speaker points out
/watch https://x.com/<user>/status/<id> what does this demo show?
/watch ./demo.mov summarize this
```

No account and no login. YouTube captions and Loom transcripts are fetched on
your machine, an X post's video is downloaded and transcribed on your machine,
and a video file is transcribed on your machine. Claude answers
with the timestamps behind each claim, so you can check them in seconds.
Details in [plugins/watch](plugins/watch/README.md).

### Show Claude your screen

```text
/plugin install clipy-record@clipy   # a Record with Clipy button above the prompt
/plugin install record@clipy         # the /record command
```

Press **Record with Clipy**, show Claude the bug, the design or the flow while
you talk it through, then press **Stop and send**. Claude gets what you said,
what you clicked and a screenshot of each moment that matters, and gets to
work. No prompt to write, no screenshots to paste.

The button records through **Clipy Local**, the desktop app in this
repository ([build it](#build-the-desktop-app), no account needed), or
through the [Clipy app](https://clipy.online/download) for Mac and Windows,
which [one command](#set-up-everything-with-one-command) installs with the rest.
Details in [plugins/clipy-record](plugins/clipy-record/README.md) and
[plugins/record](plugins/record/README.md).

<a href="https://clipy.online/video/jq4rktjwisp4"><img src=".github/assets/claude-setup-video.jpg" alt="Play the 90-second film: set up Clipy for Claude Code, then show Claude your screen with /record or the Record with Clipy button"></a>

### Let your agent show you what it did

```text
/plugin install agent-recorder@clipy   # Linux, made for t3os
```

An agent that works on its own screen records it and hands you a short video:
the waiting cut out, a caption for each step. No account, and nothing leaves
that computer. It works with Codex too, and is made for
[t3os](https://github.com/pingdotgg/t3os), where each agent has a private
screen. Set-up in [plugins/agent-recorder](plugins/agent-recorder/README.md).

### Codex, Cursor and any other agent

```bash
npm i -g @clipy/cli
clipy agents install codex        # or: cursor, claude
clipy context import "https://www.youtube.com/watch?v=<id>"
```

The last line writes a folder with `recording.arec`. Hand that file to any
agent that reads files, or attach it in ChatGPT, Claude or Gemini along with
its referenced screenshots and video. Gemini CLI users can install the same
`/watch` command directly: [plugins/gemini-watch](plugins/gemini-watch/README.md).

### One-command setup repos

Each of these small repos wraps one of the setups above in a single install
command:

- [claude-code-screen-recorder](https://github.com/clipy-recorder/claude-code-screen-recorder)
  sets up the Record with Clipy button, `/record` and `/watch` in Claude Code.
- [claude-watch-video](https://github.com/clipy-recorder/claude-watch-video)
  installs `/watch` in Claude Code, Codex, Cursor, Windsurf or OpenCode, with
  no account.
- [codex-screen-recorder](https://github.com/clipy-recorder/codex-screen-recorder)
  sets up Clipy for Codex, or only the Clipy skill with `--skill-only`.
- [video-to-markdown](https://github.com/clipy-recorder/video-to-markdown)
  turns a YouTube video, a Loom link or a video file into a Markdown file with
  the transcript, key moments and screenshots.
- [clipy-mcp](https://github.com/clipy-recorder/clipy-mcp)
  is the screen recording MCP server, for any MCP client.

## How it works

```text
 video file, YouTube, Loom or X link, or your screen
        |
        v
 transcript      on your machine: Apple speech on macOS, Parakeet or Whisper
        |        elsewhere, or YouTube and Loom captions
        v
 key moments     rules on your machine: highlights, drawings, clicks, pointer
        |        rests; add a model (Ollama, LM Studio or your own key) for
        |        spoken cues like "this button" or "it breaks here"
        v
 frames          one screenshot per moment, extracted with ffmpeg
        |
        v
 recording.arec  plain Markdown your agent reads: transcript, moments,
                 screenshots and timestamps
```

[AREC](https://arecformat.org/spec) is an open format, version 1.4, with a
public-domain (CC0) spec and an MIT validator, so any tool can write it and
any agent can read it.

See the [annotated AREC walkthrough](docs/arec-walkthrough.md) for a
section-by-section tour of a
[sample `recording.arec`](docs/examples/sample/recording.arec). For a local
prototype that combines completed recordings into one labeled AREC, see
[Joining recordings](docs/joining-recordings.md).

## What Clipy is

<img src=".github/assets/bug-recording.png" alt="Clipy recording a checkout bug in Chrome, with the camera bubble and drawing tools">

Clipy is the AI-native screen recorder. Record your screen, camera and voice,
and Clipy turns the take into something both people and AI agents can use: a
share link anyone can watch with no signup, plus the transcript, summary, key
moments and a screenshot of each moment, ready for Claude, ChatGPT, Codex,
Cursor or any other agent to read.

Use Clipy for bug reports, product reviews, sales demos, support and
onboarding walkthroughs, design feedback, async standups and any moment where
showing is faster than writing it down.

## Watch: Clipy open source in 90 seconds

<a href="https://clipy.online/video/f8lshuommnk5"><img src=".github/assets/oss-guide-video.jpg" alt="Play the 90-second guide to open-source Clipy: install the CLI, record locally, AREC, hand it to your AI agent, /watch any video"></a>

Install the CLI, record on your own machine, turn every take into an AREC,
hand it to Claude Code, Codex or Cursor, and let any AI agent watch a YouTube
link, a Loom link, an X post or a video file.
[Watch it on Clipy](https://clipy.online/video/f8lshuommnk5), or give your
agent the [agent-readable version](https://clipy.online/video/f8lshuommnk5.arec).

## Why Clipy

- **Show, don't type.** Record a tab, a window or the whole screen, talk it
  through, and draw on the page while you do.
- **Your agent watches too.** Every recording becomes an
  [AREC](https://arecformat.org/spec), an open plain-text format with the
  transcript, clicks, key moments and screenshots. Paste the link or the file
  path into Claude Code, Codex or Cursor and it knows what you showed it.
- **Share in seconds.** Clipy uploads while you record, so the link is ready
  when you stop. Viewers watch without an account.
- **Runs on your machine.** The desktop app and the CLI in this repository
  build the AREC locally, with on-device transcription. Pick a model running
  on your own computer and nothing leaves it.
- **Everywhere you record.** macOS, Windows, Linux (the desktop app on X11,
  and the CLI), Chrome, iPhone and Android.
- **Bring any video.** Hand your agent a YouTube link, a Loom link, an X post
  or a video file and it gets the same agent-readable context.

## Switch from Loom

Clipy replaces Loom for one person or a whole team. Record in the
[hosted app](https://clipy.online) and every take has a share link the moment
you stop, with nothing to set up.

| What you do in Loom | In Clipy |
| --- | --- |
| Record your screen, camera and voice | On macOS, Windows, Linux, Chrome, iPhone, Android and the web |
| Send a link | Copied when you stop. Viewers watch with no signup |
| Comment and react | On the video, at the timestamp |
| Keep a link private | A password or an expiry date on any link |
| See who watched | Viewer analytics for every recording |
| Find an old recording | Search every transcript and open the video at the moment it was said |
| Share a team library | Workspaces, with SAML SSO and SCIM on Enterprise |
| Send it to your tools | Jira, Linear, Confluence, Slack and GitHub |
| Hand it to an AI agent | Every recording is also an [AREC](https://arecformat.org/spec), so Claude, ChatGPT, Codex and Cursor read what you showed |

**Bring your Loom library with you.**
[Migrate from Loom](https://clipy.online/migrate-from-loom) takes a list of
your Loom links and copies each video into your Clipy library, with its own
watch page, transcript, summary and share link. The copies live on Clipy, so
they keep playing after you close your Loom workspace. Moving a whole library
in one run is part of Pro.

Clipy is free to start: a 7-day free trial, no card needed. Pro is $9 a
month, or $72 a year.

Want everything on your own machine instead? The recorder in this repository
is open source: [record locally](#record-locally) or
[build the desktop app](#build-the-desktop-app).

## Screenshots

| Hand off to your AI agent | Share the link instantly |
| --- | --- |
| <img src=".github/assets/agent-handoff.png" alt="A Clipy recording with the hand off to your AI agent panel"> | <img src=".github/assets/share-link.png" alt="The Clipy extension with the share link copied after stopping"> |
| **Draw on the page while you talk** | **Start from any tab in one click** |
| <img src=".github/assets/draw-on-page.png" alt="Drawing on a web page during a Clipy recording"> | <img src=".github/assets/start-recording.png" alt="Starting a Clipy recording from the current tab with camera and mic"> |

## Get Clipy

| App | Get it |
| --- | --- |
| Desktop app for macOS and Windows | [Download Clipy](https://clipy.online/download), or build it from this repository (below) |
| Clipy Local for Linux (deb, AppImage, rpm) | Build it from this repository ([below](#build-the-desktop-app)) |
| iPhone and iPad | [App Store](https://apps.apple.com/app/clipy-screen-recorder/id6836756677) |
| Android | [Google Play](https://play.google.com/store/apps/details?id=online.clipy.android) |
| Chrome extension | [Chrome Web Store](https://chromewebstore.google.com/detail/clipy-screen-recorder-for/kpoeghpnpjdaglohmnemgkljahinendl) |
| Command line (macOS, Windows, Linux) | `npm i -g @clipy/cli` |
| Web app | [Clipy Online](https://clipy.online/) |

The full product docs live at [clipy.online/docs](https://clipy.online/docs).

Not sure whether to use hosted or local recording? See the [hosted vs. local AREC comparison](docs/hosted-vs-local.md).

Want to know why a moment was or wasn't picked? See [how Clipy Local picks moments](docs/moments.md).

## Record with the Clipy app

1. [Get Clipy](#get-clipy) for your device, or open the [web app](https://clipy.online/).
2. Pick a tab, window or screen, and turn the camera and mic on or off.
3. Record and talk. Draw on the page, or hold Control in the desktop app to highlight what you mean.
4. Stop. The link is already copied.
5. Send it to a person, or paste it into your AI agent.

## Try Clipy and help shape it

We build Clipy with the people who use it. Tell us how the Chrome extension,
the iPhone and Android apps, the web app and the desktop app work for you.

1. [Get Clipy](#get-clipy) for your device.
2. Use it for something real: a bug report, a demo, a walkthrough for a
   teammate.
3. When something does not work as expected, record it with Clipy and
   [send an app report](https://github.com/clipy-recorder/clipy/issues/new?template=app_bug_report.yml)
   with the share link. Ideas go in a
   [feature request](https://github.com/clipy-recorder/clipy/issues/new?template=feature_request.yml)
   or in [Discussions](https://github.com/clipy-recorder/clipy/discussions).

We read every report. Reports we reproduce get the `confirmed` label, and we
credit the person who sent it when the change ships.

## Self-hosting

Everything in this repository runs on hardware you own. There is no server to
stand up: recordings, transcripts, screenshots and the AREC stay in a folder
on your machine, and your agent reads them from disk.

### Record locally

The fastest way to run it is the CLI with `--local`. It needs Node.js 18.17 or
newer and ffmpeg:

| OS | Install ffmpeg |
| --- | --- |
| macOS | `brew install ffmpeg` |
| Windows | `winget install Gyan.FFmpeg`, then open a new terminal |
| Ubuntu or Debian | `sudo apt install ffmpeg` |
| Fedora | `sudo dnf install ffmpeg` |

```bash
npm i -g @clipy/cli
clipy models download english-fast          # on-device speech, one-time download (about 104 MB)
clipy speech install                        # the engine that runs it (about 35 MB)
clipy doctor --local                        # checks ffmpeg, speech and screen capture
clipy record --local --mic --max 120        # press Enter or Ctrl-C to stop
```

Use `--mic` to include your microphone for spoken transcription. Omit it for
a recording without microphone audio.

The last line prints the path of `recording.arec`. Give that path to your
agent. `clipy context import demo.mov --local` does the same for a video file,
and `clipy local status` shows your settings.

To record a web page instead of your screen, install Playwright once, then
pass `--url`:

```bash
npm i -g playwright && npx playwright install chromium
clipy record --local --url https://example.com --for 15
```

Moments come from rules on your machine by default. To also pick what you point
at while talking ("this button", "it breaks here"), choose a model: one running
on your machine with Ollama or LM Studio, or your own key for OpenRouter,
OpenAI, Gemini or Groq. [Local mode settings](docs/local-settings.md) has the
commands for each, and how to set the spoken language.

### Troubleshooting

Start with `clipy doctor --local`. It checks local mode only, makes no request
to Clipy, and prints a fix hint for anything that is missing. The CLI needs
Node.js 18.17 or newer (`node --version`).

- **`no X display to record: DISPLAY is unset`** (Linux servers, containers
  and CI). There is no screen to capture. To record a private virtual display
  instead, run `clipy record --local --virtual-display --max 30`. It needs
  ffmpeg with x11grab, Xvfb, xauth, libxtst6 and Python 3 (on Ubuntu:
  `sudo apt-get install ffmpeg xvfb xauth libxtst6 python3`). To record a real
  screen, run the command from a desktop session, or point `--x-display :N`
  at the display. To record a web page rather than a screen, use `--url`.
- **`ffmpeg was not found`.** Install it with the command for your OS under
  [Record locally](#record-locally), open a new terminal, and check that
  `ffmpeg -version` works. To use a copy that is not on `PATH`, set
  `CLIPY_FFMPEG` to its full path.
- **`--mic` stops with an audio input error** (Linux servers and containers).
  There is no microphone to open. Leave out `--mic`, or start PulseAudio or
  PipeWire; `pactl info` shows whether one is running.
- **`--url` says Playwright is not installed.** Run
  `npm i -g playwright && npx playwright install chromium`.
- **`no speech model downloaded`, or the speech engine is not installed.**
  On-device transcription needs two one-time downloads:
  `clipy models download english-fast` (about 104 MB; `multilingual` is about
  161 MB) and `clipy speech install` (about 35 MB). `clipy doctor --local`
  shows which one is missing. To skip the downloads, transcribe with your own
  key instead: `clipy local setup --transcribe openai --transcribe-key -`.
- **`0 transcript segments`.** Microphone capture is off unless you pass
  `--mic`, so a take without it has no speech to transcribe. Record again
  with `--mic`. If the take or video does have speech, the speech model is
  missing: download it as above and run the import again.
- **`--out ... is not empty`.** Clipy does not write into a folder that
  already holds files. Choose a new folder, or add `--force` to replace the
  take that is there. Without `--out`, each take gets its own folder under
  `~/clipy/recordings/`.

### Deployment options

| Method | Best for |
| --- | --- |
| Desktop app built from `desktop/` | A menu-bar app on macOS or a tray app on Windows and Linux that records your screen, camera and voice |
| CLI with `--local` | macOS, Windows and Linux, scripts and agents |
| `clipy record --local --url <page>` | CI and servers: record a web page headlessly and keep the AREC as a build artifact |

### Build the desktop app

`desktop/` is the Clipy desktop app for macOS, Windows and Linux, built with
Tauri 2 (Rust) and React. You need Rust 1.88 or newer, Node.js 20.19 or newer
and pnpm (`npm install -g pnpm`). A first build takes several GB of disk space.

```bash
git clone https://github.com/clipy-recorder/clipy.git
cd clipy/desktop
pnpm install --frozen-lockfile
pnpm setup:native-deps  # once: downloads FFmpeg on macOS and Windows, links it on Linux
pnpm tauri:dev          # run it
pnpm tauri:build        # build the app bundle, installer or Linux packages
```

Install your OS's build tools first: Xcode or the Command Line Tools on macOS,
Visual Studio Build Tools and LLVM 18.1.8 on Windows, and the WebKitGTK,
PipeWire, X11 and FFmpeg development packages on Linux. The exact commands are
in [desktop/README.md](desktop/README.md). For a Linux environment with all of
it installed, open the repository in GitHub Codespaces or the
[dev container](.devcontainer/devcontainer.json).

On Linux the build makes a .deb, an AppImage and an .rpm. Clipy Local there records the screen, a window or a
region on X11, the microphone and system audio, and a V4L2 camera, with
on-device transcription and the agent bridge. Wayland: in progress.

## Drive it from an agent

On macOS, an agent can record through the desktop app with the CLI. Keep the
app running, then:

```bash
clipy sources --local --source mac-screen                  # displays and windows the app can see
clipy record --local --source mac-screen --for 60          # one take, up to 60 seconds
clipy record --local --source mac-screen --window "Safari" --for 30
```

For a take the agent starts, drives and stops itself:

```bash
clipy session start --local --source mac-screen
clipy mark "Opened the settings page"
clipy session stop --local                                 # waits for the app to finish
```

Each command ends by printing the path of the take's `recording.arec`, which
the agent then reads. `--json` prints the result as JSON instead. The first
take an agent starts asks for your consent in the app.

## Try the moment planner

`examples/plan-moments.mjs` runs the moment planner on the sample recording in
`packages/moments/test/fixtures/flare-sample.json`. It uses no model provider,
so nothing leaves your machine and no key is needed. It prints each moment's
time, source and caption (the planner calls the caption `reason`).

You need Node.js 20.19 or newer and pnpm (`npm install -g pnpm`).

```bash
git clone https://github.com/clipy-recorder/clipy.git
cd clipy
pnpm install
pnpm build
node examples/plan-moments.mjs
```

On the sample you get the hold-Control highlight (`flare`) at 00:20.223 and
the clicks. The script builds the planner input the same way
`packages/moments/test/planMoments.test.ts` does, so it is the shortest way to
see how `planMoments` is called.

## What is in this repository

| Path | What it does |
| --- | --- |
| `desktop/` | The Clipy desktop app for macOS, Windows and Linux, including [meeting notes](docs/meetings.md): who said what on a call, a summary, decisions and action items, with no bot in the call. |
| `packages/moments` | Picks the moments worth a screenshot. Rules on your machine find highlights, drawings, clicks and pauses; with a model it also finds what you pointed at while talking. |
| `packages/config` | Settings: which model picks spoken moments and how recordings are transcribed, from a config file and env vars. |
| `packages/capture` | Records the screen with ffmpeg on macOS, Windows and Linux, with a pointer and click sidecar where the OS allows it. |
| `packages/transcribe` | Turns speech into timestamped segments: downloadable on-device models, or your own key for OpenAI, Groq, Deepgram, AssemblyAI, ElevenLabs, Gemini, Rev.ai or Speechmatics. |
| `plugins/clipy` | The plugin for Claude chat, Cowork and Claude Code that reads your Clipy recordings through the hosted Clipy connector. |
| `plugins/watch` | The Claude Code plugin that lets an agent watch any video. |
| `plugins/record` | The Claude Code plugin that records your screen through the Clipy app (Mac, Windows) or Clipy Local (also Linux) so you can show an agent what you mean. |
| `plugins/agent-recorder` | The Claude Code plugin and Codex skill that lets an agent on Linux record its own screen and hand you a short video. Made for t3os. |
| `plugins/clipy-record` | The Record with Clipy button above the prompt in Claude Code. |
| `plugins/gemini-watch` | The Gemini CLI extension with the same `/watch` command, generated from the Claude watch skill. |

## Where your data goes

Moment selection works with no key at all. To add spoken cues, point it at any
OpenAI-compatible endpoint: OpenRouter, OpenAI, Google Gemini, Groq, or a model
running on your machine with Ollama or LM Studio.

| Choice | What leaves your machine |
|---|---|
| No model provider and on-device transcription | Nothing from your recordings. |
| Running `clipy setup` | Requests for the downloads it lists: the app from Clipy, the CLI and speech engine from npm, the plugins and speech model from GitHub, and ffmpeg from your package manager. They carry no recording and no account; like any web request, they show your IP address. |
| The Clipy app, signed in | By default, the audio goes to Clipy, which turns it into text with Deepgram: faster and more accurate than a model on your computer. The text, what you clicked and a sample of pointer and key events follow, to pick the key moments. A Local recording keeps its video and screenshots on your computer; a Cloud recording is uploaded so you get a link. |
| The Clipy app, signed in, with `--on-device` | Nothing from a Local recording: a speech model on your computer writes the transcript. See [Keep recordings on your computer](#keep-recordings-on-your-computer). |
| The Clipy app, used without an account | Nothing from your recordings, unless you add a provider or key below. |
| Opening the Clipy Local app | One request to clipy.online for the offer card on the home screen, in the app's language. It carries no recording, account, cookie or device ID; like any web request, it shows your IP address. |
| Ollama or LM Studio | Nothing: the model runs on your machine. |
| A model provider (OpenRouter, OpenAI, Gemini, Groq or a custom URL) | The transcript text, the labels of what you clicked, and a bounded sample of pointer and key events go to that provider, under its terms. Video and screenshots do not. With OpenRouter, requests also name the app (`HTTP-Referer: https://clipy.online`, `X-Title: Clipy`), as OpenRouter asks apps to. |
| On-device transcription | Nothing: the audio stays on your machine. |
| A transcription key (OpenAI, Groq, Deepgram, AssemblyAI, ElevenLabs, Gemini, Rev.ai or Speechmatics) | The audio goes to that provider, under its terms. Speechmatics uses its EU1 endpoint, and Clipy asks it to delete the job (audio and transcript) when the run ends. |
| Watching an X post (`/watch` or `clipy context import <x-post-url>`) | The post's id goes to X's public embed service, and the video is downloaded from X to your machine. No X account is used, and nothing goes to Clipy. |
| Meeting notes from a model provider | The meeting transcript, with speaker names, goes to that provider, under its terms. With Ollama or LM Studio, nothing leaves your machine. See [meeting notes](docs/meetings.md#where-your-data-goes). |

### Keep recordings on your computer

Signed in to the Clipy app, your recordings are transcribed online by default. To keep them, audio included, on your
computer:

- **For one recording:** add `--on-device` to `clipy session start --local --source mac-screen`, or tell Claude "keep
  this one on my computer" with `/record`.
- **For every recording your agent starts:** `clipy speech on-device`, or `npx -y @clipy/cli@latest setup --on-device`
  when you set up. `clipy speech online` goes back.
- **For the ones you start in the app too:** **Settings**, **Transcription**, **Keep recordings on this Mac** (or PC).

With it on, nothing falls back to sending. If your version of the app cannot keep a recording here, or a PC has no speech
model yet, `clipy` says so and records nothing. Without an account, or with Clipy Local, nothing is sent to Clipy in the
first place.

## FAQ

**Does it work with ChatGPT, Claude and other AI agents?**
Yes. Every recording becomes a `recording.arec`: plain Markdown with the transcript, the key moments and a
screenshot of each. Attach it in ChatGPT, Claude or Gemini, or hand it to any agent that reads files. Coding
agents get one-line setups below.

**Is there a screen recorder for Claude Code?**
Yes. `npx -y @clipy/cli@latest setup` installs Clipy and adds a **Record with Clipy** button above the Claude Code
prompt and a `/record` command. Record your screen and talk, press stop, and Claude reads the transcript, the key moments
and a screenshot of each. Details in [plugins/clipy-record](plugins/clipy-record/README.md).

**Can Claude watch videos?**
With the [`watch` plugin](plugins/watch/README.md), yes: `/watch` a YouTube link, a Loom link, an X post or a video file
and Claude answers with timestamps. No account needed. The guide for each assistant:
[can AI watch videos](https://clipy.online/learn/can-ai-watch-videos).

**How do I show Claude Code a bug?**
Press **Record with Clipy**, reproduce the bug while you say what you expected, and press **Stop and send**.
Claude gets each click, what you said at that moment and a screenshot, so you don't write reproduction steps.

**Does it work with Codex and Cursor?**
Yes. `npx @clipy/cli@latest setup codex` (or `cursor`, `windsurf`, `opencode`) installs the skill and the
[MCP server](https://github.com/clipy-recorder/clipy-mcp). Any agent that reads files can read a
`recording.arec`.

**How do I turn a video into Markdown?**
`npx @clipy/cli@latest context import <YouTube, Loom or X link>`, or a file with `--local`. It writes
`recording.arec`: the transcript, key moments and frames in plain Markdown. See
[the AREC walkthrough](docs/arec-walkthrough.md).

**Is Clipy an open-source Loom alternative?**
Clipy Local, the desktop app in this repository, is the open-source edition: it records and transcribes on your own
computer. For share links and teams, the [hosted app](https://clipy.online) records your screen, camera and voice and gives you a share link
the moment you stop, with comments, viewer analytics, password and expiring links, team workspaces and a
transcript you can search. [Migrate from Loom](https://clipy.online/migrate-from-loom) copies your existing
Loom videos into your library. See [Switch from Loom](#switch-from-loom) and
[Clipy as a Loom alternative](https://clipy.online/loom-alternative).

**Does my recording leave my computer?**
You choose. With Clipy Local, or the CLI in this repository with `--local`, everything can stay: the video, audio,
screenshots and transcript stay on your machine unless you configure a model or transcription provider. With the
hosted Clipy app signed in, Local keeps the video and screenshots on your computer and sends the audio to Clipy for the
transcript, unless you [turn that off](#keep-recordings-on-your-computer), and Cloud uploads the recording so you get a
link to share. See [Where your data goes](#where-your-data-goes) and [hosted vs. local](docs/hosted-vs-local.md).

## Contribute

<p align="center">
	<a href="https://chromewebstore.google.com/detail/clipy-screen-recorder-for/kpoeghpnpjdaglohmnemgkljahinendl"><img src=".github/assets/add-to-chrome.svg" width="400" alt="Add Clipy to Chrome, free to start"></a>
</p>

<p align="center">
	<b>Before you pick an issue, install the Chrome extension.</b><br>
	Record a few things with it and share a link. Ten minutes of using Clipy is the fastest way to understand what you are about to change.
</p>

Clipy grows with the people who use it. Every issue and pull request gets a
first response within a working day. [CONTRIBUTING.md](CONTRIBUTING.md) gets you
from clone to a passing test run in about five minutes.

```bash
pnpm install
pnpm test
```

Where help makes the biggest difference right now:

| Area | Good for | Start here |
|---|---|---|
| Clipy Local on Linux (Tauri, Rust, ffmpeg x11grab) | Rust and desktop developers | [`platform: Linux`](https://github.com/clipy-recorder/clipy/issues?q=is%3Aissue+is%3Aopen+label%3A%22platform%3A+Linux%22) |
| The agent bridge on Windows (named pipes) | Rust developers on Windows | [`platform: Windows`](https://github.com/clipy-recorder/clipy/issues?q=is%3Aissue+is%3Aopen+label%3A%22platform%3A+Windows%22) |
| Moment rules: what deserves a screenshot | TypeScript, video and UX tinkerers | [`area: packages`](https://github.com/clipy-recorder/clipy/issues?q=is%3Aissue+is%3Aopen+label%3A%22area%3A+packages%22) |
| Claude Code plugins and skills | Anyone who uses an AI agent daily | [`area: plugins`](https://github.com/clipy-recorder/clipy/issues?q=is%3Aissue+is%3Aopen+label%3A%22area%3A+plugins%22) |
| Docs, examples and translations | First-time contributors | [`good first issue`](https://github.com/clipy-recorder/clipy/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22) |

Every merged pull request is credited in the release notes, and your first
one earns you a Clipy Open-Source Contributor certificate you can add to
LinkedIn. See [everyone who has shipped code](https://clipy.online/contributors).
Show what your agent watched, or ask anything, in
[Discussions](https://github.com/clipy-recorder/clipy/discussions). Feedback
on one of the apps rather than the code here? Use the
[app report form](https://github.com/clipy-recorder/clipy/issues/new?template=app_bug_report.yml).
Report security problems privately, as [SECURITY.md](SECURITY.md) describes.

<a href="https://github.com/clipy-recorder/clipy/graphs/contributors"><img src="https://contrib.rocks/image?repo=clipy-recorder/clipy" alt="Contributors to clipy-recorder/clipy"></a>

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

The speech models are downloaded separately, only when you ask for them, and
keep their own licenses: "english-fast" is NVIDIA Parakeet TDT-CTC 110M
(CC-BY-4.0) and "multilingual" is OpenAI Whisper base (MIT), both as ONNX
exports from the sherpa-onnx project (Apache-2.0). The sherpa-onnx engine is
downloaded the same way, the first time on-device transcription needs it.
