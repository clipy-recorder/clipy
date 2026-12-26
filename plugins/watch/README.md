# Watch: let your AI agent watch any video

Clipy is a free tool to connect your AI agents and let them watch videos.
This plugin gives Claude Code a `/watch` command: point it at a YouTube video,
a Loom link, an X (Twitter) post or a video file on your machine, ask a question, and Claude
answers with the timestamps that back it up.

```text
/plugin marketplace add clipy-recorder/clipy
/plugin install watch@clipy
```

Then, in any Claude Code session:

```text
/watch https://www.youtube.com/watch?v=<id> what are the three main steps?
/watch https://www.loom.com/share/<id> list every bug the speaker points out
/watch https://x.com/<user>/status/<id> what does this demo show?
/watch ./demo.mov summarize this
```

The full name of the command is `/watch:watch`, if another plugin also has a
`/watch`. You do not need the command at all: share a video link and ask, and
Claude reaches for the watch skill by itself.

## How it works

Under the hood the plugin runs the Clipy CLI (`@clipy/cli`). If you do not
have it installed, it runs through `npx`, so the only requirement is Node.js
18.17 or later.

```bash
clipy context import "https://www.youtube.com/watch?v=<id>"   # YouTube or Loom
clipy context import "https://x.com/<user>/status/<id>"        # an X post with a video
clipy context import ./demo.mov --local                        # a file on your machine
```

Each import writes a folder and Claude reads `recording.arec` in it:

- A YouTube or Loom link gives a folder named after the video in the current
  directory, with `recording.arec` (the same bytes as `recording.md`),
  `transcript.json`, `manifest.json`, a screenshot of each picked moment in
  `frames/`, and the video itself as `video.mp4` so you can watch it. The moments are where the picture changes and where the speaker
  points at the screen, found on your machine with ffmpeg. A video over an
  hour long gets the transcript only, unless you ask for its frames.
- A `--local` file import gives a folder under `~/clipy/recordings/` with
  `recording.arec`, a copy of the video, `transcript.json`, `moments.json` and
  a screenshot of each key moment in `frames/`.
- An X post gives the same folder as a `--local` file import. The AREC also
  names the post's link and author, and quotes the post text.

AREC is the open format that makes a recording readable by AI agents: the
transcript, the key moments with a frame of each, and timestamps, in plain
Markdown. Version 1.4 is stable; the spec is public domain (CC0) and the
validator is MIT. Read it at [arecformat.org](https://arecformat.org).

For a video file or an X post, the first import needs an on-device speech
model (X publishes no captions, so an X post's video is transcribed too).
Claude asks before downloading it. It is a one-time setup:

```bash
clipy models download english-fast   # about 104 MB
clipy speech install                 # about 35 MB
```

## What it costs in tokens

Measured in Claude Code on a YouTube video 7 minutes 42 seconds long, with
1,305 spoken words:

| What Claude reads | Tokens |
|---|---|
| `recording.arec` with the full transcript | about 3,900 |
| Each 720p frame | about 1,360 |
| The document plus 10 frames | about 18,200 |

That is about 2,400 tokens for each minute of video with frames, and about 500
with the words alone. One frame for every second of the same video would be
462 frames, about 630,000 tokens before any transcript. `--max-frames <n>`
sets how many frames an import picks, and `--no-frames` keeps it to the words.

## Privacy

- YouTube captions and Loom transcripts are fetched on your machine. No Clipy
  account and no login.
- To take the screenshots for a YouTube or Loom link, a copy of the video
  (720p at most, with its sound) is downloaded from YouTube or Loom to your
  machine and scanned and cut there with ffmpeg. The copy and the screenshots
  stay in the folder the import wrote. Nothing is sent to Clipy.
  `--no-keep-video` deletes the copy once the screenshots are cut, and
  `--no-frames` skips the download.
- `--local` transcribes on your machine with an on-device model. Nothing is
  uploaded to Clipy.
- An X post is read from X's public embed service (`cdn.syndication.twimg.com`)
  on your machine, with no X account and no login. Its video is downloaded
  from `video.twimg.com` to your machine and transcribed there, like a video
  file. Nothing is sent to Clipy, and `--sync` does not apply to X posts.
- `--sync` is optional and needs a Clipy account. It saves the transcript, the
  AREC document and the selected frames, never the video itself, to your
  private Clipy library. Clipy classifies the video and picks the moments worth
  a frame; the frames are extracted on your machine with ffmpeg and then
  uploaded. Your agents search the library through the Clipy MCP server. The
  plugin never adds `--sync` unless you ask for it.
- What the plugin downloads, and from where: when the Clipy CLI is not
  installed, `npx -y @clipy/cli@0.28.0` fetches that exact version from the
  npm registry. The first YouTube or Loom import fetches Clipy's own copy of
  yt-dlp from yt-dlp's GitHub releases into `~/.clipy/bin`. Screenshots need
  ffmpeg: on Linux, when it is not installed, a static build is fetched from
  johnvansickle.com into `~/.clipy/bin`; on macOS and Windows you install it
  yourself (`brew install ffmpeg`, `winget install Gyan.FFmpeg`), and until
  then a link import gives the transcript only. The first `--local`
  import asks before it downloads the speech model (GitHub or Hugging Face,
  from the sherpa-onnx project) and the engine that runs it.

## Codex, Cursor and other agents

The same workflow is a skill for other agents:

```bash
npm i -g @clipy/cli
clipy agents install codex     # or: cursor, claude
```

## Price

The plugin, the Clipy CLI, `--local` and this repository are free. The hosted
Clipy app, with share links anyone can watch and search across all your
recordings, is free to start with a 7-day free trial, no card.

## More

- Let your AI agents watch videos: [clipy.online/ai-watch-videos](https://clipy.online/ai-watch-videos)
- The AREC format: [arecformat.org](https://arecformat.org)
- Something not working? Run `clipy doctor`, or `clipy doctor --local` for a
  video file. Without the CLI installed, use `npx -y @clipy/cli@0.28.0` in place
  of `clipy`. The full `clipy doctor` also checks account and recording
  features: without a Clipy account it shows `FAIL auth` and suggests
  `clipy login`. `/watch` does not need that unless you use `--sync`.

Help: [clipy.online/support](https://clipy.online/support).
[Privacy policy](https://clipy.online/privacy). [Terms](https://clipy.online/terms).

License: Apache-2.0.
