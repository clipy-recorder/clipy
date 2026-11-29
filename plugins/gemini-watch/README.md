# Watch for Gemini CLI

This Gemini CLI extension adds the `/watch` command from the same workflow as
[plugins/watch](../watch/README.md): point Gemini CLI at a YouTube video, a
Loom share link or a video file on your machine, ask a question, and Gemini
answers with `[mm:ss]` timestamps backed by the AREC transcript.

## Install

Gemini CLI installs extensions from a local directory path or a repository root.
Clone this repository and install the extension folder:

```bash
git clone https://github.com/clipy-recorder/clipy.git
gemini extensions install ./clipy/plugins/gemini-watch
```

For local development, link it instead so changes apply on restart:

```bash
gemini extensions link ./plugins/gemini-watch
```

Validate the extension layout with:

```bash
gemini extensions validate ./plugins/gemini-watch
```

Restart Gemini CLI, then run `/watch` in any session:

```text
/watch https://www.youtube.com/watch?v=<id> what are the three main steps?
/watch https://www.loom.com/share/<id> list every bug the speaker points out
/watch ./demo.mov summarize this
```

## How it works

Under the hood `/watch` runs the Clipy CLI (`@clipy/cli`). If `clipy` is not
installed globally, `commands/watch.toml` falls back to the same pinned
`@clipy/cli` version through `npx` (Node.js 18.17 or later), turns the video
into `recording.arec` on your machine, reads it and cites the supporting
timestamps.

`commands/watch.toml` is generated from `plugins/watch/skills/watch/SKILL.md`.
Edit the source skill and run `pnpm run sync:gemini-watch` instead of editing
the TOML directly.

License: Apache-2.0.
