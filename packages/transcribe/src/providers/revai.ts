/** Rev.ai async Speech-to-Text `/speechtotext/v1/jobs`: upload audio, poll until transcribed, and group words into segments. */
import { z } from "zod";
import { readFile } from "node:fs/promises";
import { throwIfAborted } from "../audio.js";
import { groupWordsForLanguage, toTimeline, type TimedWord } from "../chunking.js";
import type { HostedProviderConfig } from "../types.js";
import { languageCode, speakerField, uploadProgress, type AudioInput, type EngineOutput } from "./common.js";
import { joinUrl, ProviderError, requestJson, sleep, tryPollJson } from "./http.js";

export const REVAI_BASE_URL = "https://api.rev.ai";

const REVAI_TRANSCRIPT_ACCEPT = "application/vnd.rev.transcript.v1.0+json";

const Job = z
  .object({
    id: z.string().min(1),
    status: z.string(),
    language: z.string().nullish(),
    failure: z.unknown().optional(),
  })
  .passthrough();

/**
 * Rev.ai's `failure` is one of a fixed set of codes, so a known one can be
 * turned into advice without echoing the provider. `failure_detail` is free
 * text and is never used.
 */
const FAILURE_MESSAGES: Record<string, string> = {
  download_failure: "the provider could not read the uploaded audio",
  invalid_media: "the audio format is not supported",
  empty_media: "the recording has no audio",
  duration_exceeded: "the recording is longer than the provider accepts",
  duration_too_short: "the recording is shorter than the provider accepts",
  insufficient_balance: "the account is out of credit",
  invoicing_limit_exceeded: "the account has reached its invoicing limit",
  custom_vocabulary: "the provider rejected the custom vocabulary",
};

export function revaiFailureMessage(failure: unknown): string {
  const known = typeof failure === "string" && Object.hasOwn(FAILURE_MESSAGES, failure) ? FAILURE_MESSAGES[failure] : undefined;
  return known ?? "the provider reported an error for this audio";
}

const TranscriptElement = z
  .object({
    type: z.string(),
    value: z.string().optional(),
    ts: z.number().nullish(),
    end_ts: z.number().nullish(),
  })
  .passthrough();

const Transcript = z
  .object({
    monologues: z
      .array(
        z
          .object({
            speaker: z.union([z.string(), z.number()]).nullish(),
            elements: z.array(TranscriptElement).optional(),
          })
          .passthrough(),
      )
      .optional(),
  })
  .passthrough();

export interface RevAILimits {
  pollIntervalMs?: number;
  /** Give up after this long; long recordings take a while to process. */
  timeoutMs?: number;
}

/** Opening brackets, quotes, Spanish inverted marks and currency symbols that belong on the word after them. */
const TRAILING_OPEN_PUNCT = /([\p{Ps}\p{Pi}¿¡\p{Sc}]+)$/u;

/**
 * Split the punctuation between two elements into the part that closes the
 * element before it and the part that opens the element after it. After a
 * space everything opens the next word; without one only a run of opening
 * marks does. Whitespace is dropped: the closing part is glued to the word
 * before, so punctuation never becomes a word of its own.
 */
function splitPunctuation(pending: string): { closing: string; opening: string } {
  const lastSpace = pending.search(/\s\S*$/);
  if (lastSpace >= 0) {
    return { closing: pending.slice(0, lastSpace).replace(/\s+/g, ""), opening: pending.slice(lastSpace + 1) };
  }
  const open = TRAILING_OPEN_PUNCT.exec(pending);
  return open ? { closing: pending.slice(0, open.index), opening: open[1] } : { closing: pending, opening: "" };
}

function extractWords(monologues: z.infer<typeof Transcript>["monologues"], diarize = false): TimedWord[] {
  const words: TimedWord[] = [];
  for (const monologue of monologues ?? []) {
    const speaker = speakerField(monologue.speaker, diarize);
    // The word the pending punctuation follows, if the element before it was a word.
    let afterWord: TimedWord | undefined;
    let pending = "";
    let seenElement = false;
    for (const el of monologue.elements ?? []) {
      if (el.type === "punct") {
        if (typeof el.value === "string") pending += el.value;
        continue;
      }
      if (
        el.type === "text" &&
        typeof el.value === "string" &&
        el.value.trim() !== "" &&
        typeof el.ts === "number" &&
        Number.isFinite(el.ts) &&
        typeof el.end_ts === "number" &&
        Number.isFinite(el.end_ts)
      ) {
        let prefix = "";
        if (afterWord) {
          const { closing, opening } = splitPunctuation(pending);
          afterWord.text += closing;
          prefix = opening;
        } else if (!seenElement) {
          // Punctuation before the monologue's first word opens it.
          prefix = pending.replace(/\s+/g, "");
        } else {
          // After an unknown element its closing punctuation goes with it.
          prefix = splitPunctuation(pending).opening;
        }
        const start = Math.max(0, el.ts);
        const word: TimedWord = { start, end: Math.max(el.end_ts, start), text: prefix + el.value, ...speaker };
        words.push(word);
        afterWord = word;
        seenElement = true;
        pending = "";
        continue;
      }
      // An unknown element (or a word without timing) is dropped with the punctuation that opens it.
      if (afterWord && pending) afterWord.text += splitPunctuation(pending).closing;
      pending = "";
      afterWord = undefined;
      seenElement = true;
    }
    if (afterWord && pending) afterWord.text += pending.replace(/\s+/g, "");
  }
  return words;
}

export async function transcribeRevAI(
  input: AudioInput,
  config: HostedProviderConfig & { diarize?: boolean },
  limits: RevAILimits = {},
): Promise<EngineOutput> {
  const provider = "revai";
  const base = config.baseUrl || REVAI_BASE_URL;
  const model = config.model?.trim() || undefined;
  const auth = { Authorization: `Bearer ${config.apiKey}` };
  const pollMs = limits.pollIntervalMs ?? 3000;
  const timeoutMs = limits.timeoutMs ?? 60 * 60 * 1000;
  let reported = 0;
  const report = (fraction: number) => {
    if (fraction > reported) {
      reported = fraction;
      input.onProgress?.(fraction);
    }
  };

  throwIfAborted(input.signal);
  const audio = await readFile(input.wavPath);
  const form = new FormData();
  form.append("media", new Blob([new Uint8Array(audio)], { type: "audio/wav" }), "audio.wav");
  if (model || config.language) {
    // Rev.ai expects the ISO 639-3 code for Mandarin.
    const language = config.language === "zh" ? "cmn" : config.language;
    form.append("options", JSON.stringify({ transcriber: model, language }));
  }

  const created = Job.safeParse(
    await requestJson(
      provider,
      joinUrl(base, "speechtotext/v1/jobs"),
      { method: "POST", headers: auth, body: form },
      input.signal,
      undefined,
      { onUploadProgress: uploadProgress(input.onProgress ? report : undefined, 0.2) },
    ),
  );
  if (!created.success) throw new ProviderError(provider, 200, "unexpected answer shape");
  report(0.2);

  const started = Date.now();
  let job = created.data;
  const jobUrl = joinUrl(base, `speechtotext/v1/jobs/${encodeURIComponent(job.id)}`);
  const clock = new AbortController();
  const timer = setTimeout(() => clock.abort(), timeoutMs);
  const pollSignal = input.signal ? AbortSignal.any([input.signal, clock.signal]) : clock.signal;
  const pollFailures = { count: 0 };
  try {
    while (job.status !== "transcribed") {
      if (job.status === "failed") throw new ProviderError(provider, undefined, revaiFailureMessage(job.failure));
      if (clock.signal.aborted || Date.now() - started >= timeoutMs) {
        throw new ProviderError(provider, undefined, "timed out waiting for the transcript");
      }
      try {
        await sleep(pollMs, pollSignal);
        const raw = await tryPollJson(provider, jobUrl, { headers: auth }, pollSignal, pollFailures);
        if (raw === null) continue;
        const next = Job.safeParse(raw);
        if (!next.success) throw new ProviderError(provider, 200, "unexpected answer shape");
        job = next.data;
      } catch (err) {
        if (clock.signal.aborted && !input.signal?.aborted) {
          throw new ProviderError(provider, undefined, "timed out waiting for the transcript");
        }
        throw err;
      }
      report(Math.min(0.95, 0.2 + (Date.now() - started) / Math.max(60_000, input.info.durationSec * 300)));
    }
  } finally {
    clearTimeout(timer);
  }

  const transcript = Transcript.safeParse(
    await requestJson(
      provider,
      joinUrl(base, `speechtotext/v1/jobs/${encodeURIComponent(job.id)}/transcript`),
      { headers: { ...auth, Accept: REVAI_TRANSCRIPT_ACCEPT } },
      input.signal,
    ),
  );
  if (!transcript.success) throw new ProviderError(provider, 200, "unexpected answer shape");

  // Rev.ai diarizes by default; retain its labels only when requested.
  const words = extractWords(transcript.data.monologues, config.diarize);
  report(1);
  return {
    segments: toTimeline(groupWordsForLanguage(words, config.language || job.language), input.info.durationSec),
    language: config.language ?? languageCode(job.language),
    engine: `revai${model ? `:${model}` : ""}`,
    gaps: [],
  };
}
