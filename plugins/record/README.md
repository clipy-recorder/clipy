# Record: show Claude Code your screen

Some things are faster to show than to type. This plugin gives Claude Code a
`/record` command: it starts a Clipy screen recording on your Mac or Windows
PC, you talk
through what you want while you click around, you say **stop**, and Claude
reads the recording and gets to work.

<a href="https://clipy.online/video/jq4rktjwisp4"><img src="https://raw.githubusercontent.com/clipy-recorder/clipy/main/.github/assets/claude-setup-video.jpg" alt="Play the 90-second film: set up Clipy for Claude Code in one line, then show Claude your screen with /record or the Record with Clipy button"></a>

[Watch the 90-second setup film](https://clipy.online/video/jq4rktjwisp4): one command
sets up Clipy for Claude Code, then `/record` or the Record button does the rest.

```text
/plugin marketplace add clipy-recorder/clipy
/plugin install record@clipy
```

Then, in any Claude Code session on your Mac or PC:

```text
/record fix the bug I'm about to show you
```

Claude starts recording. Show it the problem and talk it through, then type
`stop`. Type `cancel` instead to throw the recording away.

More things to show it:

```text
/record make the settings page look like the design I'm about to show you
/record write a how-to guide for the steps I'm about to do
/record turn this into a bug report with steps to reproduce
```

The full name of the command is `/record:record`, if another plugin also has a
`/record`. You can also hand Claude a recording you already made in Clipy:
`/record <path to recording.arec>`.

## What you need

- A Mac or Windows PC with the [Clipy app](https://clipy.online/download),
  open and signed in. Clipy is free to start: 7-day free trial, no card needed. Or run Clipy
  Local, the open-source edition, with no account.
- The Clipy command line tool, version 0.20.0 or later. `clipy --version` tells
  you if you have it. To install it, with Node.js 18.17 or later:

  ```bash
  npm i -g @clipy/cli
  ```

The first time, Clipy asks whether AI agents may start recordings. Allow it
once and it remembers.

## How it works

```bash
clipy session start --local --source mac-screen --mic --max 600
clipy session stop --local
```

The Clipy app records your screen, your microphone and system audio, and keeps
the recording on your computer. When you stop, it builds `recording.arec` next to
the video: the transcript with timestamps, the key moments (your clicks,
highlights and what you said about them) and a screenshot of each. Claude reads
that file and the screenshots.

AREC is the open format that makes a recording readable by AI agents, in plain
Markdown. Version 1.4 is stable; the spec is public domain (CC0) and the
validator is MIT. Read it at [arecformat.org](https://arecformat.org).

Recordings stop by themselves after 10 minutes unless you ask Claude for
longer (up to 29 minutes).

## Privacy

- Clipy keeps the video and the screenshots on your computer. It does not
  upload them unless you upload the recording yourself.
- With the Clipy app and a signed-in account, on a Mac or a PC, the audio and
  the words in your Clipy dictionary are sent through Clipy to its speech
  provider, Deepgram, to make the transcript.
  Clipy lists every provider at [clipy.online/trust](https://clipy.online/trust).
  To keep it all on your computer, tell Claude so when you run `/record`, or run
  `clipy speech on-device` once for every recording. A speech model on your
  computer then writes the transcript, and nothing goes to Clipy.
- With the Clipy app, the transcript text, the names of what you clicked, a
  sample of your clicks, pointer movements and key presses, and the size of the
  recorded area go to Clipy, and through it to its model provider, OpenRouter,
  to pick the key moments and name the recording.
  With Clipy Local, audio goes to a transcription provider only if you
  configure one; transcript and interaction data go to a model provider only
  if you configure one.
- Claude reads `recording.arec` and its screenshots, so their contents become
  part of your Claude Code conversation.
- Recording starts when you run `/record` or tell Claude you want to show it
  your screen. The first time, Clipy asks you to allow it. The normal Clipy
  recording indicator is visible the whole time, and only programs running as
  you on your computer can ask Clipy to record.
- What it runs on your computer: the Clipy CLI. On a Mac with more than one
  screen it also runs the system's `lsappinfo` to learn which app Claude Code
  is in, and asks Clipy for the list of screens and open windows, only to pick
  the screen to record. Claude sees that list; Clipy's servers do not.
- The plugin downloads and installs nothing. It runs the `clipy` command you
  installed, and if that is missing Claude tells you and stops.

## More

- The full guide, with one-command setup and troubleshooting: [clipy.online/docs/claude-code](https://clipy.online/docs/claude-code)
- The AREC format: [arecformat.org](https://arecformat.org)
- Something not working? Run `clipy doctor`.

Help: [clipy.online/support](https://clipy.online/support).
[Privacy policy](https://clipy.online/privacy). [Terms](https://clipy.online/terms).

License: Apache-2.0.
