# Clipy sound cues

Built into the desktop binary by `src/sound_cue.rs` (`include_bytes!`).

| File | Plays when | Source take |
| --- | --- | --- |
| `start.wav` | A talk or dictation take starts listening | `wood-start-a` (quick wooden taps rising) |
| `stop.wav` | A take ends and will paste; a Mac recording stops | `wood-stop-a` (one short wooden tap) |
| `cancel.wav` | A take is thrown away (Esc, or too short) | `wood-cancel-a` (a soft, low hollow tap) |

Made with the ElevenLabs sound-effects API (`/v1/sound-generation`,
`prompt_influence` 0.75), then trimmed, faded and levelled to about -18 to
-22 dB RMS with a -1 dB peak ceiling. Mono, 16-bit PCM, 44.1 kHz, under a
second: `PlaySoundW` on Windows needs plain PCM WAV.

Prompts:

- Start: "Short modern app UI sound: two crisp soft wooden block taps rising
  in pitch, tactile, clean, modern click-on cue, dry, isolated, no background"
- Stop: the same, "falling in pitch ... satisfying click-off cue"
- Cancel: "a single soft hollow low wooden tap, gentle muted dismiss"

To swap a sound, replace the file (same format) and bump the version in
`Cue::file_name`, so macOS and Linux never play an old copy left in the temp
folder.
