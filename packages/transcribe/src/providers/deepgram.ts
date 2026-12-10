/** Deepgram pre-recorded `/v1/listen`, with utterances for segment boundaries. */
import { z } from "zod";
import { readFile } from "node:fs/promises";
import type { HostedProviderConfig } from "../types.js";
import { joinUrl, ProviderError, requestJson } from "./http.js";
import { groupWordsForLanguage, joinWordsForLanguage, toTimeline, type RelativeSegment, type TimedWord } from "../chunking.js";
import { languageCode, speakerField, uploadProgress, type AudioInput, type EngineOutput } from "./common.js";

export const DEEPGRAM_BASE_URL = "https://api.deepgram.com";
export const DEEPGRAM_DEFAULT_MODEL = "nova-3";

const SpeakerId = z.union([z.number(), z.string()]).nullish();
const Word = z
  .object({ start: z.number(), end: z.number(), word: z.string(), punctuated_word: z.string().optional(), speaker: SpeakerId })
  .passthrough();
const Answer = z.object({
  metadata: z.object({ duration: z.number().optional(), request_id: z.string().optional() }).passthrough().nullish(),
  results: z
    .object({
      utterances: z
        .array(z.object({ start: z.number(), end: z.number(), transcript: z.string(), speaker: SpeakerId, words: z.array(Word).optional() }).passthrough())
        .nullish(),
      channels: z
        .array(
          z
            .object({
              detected_language: z.string().nullish(),
              languages: z.array(z.string()).nullish(),
              alternatives: z
                .array(z.object({ transcript: z.string().optional(), words: z.array(Word).optional(), languages: z.array(z.string()).nullish() }).passthrough())
                .optional(),
            })
            .passthrough(),
        )
        .optional(),
    })
    .passthrough(),
});

// Some Nova results put a space between every Japanese token even in the transcript, so a
// transcript that is only the words joined by spaces says nothing about where spaces belong.
function spacingTranscript(transcript: string | undefined, words: TimedWord[]): string | undefined {
  const text = transcript?.trim();
  return text && text !== words.map((w) => w.text).join(" ") ? text : undefined;
}

export interface DeepgramWord {
  start: number;
  end: number;
  /** punctuated_word when Deepgram sent one, else the bare word. */
  text: string;
  speaker?: string | number | null;
}

export interface DeepgramListenResult {
  words: DeepgramWord[];
  utterances: DeepgramWord[];
  language?: string;
  /** Audio duration Deepgram reports, in seconds (what pre-recorded usage is counted on). */
  durationSec?: number;
  requestId?: string;
}

export interface DeepgramListenRequest {
  apiKey: string;
  body: Uint8Array<ArrayBuffer>;
  contentType: string;
  /** Query parameters. Repeat a key (keyterm) by passing an array. */
  params: Record<string, string | string[]>;
  baseUrl?: string;
  signal?: AbortSignal;
}

/**
 * One pre-recorded `/v1/listen` call with caller-chosen params and body,
 * parsed into words, utterances and metadata. For callers that build their
 * own segments (Clipy's hosted worker); errors are ProviderError as usual.
 */
export async function deepgramListen(req: DeepgramListenRequest): Promise<DeepgramListenResult> {
  const provider = "deepgram";
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(req.params)) {
    for (const v of Array.isArray(value) ? value : [value]) query.append(key, v);
  }
  const url = `${joinUrl(req.baseUrl || DEEPGRAM_BASE_URL, "v1/listen")}?${query}`;
  const raw = await requestJson(
    provider,
    url,
    { method: "POST", headers: { Authorization: `Token ${req.apiKey}`, "Content-Type": req.contentType }, body: req.body },
    req.signal,
  );
  return parseDeepgramAnswer(raw);
}

/** Parse a pre-recorded `/v1/listen` answer already read as JSON. Throws ProviderError on a bad shape. */
export function parseDeepgramAnswer(raw: unknown): DeepgramListenResult {
  const parsed = Answer.safeParse(raw);
  if (!parsed.success) throw new ProviderError("deepgram", 200, "unexpected answer shape");
  const channel = parsed.data.results.channels?.[0];
  return {
    words: (channel?.alternatives?.[0]?.words ?? []).map((w) => ({ start: w.start, end: w.end, text: w.punctuated_word ?? w.word, speaker: w.speaker })),
    utterances: (parsed.data.results.utterances ?? []).map((u) => ({ start: u.start, end: u.end, text: u.transcript, speaker: u.speaker })),
    // language=multi reports no detected_language; it lists the languages it
    // heard instead, the one with the most words first.
    language: channel?.detected_language ?? channel?.alternatives?.[0]?.languages?.[0] ?? channel?.languages?.[0] ?? undefined,
    durationSec: parsed.data.metadata?.duration,
    requestId: parsed.data.metadata?.request_id,
  };
}

export async function transcribeDeepgram(
  input: AudioInput,
  config: HostedProviderConfig & { diarize?: boolean },
): Promise<EngineOutput> {
  const provider = "deepgram";
  const model = config.model || DEEPGRAM_DEFAULT_MODEL;
  const params = new URLSearchParams({
    model,
    smart_format: "true",
    punctuate: "true",
    utterances: "true",
  });
  if (config.language) params.set("language", config.language);
  else params.set("detect_language", "true");
  if (config.diarize) params.set("diarize", "true");
  const url = `${joinUrl(config.baseUrl || DEEPGRAM_BASE_URL, "v1/listen")}?${params}`;
  const audio = await readFile(input.wavPath);
  const raw = await requestJson(
    provider,
    url,
    { method: "POST", headers: { Authorization: `Token ${config.apiKey}`, "Content-Type": "audio/wav" }, body: new Uint8Array(audio) },
    input.signal,
    undefined,
    { onUploadProgress: uploadProgress(input.onProgress, 0.9) },
  );
  const parsed = Answer.safeParse(raw);
  if (!parsed.success) throw new ProviderError(provider, 200, "unexpected answer shape");
  const channel = parsed.data.results.channels?.[0];
  const language = config.language || channel?.detected_language;
  let segments: RelativeSegment[];
  const utterances = parsed.data.results.utterances;
  if (utterances && utterances.length > 0) {
    segments = utterances.map((u) => {
      const words = u.words?.map((w) => ({ start: w.start, end: w.end, text: w.punctuated_word ?? w.word }));
      return {
        start: u.start,
        end: u.end,
        text: (words && joinWordsForLanguage(words, language, spacingTranscript(u.transcript, words))) ?? u.transcript,
        ...speakerField(u.speaker, config.diarize),
        ...(words ? { words } : {}),
      };
    });
  } else {
    const alternative = channel?.alternatives?.[0];
    const words = (alternative?.words ?? []).map((w) => ({
      start: w.start,
      end: w.end,
      text: w.punctuated_word ?? w.word,
      ...speakerField(w.speaker, config.diarize),
    }));
    segments = groupWordsForLanguage(words, language, spacingTranscript(alternative?.transcript, words));
  }
  input.onProgress?.(1);
  return {
    segments: toTimeline(segments, input.info.durationSec),
    language: config.language ?? languageCode(channel?.detected_language),
    engine: `deepgram:${model}`,
    gaps: [],
  };
}
