/** Rev.ai async Speech-to-Text `/speechtotext/v1/jobs`: upload audio, poll until transcribed, and group words into segments. */
import { z } from "zod";
import { readFile } from "node:fs/promises";
import { throwIfAborted } from "../audio.js";
import { groupWordsForLanguage, toTimeline, type TimedWord } from "../chunking.js";
import type { HostedProviderConfig } from "../types.js";
import { languageCode, speakerField, type AudioInput, type EngineOutput } from "./common.js";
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

const OPENING_PUNCT = /[(\[{“‘「『（¿¡$€£¥]/u;
const CLOSING_PUNCT = /[)\]}”’」』）]/u;
const SENTENCE_PUNCT = /[,.!?…。！？;:]/u;

function extractWords(monologues: z.infer<typeof Transcript>["monologues"], diarize = false): TimedWord[] {
  const words: TimedWord[] = [];
  for (const monologue of monologues ?? []) {
    const monologueWords: TimedWord[] = [];
    let prefix = "";
    let separator: string | undefined;
    for (const el of monologue.elements ?? []) {
      if (el.type === "text") {
        if (
          typeof el.value === "string" &&
          el.value.trim() !== "" &&
          typeof el.ts === "number" &&
          Number.isFinite(el.ts) &&
          typeof el.end_ts === "number" &&
          Number.isFinite(el.end_ts)
        ) {
          const start = Math.max(0, el.ts);
          const word: TimedWord = {
            start,
            end: Math.max(el.end_ts, start),
            text: prefix + el.value.trim(),
            ...speakerField(monologue.speaker, diarize),
          };
          const explicitSeparator = separator ?? (/^\s/.test(el.value) ? " " : prefix ? "" : undefined);
          if ((monologueWords.length || words.length) && explicitSeparator !== undefined) {
            word.separatorBefore = explicitSeparator;
          }
          monologueWords.push(word);
          prefix = "";
          separator = /\s$/.test(el.value) ? " " : undefined;
        }
      } else if (el.type === "punct" && typeof el.value === "string") {
        for (const char of el.value) {
          const previous = monologueWords[monologueWords.length - 1];
          if (/\s/u.test(char)) {
            separator = " ";
          } else if (OPENING_PUNCT.test(char)) {
            prefix += char;
          } else if (previous && !prefix &&
            (CLOSING_PUNCT.test(char) || SENTENCE_PUNCT.test(char) || separator === undefined)) {
            previous.text += char;
          } else {
            prefix += char;
          }
        }
      }
    }
    words.push(...monologueWords);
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
    ),
  );
  if (!created.success) throw new ProviderError(provider, 200, "unexpected answer shape");
  input.onProgress?.(0.2);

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
      input.onProgress?.(Math.min(0.95, 0.2 + (Date.now() - started) / Math.max(60_000, input.info.durationSec * 300)));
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
  input.onProgress?.(1);
  return {
    segments: toTimeline(groupWordsForLanguage(words, config.language || job.language), input.info.durationSec),
    language: config.language ?? languageCode(job.language),
    engine: `revai${model ? `:${model}` : ""}`,
    gaps: [],
  };
}
