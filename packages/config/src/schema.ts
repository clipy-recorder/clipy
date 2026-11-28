import { z } from "zod";

export const MODEL_PRESETS = ["openrouter", "openai", "gemini", "groq", "ollama", "lmstudio", "custom"] as const;
export type ModelPreset = (typeof MODEL_PRESETS)[number];

export const LOCAL_TRANSCRIPTION_MODELS = ["english-fast", "multilingual"] as const;
export type LocalTranscriptionModel = (typeof LOCAL_TRANSCRIPTION_MODELS)[number];

/** Hosted transcription services that take only a key (and optionally a model). */
export const KEYED_TRANSCRIPTION_KINDS = ["deepgram", "assemblyai", "elevenlabs", "gemini"] as const;

/** Every value `transcription.kind` and `CLIPY_TRANSCRIBE` accept. */
export const TRANSCRIPTION_KINDS = [
  "none",
  "local",
  "openai",
  "groq",
  "openai-compatible",
  ...KEYED_TRANSCRIPTION_KINDS,
] as const;
export type StoredTranscriptionKind = (typeof TRANSCRIPTION_KINDS)[number];

/** The model provider as saved in the file. */
export interface StoredModel {
  /** Which provider. `custom` is any other OpenAI-compatible endpoint. */
  preset: ModelPreset;
  /** Required for openrouter, openai, gemini and groq. */
  apiKey?: string;
  /** Defaults per preset; required for ollama, lmstudio and custom. */
  model?: string;
  /** Required for custom. For a preset, replaces its URL (for example Ollama on another host). */
  baseUrl?: string;
}

/**
 * Transcription as saved in the file. `openai` and `groq` are shorthands for
 * their OpenAI-compatible endpoints and default models.
 */
export type StoredTranscription =
  | { kind: "none" }
  | { kind: "local"; model?: LocalTranscriptionModel }
  | { kind: "openai" | "groq"; apiKey: string; model?: string }
  | { kind: "openai-compatible"; baseUrl: string; apiKey?: string; model: string }
  | { kind: (typeof KEYED_TRANSCRIPTION_KINDS)[number]; apiKey: string; model?: string };

/**
 * The settings file (`config.json`, mode 0600). Every field is optional; a
 * missing file means all defaults. Example:
 *
 * ```json
 * {
 *   "$schema": "https://raw.githubusercontent.com/clipy-recorder/clipy/main/packages/config/config.schema.json",
 *   "version": 1,
 *   "model": { "preset": "openrouter", "apiKey": "sk-or-..." },
 *   "transcription": { "kind": "local", "model": "english-fast" }
 * }
 * ```
 *
 * - `model`: the provider that reads the transcript for spoken cues. Absent or
 *   null means rules only, and nothing leaves the machine.
 * - `transcription`: how recordings are transcribed. Defaults to the local
 *   "English, fast" model.
 *
 * Unknown top-level keys are kept, so a newer version's settings survive a
 * save from an older one. Inside `model` and `transcription` unknown keys are
 * errors, which catches typos such as `apikey`.
 *
 * Editors validate the file and complete its keys from `config.schema.json`,
 * generated from `storedConfigSchema` (`pnpm --filter @clipy/local-config run
 * schema`). A `"$schema"` key pointing at it, as above, is enough for VS Code,
 * JetBrains IDEs and any editor using a JSON language server; it is an unknown
 * top-level key, so it is kept when settings are saved.
 */
export interface StoredConfig {
  version?: 1;
  model?: StoredModel | null;
  transcription?: StoredTranscription;
}

const HTTP_URL_MESSAGE = "must be an http:// or https:// URL";

export function isHttpUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:";
  } catch {
    return false;
  }
}

/*
 * `.meta()` only feeds the generated JSON Schema (config.schema.json); parsing
 * ignores it. The parser trims strings and checks URLs with a refinement, which
 * JSON Schema cannot express, so each such string also carries a `pattern` that
 * is never stricter than the parser: an editor never flags a value Clipy accepts.
 */
/** Some character that is not whitespace: what `trim()` then `min(1)` require. */
export const NON_EMPTY_PATTERN = String.raw`\S`;
/** Starts with http: or https:, in any case, after leading whitespace. `new URL` checks the rest. */
export const HTTP_URL_PATTERN = String.raw`^\s*[Hh][Tt][Tt][Pp][Ss]?:`;

const described = (description?: string) => (description ? { description } : {});
const nonEmpty = (description?: string) =>
  z.string().trim().min(1, "must not be empty").meta({ pattern: NON_EMPTY_PATTERN, ...described(description) });
const httpUrl = (description?: string) =>
  z.string().trim().refine(isHttpUrl, HTTP_URL_MESSAGE).meta({ pattern: HTTP_URL_PATTERN, ...described(description) });

const storedModelSchema = z.strictObject({
  preset: z.enum(MODEL_PRESETS).meta({ description: "Which provider. `custom` is any other OpenAI-compatible endpoint." }),
  apiKey: nonEmpty("Required for openrouter, openai, gemini and groq.").optional(),
  model: nonEmpty("Defaults per preset; required for ollama, lmstudio and custom.").optional(),
  baseUrl: httpUrl("Required for custom. For a preset, replaces its URL (for example Ollama on another host).").optional(),
});

const storedTranscriptionSchema = z
  .discriminatedUnion("kind", [
    z.strictObject({ kind: z.literal("none") }).meta({ description: "Recordings are not transcribed." }),
    z
      .strictObject({ kind: z.literal("local"), model: z.enum(LOCAL_TRANSCRIPTION_MODELS).optional() })
      .meta({ description: "On this machine. `english-fast` (the default) or `multilingual`." }),
    z
      .strictObject({ kind: z.enum(["openai", "groq"]), apiKey: nonEmpty(), model: nonEmpty("Defaults per service.").optional() })
      .meta({ description: "OpenAI or Groq with your key, at their usual endpoint." }),
    z
      .strictObject({
        kind: z.literal("openai-compatible"),
        baseUrl: httpUrl("The endpoint's base URL."),
        apiKey: nonEmpty().optional(),
        model: nonEmpty(),
      })
      .meta({ description: "Any other OpenAI-compatible transcription endpoint." }),
    z
      .strictObject({ kind: z.enum(KEYED_TRANSCRIPTION_KINDS), apiKey: nonEmpty(), model: nonEmpty("Defaults per service.").optional() })
      .meta({ description: "A hosted service that needs only your key." }),
  ])
  .meta({ description: 'How recordings are transcribed. Defaults to the local "English, fast" model.' });

export const storedConfigSchema = z.looseObject({
  version: z.literal(1).optional(),
  model: storedModelSchema
    .nullable()
    .meta({ description: "The provider that reads the transcript for spoken cues. Absent or null means rules only, and nothing leaves the machine." })
    .optional(),
  transcription: storedTranscriptionSchema.optional(),
});

/**
 * One line per problem, naming the field. Zod issues here never carry the
 * input value, so a key in the file cannot end up in the message.
 */
export function describeIssues(error: z.ZodError): string {
  return error.issues
    .slice(0, 5)
    .map((issue) => {
      const path = issue.path.map(String);
      let message = issue.message;
      if (issue.code === "invalid_union" && "discriminator" in issue && typeof issue.discriminator === "string") {
        if (path[path.length - 1] !== issue.discriminator) path.push(issue.discriminator);
        message = `must be one of ${TRANSCRIPTION_KINDS.join(", ")}`;
      }
      const field = path.length ? `"${path.join(".")}"` : "the file";
      return path.length ? `${field}: ${message}` : `${field} must contain a JSON object`;
    })
    .join("; ");
}
