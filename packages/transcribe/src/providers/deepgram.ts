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
              alternatives: z.array(z.object({ transcript: z.string().optional(), words: z.array(Word).optional() }).passthrough()).optional(),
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
