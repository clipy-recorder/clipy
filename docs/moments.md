# How Clipy Local picks moments

When a recording stops, Clipy Local picks the moments worth a screenshot: the spot you pointed at, the button you clicked, the line you said "this is broken" about. Each moment becomes a frame in the AREC with a short caption, so an agent reading it sees what you meant without watching the video.

This page explains, in plain words, what Clipy looks for and the exact thresholds it uses. If you know how it decides, you can record so that it catches what you want.

Two things pick moments:

- **Rules** run on every recording, offline, with no key. They read what you did with the mouse and keyboard.
- **A model** is optional (Settings → Moment selection). It reads what you said and finds the moments you point out while talking.

The numbers below are the constants in the code. The desktop app runs them in Rust ([`evidence.rs`](../desktop/src-tauri/crates/clipy-local-moments/src/evidence.rs), [`fusion.rs`](../desktop/src-tauri/crates/clipy-local-moments/src/fusion.rs)). The CLI runs the same rules in TypeScript ([`keyMomentsCursorContext.ts`](../packages/moments/src/generated/keyMomentsCursorContext.ts), [`keyMomentsFusion.ts`](../packages/moments/src/generated/keyMomentsFusion.ts)). Both use the same values.

## The rules

### Hold Control to highlight (Flare)

Hold the **Control** key and move the pointer to the thing you mean. This is the clearest signal you can give.

- The highlight starts **120 ms** after you press Control (`FLARE_GRACE_MS`), so a quick tap of Control is not a highlight.
- Pressing another key while Control is down (Control+C, Control+Z) makes it a shortcut, not a highlight. Shift, Alt and the other modifiers don't count.
- On its own, a highlight becomes a moment if it lasts at least **400 ms** (`STANDALONE_FLARE_MIN_MS`). Longer highlights are picked first.
- The screenshot is taken **120 ms** before you let go of Control (`FLARE_TRAIL_LEAD_MS`), where the pointer ended up. Let go once the pointer is on the right spot.

Caption: *Highlights this spot with Flare for 2.5s, while saying: "…"*

### Drawing with the pen

Drawing on the screen while you record marks a spot.

- Strokes that start within **2.5 s** (`DRAW_CLUSTER_GAP_MS`, 2500 ms) of the previous stroke ending are one drawing. A circle and an arrow drawn together are one moment, not two.
- The drawing's position is the middle of what you drew.
- The screenshot is taken when you finish drawing, so the whole drawing is in the frame.

Caption: *Draws over this area, while saying: "…"*

### Click clusters

Clicks become moments too. Repeated clicks on one thing count as one moment.

- A click within **1500 ms** (`CLICK_CLUSTER_GAP_MS`) and **28 px** (`CLICK_CLUSTER_RADIUS_PX`) of the previous one, on the same element, joins its cluster. A double-click or "click it again, nothing happens" is one moment.
- At most **8** click moments are kept on their own (`MAX_STANDALONE_CLICKS`). Clusters with the most clicks come first, then the earliest.
- The screenshot is taken at the first click. The caption names what you clicked when the app could read it (an accessibility label such as a button's name).

Caption: *Clicks 'Retry' 3 times, while saying: "…"*

### Pointer rests

Leaving the pointer still over something is a softer signal.

- The pointer is resting while it stays within **28 px** (`HOVER_RADIUS_PX`) for at least **900 ms** (`HOVER_MIN_MS`). These rests help place spoken cues (see below).
- A rest becomes a moment on its own only if it lasts at least **2000 ms** (`STANDALONE_HOVER_MIN_MS`). At most **6** are kept (`MAX_STANDALONE_HOVERS`), longest first.
- The screenshot is taken **2 s** into the rest (`POINTER_FRAME_LAG_MS`), once the pointer has settled, however long you leave it there.

Caption: *Rests the pointer here for 2.4s, while saying: "…"*

### No duplicates

A Flare, drawing or pointer rest that starts within **2000 ms** (`INTERACTION_DEDUPE_MS`) of a moment already picked is left out: it is the same moment, and a spoken one already has a better caption. Spoken moments are picked first, then Flares, drawings, clicks and rests, in that order. A rest is also left out if any moment falls during it or within 2000 ms of it.

## What a model adds: spoken cues

With a model provider set, Clipy sends it your transcript as numbered lines. Under each line are the clicks, highlights, drawings and scrolls you made while saying it. It asks for the moments you point out while talking:

- "**this** button", "right **here**", "over **there**";
- problems being shown: "it fails **here**", "see this error";
- demonstrations: "watch what happens when I click";
- corrections: "scratch that, use the other one".

The model gives the line, a few words quoted from it and a caption. It never writes a time: Clipy finds the quoted words in the transcript and uses when you said them. When you take something back, the earlier moment is marked as superseded and points to the correction.

A long recording is read about five minutes at a time, so the last part gets the same attention as the first. When you take back something from an earlier part, Clipy asks the model once more which of the earlier moments you meant.

Clipy then pins each spoken cue to what you were doing, preferring the strongest evidence:

1. **A click** from **3000 ms** before (`FUSE_BEFORE_MS`) to **5000 ms** after (`FUSE_AFTER_MS`) the words. A click just after the words wins over one just before ("this button" … *click*). The frame is taken at the click, and the caption adds *clicked 'Save'*. Each click is used for one cue only.
2. **A Flare** in the same window: the frame and spot come from the highlight.
3. **A drawing** in the same window: the frame and spot come from the drawing.
4. **The pointer**: a rest in the same window, or else where the pointer was at that moment. That position is used only if a pointer sample is within **600 ms** (`FALLBACK_MAX_SAMPLE_GAP_MS`) and the pointer was moving no faster than **180 px/s** (`MID_FLIGHT_MAX_SPEED_PX_S`). A pointer in mid-flight is not pointing at anything. On a rest, the screenshot is taken 2 s after the words, or when the rest ends if that is sooner.
5. **Nothing**: the moment keeps the time of the words, with no spot.

With no model, nothing above happens: the rules still run, and nothing leaves your computer. With a model, the transcript text, the labels of what you clicked and a bounded sample of pointer and key events go to that provider; video and screenshots never do. See [Where your data goes](../README.md#where-your-data-goes).

So the most reliable way to get a moment exactly where you want it is to **say it and show it**: "this is the line where it stops", while holding Control over the line.

## In the AREC

Each moment is an entry in the AREC's `## Key moments` list, with the frame it points to. This one is from the [sample recording](examples/sample/recording.arec), explained in the [AREC walkthrough](arec-walkthrough.md):

```json
{
  "t_ms": 12961,
  "frame_at_ms": 12961,
  "caption": "Clicks here (no narration at this moment)",
  "frame_url": "frames/000000012961.jpg",
  "x": 0.1542,
  "y": 0.4565,
  "source": "click"
}
```

- `source` is the rule or cue that found it (`click`, `hover`, `flare`, `draw`, `spoken`, or `fused` for a spoken cue pinned to a click).
- `t_ms` is when the moment happens. `frame_at_ms` is the frame that was saved. They differ when the best frame is not the moment itself: the end of a drawing, or a click a second after the words.
- `x` and `y` are the spot as fractions of the captured area (0 to 1): here, about 15 % from the left and 46 % from the top.
- `frame_url` is the screenshot:

![The frame for the click moment at 12961 ms](examples/sample/frames/000000012961.jpg)

This click had no label the app could read, and there was no audio. So the caption says *Clicks here* and *(no narration at this moment)*.

## For contributors

The TypeScript rules in `packages/moments/src/generated/` are copied from Clipy's hosted service and must not be edited here (see [`@clipy/moments`](../packages/moments)). The Rust crate is a port held to the same output by golden files. If you change a threshold, change it in both, and update the number on this page.
