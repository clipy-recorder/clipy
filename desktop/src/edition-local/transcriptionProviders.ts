import type { TranscriptionKind } from "./settings-api";

/**
 * Providers that transcribe a recording with the user's own key, the audio
 * going to that provider. The same list in Clipy Local (Mac and Windows) and
 * in the official app's "Your own key" setting. Order: OpenRouter first,
 * because one OpenRouter key reaches many transcription models.
 */
export const TRANSCRIPTION_PROVIDERS: { kind: TranscriptionKind; name: string; host: string }[] = [
  { kind: "openrouter", name: "OpenRouter", host: "openrouter.ai" },
  { kind: "openai", name: "OpenAI", host: "api.openai.com" },
  { kind: "groq", name: "Groq", host: "api.groq.com" },
  { kind: "deepgram", name: "Deepgram", host: "api.deepgram.com" },
  { kind: "assemblyai", name: "AssemblyAI", host: "api.assemblyai.com" },
  { kind: "elevenlabs", name: "ElevenLabs", host: "api.elevenlabs.io" },
  { kind: "gemini", name: "Gemini", host: "generativelanguage.googleapis.com" },
];

export function transcriptionProvider(kind: TranscriptionKind) {
  return TRANSCRIPTION_PROVIDERS.find((p) => p.kind === kind) ?? null;
}
