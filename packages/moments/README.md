# `@clipy/moments`

Picks the moments of a screen recording worth a screenshot. It reads the transcript and the interaction sidecar (pointer, clicks, keys, pen strokes) and returns a list of timestamps, each with a reason and, when it can, the spot on screen.

It is the same planner Clipy's hosted service runs, packaged to run on your machine. The desktop app runs a Rust port of it (`desktop/src-tauri/crates/clipy-local-moments`), which golden files written by `scripts/make-golden.mjs` hold to this package's output.

## Rules alone, and what a model adds

**Rules** always run, offline, with no key. They read only the interactions. Up to 40 clicks get a screenshot, spread evenly over the recording when there are more (8 when a model has added spoken moments, which use the rest of the room):

| `source` | What the rule finds |
|---|---|
| `flare` | A spot you highlighted by holding Control (Flare). |
| `draw` | A pen stroke you drew on the screen. |
| `click` | A click, or a cluster of clicks on one spot, with the label of what was clicked when the sidecar has it. |
| `hover` | A place the pointer rested. |

**A model** is optional. Given a provider, the planner sends it the transcript and asks for the moments you point out while talking: "this button", "it fails here", "watch what happens when I click". Each spoken cue is then matched with what you were doing at that moment:

| `source` | Meaning |
|---|---|
| `fused` | A spoken cue that lines up with a click. The reason names what was clicked, and the frame is taken at the click. |
| `flare`, `draw` | A spoken cue near a Flare or a drawing. The gesture marks the spot, and the cue gives the reason. |
| `hover` | A spoken cue pinned to where the pointer rested nearby, or was still at that moment. |
| `spoken` | A spoken cue with nothing to anchor it. It has no `x`, `y`. |

With an empty transcript the model is never asked, whatever provider is set.

## `planMoments`

```ts
import { planMoments } from "@clipy/moments";

const { plan, planner, modelFallback } = await planMoments(input, {
  provider, // optional; null or omitted: rules only
  signal, // optional AbortSignal
  onModelFailure: "rules", // optional; default "throw"
});
```

The second argument is a `PlanOptions`; all its fields are optional. `input` is a `LocalMomentInput`, checked with the `localMomentInput` schema (zod, strict: unknown fields are rejected):

| Field | |
|---|---|
| `schemaVersion` | `2` for the full moment shape below. Omit it for the older `{ timestamp_ms, reason }` list (at most 12 moments). |
| `durationMs` | Length of the recording. |
| `transcript` | `{ startMs, endMs, text }` segments, inside the recording. `[]` when there is no speech. |
| `interactions` | Sidecar events: `kind` (`move`, `down`, `up`, `scroll`, `key_down`, `key_up`, `annotation`), `time_ms`, and `x`, `y`, `button`, `key_code`, `delta_x`, `delta_y`, `active` as each kind has them. |
| `clickElements` | `{ time_ms, role, label }` for what was clicked. |
| `interactionSelection` | Always `"bounded sample; full stream retained locally"`. |
| `capture` | Optional. The captured area in screen coordinates (`x`, `y`, `width`, `height`, and `output_width`, `output_height` for the video). With it, moments get a position. |

The result is a `PlanResult`:

- `plan`: a `LocalMomentPlan`. With `schemaVersion: 2` it is `{ schemaVersion: 2, moments: LocalMoment[] }` (at most 96 moments), where each `LocalMoment` has:
  - `timestamp_ms`: when the moment happens;
  - `frame_at_ms`: the frame to screenshot. For a click this is the click itself, not the sentence about it;
  - `reason`: a short sentence for the screenshot's caption;
  - `source`: a `LocalMomentSource` from the tables above;
  - `x`, `y`: the spot, as fractions (0 to 1) of the captured area. They are present only when `capture` was given and the spot is inside it.
- `planner`: a `PlannerUsed`, either `"rules"` or `"rules+model"`. It is `"rules+model"` only when a model's answer went into the plan, not merely because a provider was set.
- `modelFallback`: see below.

`examples/plan-moments.mjs` runs the rules on a sample recording:

```text
$ pnpm build && node examples/plan-moments.mjs
Planner: rules, 8 moments
00:02.141  click   Clicks 'Test page is sharing your screen.', while saying: "Okay so the"
...
00:20.223  flare   Highlights this spot with Flare for 2.5s, while saying: "at the same step every single time I run it it fails here …"
```

### `provider`

A `ModelProvider` is any OpenAI-compatible chat completions endpoint:

```ts
interface ModelProvider {
  baseUrl: string; // up to and including /v1, or the provider's equivalent
  apiKey?: string; // sent as "Authorization: Bearer ..."; omit for a local server
  model: string;
  headers?: Record<string, string>; // extra headers, e.g. OpenRouter's HTTP-Referer / X-Title
}
```

`PROVIDER_BASE_URLS` has the ready-made base URLs the CLI and the app offer:

| Key | Base URL |
|---|---|
| `openrouter` | `https://openrouter.ai/api/v1` |
| `openai` | `https://api.openai.com/v1` |
| `gemini` | `https://generativelanguage.googleapis.com/v1beta/openai` |
| `groq` | `https://api.groq.com/openai/v1` |
| `ollama` | `http://127.0.0.1:11434/v1` |
| `lmstudio` | `http://127.0.0.1:1234/v1` |

`DEFAULT_OPENROUTER_MODEL` (`google/gemini-3.1-flash-lite`) is the model the hosted planner uses, so results match when the key is an OpenRouter key. The defaults for the other presets, the key rules and the OpenRouter headers are in `@clipy/local-config` (`packages/config`), which turns a saved setting into a `ModelProvider`.

The planner reads the speech in numbered lines, with the clicks, highlights, drawings and scrolls made during each line listed under it. The model answers with a line number, a short quote and a caption, and code works out the time. A recording of up to seven and a half minutes is one request. A longer one is read in windows of about five minutes, one request each, so the end gets the same attention as the start. When something is taken back in a later window than the one it was said in, one more request lists the earlier moments and asks which of them it cancels.

Each request is `POST {baseUrl}/chat/completions` with `temperature: 0`, `max_tokens: 4096` and `response_format: { type: "json_object" }`, and does not follow redirects. Two kinds of `400` answer are retried at once in the form they ask for:

- one that names `max_tokens` or `temperature` (OpenAI's reasoning models): the request is sent again with `max_completion_tokens` and the default temperature;
- one that asks for `json_schema` instead of `json_object` (LM Studio).

An answer over 2 MB is refused. A ```` ```json ```` fence around the answer is accepted, since local models often add one.

`provider` applies only to its own `planMoments` call, so concurrent calls with different providers, or one with a provider and one without, never see each other's settings.

### `onModelFailure`

The planner tries the model up to 3 times. Each attempt has 45 s, with 1 s and then 3 s between attempts. It retries timeouts, network errors, `408`, `429` and `5xx` answers, and answers that are not valid JSON or not a valid moment list. It does not retry `402` (out of credit) or other `4xx` answers.

When the model still fails:

- `"throw"` (the default): `planMoments` rejects with that error.
- `"rules"`: it plans again on rules alone and resolves with `planner: "rules"` and `modelFallback` set to the failure's kind, so a provider outage never costs the gesture moments. The kinds are `provider_error`, `unparseable_json`, `empty_completion`, `invalid_output`, `timeout`, `network` and `other`.

A cancelled `signal` always rejects, whatever `onModelFailure` says.

The model's errors are `LLMError`s. Each has `transient` and `upstreamStatus` (the HTTP status, or null), and its message never includes the response body, which can echo the transcript. The messages for answers that cannot be used are in `MODEL_ERROR`. `describePlannerError(error)` classifies any error from the planner into the kinds above, and `isTransientPlannerError(error)` says whether the planner would retry it.

## `boundInteractions`

```ts
boundInteractions(events, limit = MAX_PLANNER_INTERACTIONS); // 8000
```

The planner takes at most `MAX_PLANNER_INTERACTIONS` (8000) interactions, and a 20 Hz pointer track passes that in under seven minutes. `boundInteractions` thins a longer list to the limit without changing what the gesture rules see:

- every button, key and annotation event is kept first. Only when these alone pass the limit are they thinned, and even then Control-key events, annotations and keys pressed during a Control hold are kept, and clicks and key presses are dropped as whole down/up pairs;
- then scroll events;
- then pointer moves, thinned evenly into what is left.

Events keep their original order, and a list within the limit comes back unchanged. `planMoments` calls it for you on a longer list, and it also cuts a transcript segment's text to the planner's 10,000-character limit, so a recording of any length plans without a validation error.

## What leaves your machine

| Choice | What is sent |
|---|---|
| No `provider` (rules only) | Nothing. No network request is made. |
| A `provider` on your machine (Ollama, LM Studio) | Nothing leaves the machine: the request goes to the local server. |
| A hosted `provider` | One request per window (about five minutes of a long recording), at times one more to match a correction to what it cancels, and attempt to `{baseUrl}/chat/completions`, carrying the transcript text (and, in that extra request, the captions written so far), the labels of what you clicked, and a bounded sample of pointer and key events (when you clicked, highlighted, drew and scrolled). Each request also carries `apiKey` and any `headers` you set. Video and screenshots are never sent. |

This matches the root README's [Where your data goes](../../README.md#where-your-data-goes) table.

## `src/generated/` is synced from elsewhere

The files in `src/generated/` (the planner, the moment index that writes the prompt and reads the answers, the cursor-context and fusion rules, pen strokes and their types) are copies of Clipy's hosted service code, so this package picks moments the same way the service does. `scripts/sync-from-monorepo.mjs` generates them: it strips comments, rewrites their `@/` imports (the hosted model client becomes `../llm.js`), adds the `SPDX` and `GENERATED` header lines, and refuses to write a file that holds a term that must not be published.

Do not edit them here. A change made here is overwritten by the next sync. Make it at the source named on each file's `GENERATED` line, or open an issue that describes it. The script runs before `build`, `test` and `typecheck`, and does nothing outside the monorepo, so in this repository the committed copies are what you build and test.

The hand-written code is `src/index.ts` (`planMoments`, `boundInteractions`) and `src/llm.ts` (the model client).

## Develop

```sh
pnpm --filter @clipy/moments build
pnpm --filter @clipy/moments test
```
