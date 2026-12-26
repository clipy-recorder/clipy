# Agent Recorder: your agent hands you a video of what it did

An agent can work on its own screen for an hour, and all you get is its word
that the job is done. With this plugin the agent records that screen with
Clipy, the open-source screen recorder, and hands you a short video at the end:

- **The waiting is cut out.** A ten-minute job can become a video of a minute
  or two. The full recording is kept too.
- **Captions say what happened.** The agent writes one after each step.
- **Each agent records only its own screen**, also when several work at once.
- **It stays on that computer.** No account, no upload.

It is made for [t3os](https://github.com/pingdotgg/t3os), which gives each
agent a private screen, and works with Claude Code and Codex. It is an add-on:
it changes nothing in t3os. It also runs on other Linux computers with an X
display.

## Set it up on t3os

Run these on the PC, for example after `ssh t3os`. t3os already has what the
plugin needs: Node.js and ffmpeg.

**1. The Clipy command line.** The plugin also works without this step, but
then each command takes a second or two longer.

```bash
npm install -g @clipy/cli
```

**2a. Claude Code**

```bash
claude plugin marketplace add clipy-recorder/clipy
claude plugin install agent-recorder@clipy
```

**2b. Codex**

```bash
skill=~/.codex/skills/agent-recorder
from=https://raw.githubusercontent.com/clipy-recorder/clipy/main/plugins/agent-recorder/skills/agent-recorder
curl -fsSL --create-dirs -o "$skill/SKILL.md" "$from/SKILL.md"
curl -fsSL --create-dirs -o "$skill/scripts/agent-recorder.mjs" "$from/scripts/agent-recorder.mjs"
```

Start a new session after that, because agents read their skills at the start.

## Use it

Ask for a video in your own words:

```text
Change the shipping address in the demo shop, on your screen, and record it.
```

In Claude Code you can also type `/agent-recorder` and then the job.

The agent opens its screen, starts the recording, does the job and tells you
where the video is, with a command that copies it to your computer:

```bash
scp t3os:/home/you/clipy/recordings/2026-12-26-115635/short.mp4 .
```

To get a video of every job that an agent does on its screen, add this line to
`~/.claude/CLAUDE.md` or `~/.codex/AGENTS.md`:

```text
When you do a job in a visible app on your screen, record it with the agent-recorder skill and give me the video.
```

## What gets recorded

**Everything on that agent's screen, from start to stop:** its windows, the
pages it opens, what it types, and what you do there if you take control. There
is no sound. Work that never appears on the screen, such as shell commands or
a headless browser, is not in the video.

- **Logins:** t3os agents ask you to sign in on their screen. The agent is told
  to start recording after that, and to stop first if a password or a key has
  to appear. It also looks through pictures of the short video before it
  hands it to you. The full recording can show small things that the short one
  leaves out. So watch a video yourself before you share it.
- **The shared screen** of t3os (`:99`) is never recorded, because you and all
  agents can use it.
- **Where it is:** in `~/clipy/recordings` on that computer, in a folder that
  only your account can open. Nothing is uploaded and nothing is sent to Clipy, or to a model provider
  that you set up in Clipy.
  The agent uploads a video only when you ask for a link.
- **How long:** a recording ends after 10 minutes, or up to 30 if the agent
  asks for more.
- **To delete recordings,** delete their folders. Nothing deletes them for you.

If an agent's session ends before it stops the recording, the video up to that
moment is saved.

## What is in a recording

| File | What it is |
|---|---|
| `short.mp4` | The short video with captions |
| `recording.mp4` | The full recording at normal speed |
| `recording.arec` | The same recording as text, for an AI agent: the marks and a screenshot of each. [AREC](https://arecformat.org) is an open format |
| `frames/` | The screenshots |
| `overview-1.jpg` | Small pictures of the short video, one for every two seconds |

To let another agent check the work, give it the path of `recording.arec`.

## Without an agent

The script behind the skill is a small Node.js file with no packages, so you
can run it yourself or from another tool. Run it in the folder that holds it:

```bash
node agent-recorder.mjs start --title "Demo" --screen :101
node agent-recorder.mjs mark "Opened the app" --screen :101
node agent-recorder.mjs stop --screen :101
node agent-recorder.mjs short ~/clipy/recordings/<folder>   # make short.mp4 again
```

On t3os, `t3os-space list` shows the open screens.

## When something does not work

| It says | What to do |
|---|---|
| you have no screen of your own yet | The agent has to call the desktop tool `screen_info` first. If that tool is missing, run `t3os doctor` |
| recording the screen on Linux needs ffmpeg | `sudo apt-get install -y ffmpeg` |
| this session is already recording | One session makes one recording at a time. Ask the agent to stop or cancel it |
| anything else | Run `clipy doctor --local` on that computer |

Something still wrong? [Open an issue](https://github.com/clipy-recorder/clipy/issues).

## More from Clipy

- Show an agent **your** screen: [record](../record/README.md)
- Let an agent watch any video: [watch](../watch/README.md)

This plugin is open source under [Apache-2.0](../../LICENSE). It is made by
Clipy and is not part of t3os.
