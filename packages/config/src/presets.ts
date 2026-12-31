import { DEFAULT_OPENROUTER_MODEL, PROVIDER_BASE_URLS, type ModelProvider } from "@clipy/moments";
import { ConfigError } from "./errors.js";
import { isHttpUrl, type ModelPreset } from "./schema.js";

/** Default model per preset. Ollama, LM Studio and custom have none: the user picks what they run. */
export const DEFAULT_MODELS: Partial<Record<ModelPreset, string>> = {
  openrouter: DEFAULT_OPENROUTER_MODEL, // google/gemini-3.1-flash-lite, as the hosted planner uses
  openai: "gpt-6-luna",
  gemini: "gemini-2.5-flash",
  groq: "llama-3.3-70b-versatile",
};

/**
 * OpenAI models that OpenAI shuts down (14 January 2027 for the GPT-4o and
 * GPT-4.1 families, earlier for gpt-4o-2024-05-13), with their dated
 * snapshots. A config saved with one keeps working: on OpenAI's own endpoint
 * it is sent as the preset's default, OpenAI's named replacement. Same list as
 * `RETIRED_OPENAI_MODELS` in the desktop's clipy-local-moments crate.
 */
export const RETIRED_OPENAI_MODELS: ReadonlySet<string> = new Set([
  "gpt-4o",
  "gpt-4o-2024-05-13",
  "gpt-4o-2024-08-06",
  "gpt-4o-2024-11-20",
  "gpt-4o-mini",
  "gpt-4o-mini-2024-07-18",
  "gpt-4.1",
  "gpt-4.1-2025-04-14",
  "gpt-4.1-mini",
  "gpt-4.1-mini-2025-04-14",
]);

/** The model to send for a saved OpenAI model name: a retired one becomes the default, anything else is kept. */
export function currentOpenAIModel(model: string): string {
  return RETIRED_OPENAI_MODELS.has(model.trim().toLowerCase()) ? (DEFAULT_MODELS.openai as string) : model;
}

/** Presets that run on the user's machine and need no key. */
const LOCAL_PRESETS: ReadonlySet<ModelPreset> = new Set(["ollama", "lmstudio"]);

const PRESET_NAMES: Record<ModelPreset, string> = {
  openrouter: "OpenRouter",
  openai: "OpenAI",
  gemini: "Gemini",
  groq: "Groq",
  ollama: "Ollama",
  lmstudio: "LM Studio",
  custom: "A custom provider",
};

/** OpenAI-compatible transcription endpoints behind the `openai` and `groq` shorthands. */
export const TRANSCRIPTION_PRESETS = {
  openai: { baseUrl: "https://api.openai.com/v1", model: "whisper-1" },
  groq: { baseUrl: "https://api.groq.com/openai/v1", model: "whisper-large-v3-turbo" },
} as const;

/**
 * The ModelProvider for a preset. `baseUrl` replaces the preset's URL and is
 * required for `custom`. Throws a ConfigError when something the preset needs
 * is missing: a key for the hosted presets, a model name for Ollama, LM Studio
 * and custom.
 */
export function presetProvider(preset: ModelPreset, apiKey?: string, model?: string, baseUrl?: string): ModelProvider {
  const name = Object.hasOwn(PRESET_NAMES, preset) ? PRESET_NAMES[preset] : undefined;
  if (!name) throw new ConfigError(`Unknown model provider "${String(preset)}". Use one of ${Object.keys(PRESET_NAMES).join(", ")}.`);

  const url = baseUrl?.trim() || (preset === "custom" ? undefined : PROVIDER_BASE_URLS[preset]);
  if (!url) {
    throw new ConfigError(`${name} needs a base URL. Set CLIPY_MODEL_BASE_URL or "model.baseUrl" in the config file.`);
  }
  if (!isHttpUrl(url)) {
    throw new ConfigError(`The model base URL must be an http:// or https:// URL. Set CLIPY_MODEL_BASE_URL or "model.baseUrl" in the config file.`);
  }

  const key = apiKey?.trim() || undefined;
  if (!key && preset !== "custom" && !LOCAL_PRESETS.has(preset)) {
    throw new ConfigError(`${name} needs an API key. Set CLIPY_MODEL_API_KEY or "model.apiKey" in the config file.`);
  }

  const chosenModel = model?.trim() || DEFAULT_MODELS[preset];
  if (!chosenModel) {
    throw new ConfigError(
      `${name} needs a model name, for example the name of a model you have pulled or loaded. ` +
        `Set CLIPY_MODEL or "model.model" in the config file.`,
    );
  }

  // A retired OpenAI model saved in a config would fail once OpenAI shuts it
  // down. Only on OpenAI's own endpoint: a base URL that replaces it (a proxy,
  // Azure) may still serve that name.
  const onOpenAI = preset === "openai" && url.replace(/\/+$/, "") === PROVIDER_BASE_URLS.openai;
  const provider: ModelProvider = { baseUrl: url, model: onOpenAI ? currentOpenAIModel(chosenModel) : chosenModel };
  if (key) provider.apiKey = key;
  if (preset === "openrouter") provider.headers = { "HTTP-Referer": "https://clipy.online", "X-Title": "Clipy" };
  return provider;
}
