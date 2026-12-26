---
name: agent-recorder
description: Record your own screen on Linux while you work in a visible app, and hand the user a short Clipy video of what you did. Use when the user asks you to record yourself, to show them what you did, or for a video or proof of a job you do on your screen, and when their instructions say to record such jobs. Made for t3os, where each agent has a private screen. Not for recording the user's own screen.
argument-hint: "[the job to do and record]"
tags: [screen-recording, agent, proof, video, linux, t3os, arec]
---

# Record your screen and hand over the video

You do a job in a visible app on your own screen. Clipy, the open-source
screen recorder, records that screen, and at the end you give the user a short
video. The recording stays on this computer.

The job, if the user gave one with the command: `$ARGUMENTS`

The commands below run one script, `scripts/agent-recorder.mjs` in the folder
of this file. Use its full path wherever you read `<script>`. Each command
prints one JSON object. On an error, `error` says what to do.

## 1. Get your own screen

On t3os, call the desktop tool `screen_info` and wait for its reply. That gives
you a private screen that other agents and people do not work on. The script
finds it. It refuses the shared screen `:99`.

On another Linux computer, the script records the X display in `DISPLAY`, or
the one you pass with `--screen :N`. Never record a screen that the user is
working on, unless they asked for that.

Headless work, such as a test run or a headless browser, does not appear on
the screen. Do the part that the user wants to see in a visible app.

## 2. Keep private things out

Everything on your screen is recorded: windows, notifications, what you type
and what the pages show. Before you start:

- Open the app or the page first. If it asks for a login, let the user sign in
  before you start recording.
- Close pop-ups and windows that have nothing to do with the job, and make the
  app's window large, so the video is easy to read.
- Take a screenshot. What you see there is how the video begins.
- If a login, a password, a key or someone's private data must appear in the
  middle of the job, run `stop` first. Start a second recording after it, and
  hand over both.

## 3. Record

```bash
node <script> start --title "Change the shipping address in the demo shop"
```

The title is what the user reads first, so name the job in plain words. The
recording ends by itself after 10 minutes. For a longer job, add
`--max <seconds>`, up to 1800.

Now do the job. After each step that matters, say what happened:

```bash
node <script> mark "Opened the address form"
node <script> mark "The new address is saved" --observed "12 Hill Road" --verdict pass
```

Marks become the captions of the video. Each caption shows while the step that
it names happens, so mark a step when its result is on the screen, before you
begin the next one. Write for a person, in the past tense and under 100
characters. 4 to 10 marks fit most jobs, and the last one says the result.

Use `--observed` and `--verdict pass` or `fail` together, for a result that you
read on the screen. They go into the text for AI agents, not into the caption;
a failure is also shown in the caption. Mark a failure as a failure.

You can take your time between steps: the short video leaves out the time in
which nothing moves.

If the job goes wrong and the recording is of no use, run
`node <script> cancel` and start again. If the reply says `already saved`, the
recording had ended by itself and its files are still there. Tell the user
where, above all when something private is in it.

## 4. Stop

```bash
node <script> stop
```

This saves the recording and makes the short video. After a long recording that
takes up to three minutes, so give the command a timeout of 10 minutes. The
reply has:

- `video`: the short video, with your marks as captions
- `overview`: pictures of the short video, one for every two seconds
- `fullVideo`: the whole recording at normal speed
- `arec`: the same recording as text for an AI agent, with a screenshot at
  each mark in `frames/`
- `copyCommand`: how the user gets the video from another computer
- `warnings`, if any: tell the user what they say, for example that the
  recording ended at its time limit and misses the end of the job

If the command is interrupted, run `stop` again.

Always run `stop` before you end your turn. If your session ends first, the
recording is still saved in `~/clipy/recordings`, without the short video.

## 5. Look before you hand over

Open every picture in `overview`. Check that the video shows the job, that the
captions fit it, and that no password, key or private data is in it. For a
closer look at one moment, cut a full-size picture from the video:
`ffmpeg -ss <seconds> -i <video> -frames:v 1 look.png`.

If something private is in the recording, do not hand it over. Tell the user
and offer to record again.

## 6. Hand it over

Tell the user in one or two sentences what you did and whether it worked, and
then:

- where the video is (`video`) and how long it is
- `copyCommand`, if they are on another computer. The name before the colon
  is this computer's name; they use the name that they use for SSH. If you do
  not know where they are, give it.

Name `fullVideo` or `arec` only when the user needs them, for example to let
another agent check the work. The short video can leave out small changes, so
first look at the pictures in `frames/`, and at pictures cut from `fullVideo`,
in the same way.

Do not upload the video, and do not open a port to serve it. If the user wants
a link that anyone can watch, and says so, `clipy upload <video>` makes one. It
needs a Clipy account.
