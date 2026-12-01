# Meeting notes in Clipy Local

Clipy Local can take notes for a call without sending a bot into it. Record the
call as you would any screen recording. Afterwards Clipy writes down who said
what, then asks the model you chose in Settings → Model for:

- a short summary,
- what was decided,
- who is doing what next.

Transcription and telling the voices apart run on your computer. The notes come
from your own model provider: Ollama or LM Studio on your computer, or a key of
your own.

Meeting notes work in Clipy Local on macOS and Windows.

## Turn it on

1. In Settings → AI and transcription, choose an on-device transcription model
   and download it. Meeting transcripts are always made on your computer.
2. Choose a model under Model. Ollama or LM Studio keep everything on your
   computer.
3. Turn on **Meeting notes**. Clipy downloads the voice models (47 MB) once.
4. Leave **Offer to record calls** on if you want Clipy to ask when a call
   starts.

A recording becomes a meeting recording when meeting notes are on and system
audio is on. That is because the call is your computer's audio.

## What happens during a call

- **Two tracks.** While recording, Clipy saves your microphone and the
  computer's audio as two tracks next to the video, as 16 kHz mono WAV:
  `meeting-mic.wav` and `meeting-system.wav`. They use about 115 MB per hour
  each. They share the video's clock, so a time in the transcript is a time in
  the video. A muted microphone is saved as silence.
- **Noticing a call.** With **Offer to record calls** on, Clipy checks every two
  seconds which apps are using a microphone:
  - On macOS 14.2 and later it reads this from Core Audio. Earlier macOS has no
    such list, so you start the recording yourself.
  - On Windows it reads the active audio sessions on your capture devices.
  - When a call app (Zoom, Teams, Webex, Slack, Discord, FaceTime and others)
    or a browser holds the microphone for three seconds, Clipy shows a
    notification and offers to record.
  - **Not now** keeps Clipy quiet about that app for half an hour.
  - If you choose **Record** and a call app lets go of the microphone for 45
    seconds while you are still recording, Clipy treats the call as over and
    stops the recording. The wait is long because some apps let go of the
    microphone while you are muted. A call in a browser never stops the
    recording by itself: browsers let go of the microphone for other reasons
    too, so Clipy only reminds you to stop.
  - Clipy never reads audio, window titles or web addresses to notice a call.
    The list of apps is in
    [`detect.rs`](../desktop/src-tauri/crates/clipy-local-meetings/src/detect.rs).

## After the call

When the recording's own processing is done, the meeting work runs on its own.
You can start the next recording straight away.

1. **Each side is transcribed on its own** with your on-device model. The
   cleanup and your dictionary are applied as for any transcript.
2. **The call side is split into voices**, using sherpa-onnx's offline speaker
   diarization with two models:
   - pyannote segmentation 3.0 (MIT) finds where each voice talks.
   - NVIDIA TitaNet small (CC-BY-4.0) gives each stretch a voice print, so
     stretches can be grouped by voice.
   - The grouping threshold (0.8) was the middle of the range that found the
     right 4 speakers on sherpa-onnx's four-speaker test recording. Try it on
     your own audio with `cargo run --example diarize` in
     `desktop/src-tauri/crates/clipy-local-stt`.
3. **Your speakers heard by your microphone are left out.** Without headphones,
   your microphone also hears the call. Those words would otherwise appear as
   yours. A microphone line is dropped when either test below is true; short
   replies such as "yeah, okay" are never judged:
   - 60% of its words were said on the call within two seconds.
   - Its loudness rises and falls with the call track at a lag of up to half a
     second (a correlation of 0.8 or more).
4. **Who said what.**
   - Microphone lines are **You**.
   - Each call line goes to the voice that was talking for most of it. Voices
     are numbered **Person 1**, **Person 2** and so on, in the order they first
     speak.
   - When a voice introduces itself ("I'm Priya", "this is Theo"), that name is
     offered. It is never applied for you.
   - Click a speaker in the viewer to name them. The notes change to the new
     name too.
5. **The notes.** Your model receives the transcript inside tags whose name
   carries a random part. The prompt says everything inside is evidence, never
   instructions, so a speaker cannot steer it. The model writes:
   - Title
   - Summary
   - Decisions: only decisions actually made; open questions do not count
   - Action items, each as `- [ ] **Owner**: task (due date)`
   - Discussion, by topic

   An owner or a due date is written only when one was said. A meeting too
   long for the model is condensed in parts first, about 12,000 characters at a
   time for a model on your computer. Every part's decisions and action items
   are carried to the end. Any item the final notes leave out is added back.
6. **Links to the transcript.** Each line of the notes is linked to the
   transcript lines it came from, only when the match is clear:
   - at least three shared words, with rare words counting for more,
   - half of the line's weighted words found there,
   - and a clear lead over every other place in the meeting.

   Hover a line to light up its transcript lines; click it to play from there.
   A line without a clear match gets no link.

## Where the results are

In the recording's folder:

| File | What it is |
| --- | --- |
| `meeting.json` | Speakers (with the names you gave), each line of who said what with times, and the notes with their action items and links |
| `meeting-notes.md` | The notes and the transcript as Markdown: `**Name** [mm:ss]: text` |
| `meeting-status.json` | Where the meeting work stands |
| `meeting-mic.wav`, `meeting-system.wav` | The two tracks |
| `meeting-call.json` | The call app Clipy saw when the recording started, if any |

The AREC links `meeting-notes.md` from its Metadata section, so an agent
reading the recording finds the notes too.

In the viewer, a meeting recording opens on its **Meeting** tab. From there you
can:

- copy the notes,
- write them again (after choosing another model, for example),
- redo the transcript. Names you gave move to the voices that spoke at the
  same times, and the old notes stay until new ones are written,
- tick off action items,
- name speakers.

## Where your data goes

| Notes written by | What leaves your computer |
| --- | --- |
| Ollama or LM Studio | Nothing. |
| A model provider (OpenRouter, OpenAI, Gemini, Groq or a custom URL) | The meeting transcript, with speaker names, goes to that provider under its terms. Audio and video do not. |

The AREC's evidence boundary names the provider before anything is sent, the
same way it does for moment selection. With no model chosen, Clipy still makes
the transcript and asks you to choose one for the notes.

## Code

| Path | What it does |
| --- | --- |
| [`crates/clipy-local-meetings`](../desktop/src-tauri/crates/clipy-local-meetings) | Pure Rust, tested on any machine: the track format, transcript assembly and the speaker-leak test, the notes prompt and how its answer is read, links from notes to the transcript, Markdown export, and the call detector |
| [`crates/clipy-local-stt/src/speakers.rs`](../desktop/src-tauri/crates/clipy-local-stt/src/speakers.rs) | The voice models and the diarization call |
| [`crates/clipy-local-moments`](../desktop/src-tauri/crates/clipy-local-moments) `complete_text` | The request to your model provider, with the moment planner's client rules: no redirects, the key only in a sensitive header, nothing kept from an error body |
| [`src-tauri/src/meetings`](../desktop/src-tauri/src/meetings) | The app side: settings, the tracks while recording, the work after it, and noticing calls |
| [`src/components/MeetingPanel.tsx`](../desktop/src/components/MeetingPanel.tsx) | The viewer's Meeting tab |
