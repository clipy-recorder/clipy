/**
 * Groq `/openai/v1/audio/transcriptions`: OpenAI-compatible endpoint, so this
 * is a thin wrapper that sets the right base URL and default model and
 * delegates to transcribeOpenAICompatible. Audio goes to Groq under their
 * terms of service when this provider is used.
 */
import { ProviderError, joinUrl } from "./http.js";
import { transcribeOpenAICompatible } from "./openai.js";
import type { AudioInput, EngineOutput } from "./common.js";

export const GROQ_BASE_URL = "https://api.groq.com/openai/v1";
export const GROQ_DEFAULT_MODEL = "whisper-large-v3-turbo";

export async function transcribeGroq(
  input: AudioInput,
  config: { apiKey: string; model?: string; baseUrl?: string },
): Promise<EngineOutput> {
  const model = config.model ?? GROQ_DEFAULT_MODEL;
  const baseUrl = config.baseUrl ?? GROQ_BASE_URL;
  // Groq's upload limit is 25 MB, same as OpenAI's; the default in
  // transcribeOpenAICompatible already enforces that cap.
  try {
    const out = await transcribeOpenAICompatible(input, {
      baseUrl: joinUrl(baseUrl, "/"),
      apiKey: config.apiKey,
      model,
    });
    // Re-label the engine string so callers can tell Groq apart from a generic
    // openai-compatible endpoint (e.g. "groq:whisper-large-v3-turbo").
    return { ...out, engine: `groq:${model}` };
  } catch (err) {
    if (err instanceof ProviderError) {
      throw new ProviderError("groq", err.status);
    }
    throw err;
  }
}
