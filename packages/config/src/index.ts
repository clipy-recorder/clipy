/**
 * @clipy/local-config: the local edition's settings. Which model provider (if
 * any) reads the transcript for spoken cues, and how recordings are
 * transcribed.
 *
 * Settings come from a JSON file (see `configPath` and `StoredConfig`), and
 * env vars override the file:
 *
 * | Env var | Overrides |
 * |---|---|
 * | `CLIPY_MODEL_PROVIDER` | `model.preset` (openrouter, openai, gemini, groq, ollama, lmstudio, custom) |
 * | `CLIPY_MODEL_BASE_URL` | `model.baseUrl` |
 * | `CLIPY_MODEL_API_KEY` | `model.apiKey` |
 * | `CLIPY_MODEL` | `model.model` |
 * | `CLIPY_TRANSCRIBE` | `transcription.kind` |
 * | `CLIPY_TRANSCRIBE_API_KEY` | `transcription.apiKey` |
 * | `CLIPY_TRANSCRIBE_MODEL` | `transcription.model` |
 * | `CLIPY_TRANSCRIBE_BASE_URL` | `transcription.baseUrl` (OpenAI-compatible only) |
 * | `CLIPY_LOCAL_CONFIG` | the file's path |
 *
 * A key saved in the file is only ever sent to the endpoint it was saved for.
 * When an env var switches to another provider, the saved key and model are
 * dropped; when it only moves the base URL, the saved key is dropped and the
 * model name is kept.
 *
 * Nothing here prints or logs, and error messages never contain a key.
 * Telemetry is always off in this edition.
 */
import { randomBytes } from "node:crypto";
import { chmodSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { PROVIDER_BASE_URLS, type ModelProvider } from "@clipy/moments";
import { ConfigError } from "./errors.js";
import { configPath, envValue } from "./paths.js";
import { presetProvider, TRANSCRIPTION_PRESETS } from "./presets.js";
import {
  describeIssues,
  KEYED_TRANSCRIPTION_KINDS,
  LOCAL_TRANSCRIPTION_MODELS,
  MODEL_PRESETS,
  storedConfigSchema,
  TRANSCRIPTION_KINDS,
  type LocalTranscriptionModel,
  type ModelPreset,
  type StoredConfig,
  type StoredModel,
  type StoredTranscription,
  type StoredTranscriptionKind,
} from "./schema.js";

export { ConfigError } from "./errors.js";
export { configPath } from "./paths.js";
export { DEFAULT_MODELS, presetProvider, TRANSCRIPTION_PRESETS } from "./presets.js";
export {
  LOCAL_TRANSCRIPTION_MODELS,
  MODEL_PRESETS,
  TRANSCRIPTION_KINDS,
  type LocalTranscriptionModel,
  type ModelPreset,
  type StoredConfig,
  type StoredModel,
  type StoredTranscription,
  type StoredTranscriptionKind,
} from "./schema.js";
export type { ModelProvider } from "@clipy/moments";

/** How recordings are transcribed, resolved and ready to use. */
export type TranscriptionConfig =
  | { kind: "none" }
  | { kind: "local"; model: LocalTranscriptionModel }
  /** OpenAI, Groq or another OpenAI-compatible `/audio/transcriptions` endpoint. apiKey is "" when the server needs none. */
  | { kind: "openai-compatible"; baseUrl: string; apiKey: string; model: string }
  | { kind: (typeof KEYED_TRANSCRIPTION_KINDS)[number]; apiKey: string; model?: string };

export interface LocalConfig {
  /** null: rules only, nothing leaves the machine. */
  model: ModelProvider | null;
  modelPreset: ModelPreset | null;
  transcription: TranscriptionConfig;
  /** Always false in the local edition. */
  telemetry: false;
}

/** The default when nothing is configured: the local "English, fast" model, on every platform. */
export const DEFAULT_TRANSCRIPTION: StoredTranscription = { kind: "local", model: "english-fast" };

type StoredFile = StoredConfig & Record<string, unknown>;

/** Character offset to "line L, column C", for a JSON error that must not quote the file. */
function lineAndColumn(text: string, offset: number): string {
  const before = text.slice(0, offset).split("\n");
  return `line ${before.length}, column ${before[before.length - 1].length + 1}`;
}

function findJsonErrorPosition(text: string): number | undefined {
  let index = text.charCodeAt(0) === 0xfeff ? 1 : 0;
  let errorPosition: number | undefined;
  const fail = (position = index) => {
    errorPosition = position;
    return false;
  };
  const whitespace = () => {
    while (text[index] === " " || text[index] === "\t" || text[index] === "\n" || text[index] === "\r") index++;
  };
  const string = (): boolean => {
    if (text[index] !== '"') return fail();
    index++;
    while (index < text.length) {
      const code = text.charCodeAt(index);
      if (code === 0x22) {
        index++;
        return true;
      }
      if (code < 0x20) return fail();
      if (code === 0x5c) {
        index++;
        const escaped = text[index];
        if (escaped === "u") {
          for (let digit = 1; digit <= 4; digit++) {
            if (!/[0-9a-f]/i.test(text[index + digit] ?? "")) return fail(index + digit);
          }
          index += 5;
        } else if (escaped === '"' || escaped === "\\" || escaped === "/" || (escaped !== undefined && "bfnrt".includes(escaped))) {
          index++;
        } else {
          return fail(index);
        }
      } else {
        index++;
      }
    }
    return fail(text.length);
  };
  const value = (): boolean => {
    const character = text[index];
    if (character === '"') return string();
    if (character === "{") {
      index++;
      whitespace();
      if (text[index] === "}") {
        index++;
        return true;
      }
      while (true) {
        if (!string()) return false;
        whitespace();
        if (text[index] !== ":") return fail();
        index++;
        whitespace();
        if (!value()) return false;
        whitespace();
        if (text[index] === "}") {
          index++;
          return true;
        }
        if (text[index] !== ",") return fail();
        index++;
        whitespace();
      }
    }
    if (character === "[") {
      index++;
      whitespace();
      if (text[index] === "]") {
        index++;
        return true;
      }
      while (true) {
        if (!value()) return false;
        whitespace();
        if (text[index] === "]") {
          index++;
          return true;
        }
        if (text[index] !== ",") return fail();
        index++;
        whitespace();
      }
    }
    if (character === "t" || character === "f" || character === "n") {
      const literal = character === "t" ? "true" : character === "f" ? "false" : "null";
      for (const expected of literal) {
        if (text[index] !== expected) return fail();
        index++;
      }
      return true;
    }
    if (character === "-" || (character >= "0" && character <= "9")) {
      if (text[index] === "-") index++;
      if (text[index] === "0") {
        index++;
      } else if (text[index] >= "1" && text[index] <= "9") {
        while (text[index] >= "0" && text[index] <= "9") index++;
      } else {
        return fail();
      }
      if (text[index] === ".") {
        index++;
        if (!(text[index] >= "0" && text[index] <= "9")) return fail();
        while (text[index] >= "0" && text[index] <= "9") index++;
      }
      if (text[index] === "e" || text[index] === "E") {
        index++;
        if (text[index] === "+" || text[index] === "-") index++;
        if (!(text[index] >= "0" && text[index] <= "9")) return fail();
        while (text[index] >= "0" && text[index] <= "9") index++;
      }
      return true;
    }
    return fail();
  };

  whitespace();
  if (!value()) return errorPosition;
  whitespace();
  return index === text.length ? undefined : index;
}

/** The file as saved, validated. A missing file is an empty config. */
function readStored(path: string): StoredFile {
  let text: string;
  try {
    text = readFileSync(path, "utf8");
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code === "ENOENT") return {};
    throw new ConfigError(`Cannot read the config file ${path} (${code ?? "unknown error"}).`);
  }
  if (!text.trim()) return {};

  let raw: unknown;
  const jsonText = text.charCodeAt(0) === 0xfeff ? text.slice(1) : text;
  try {
    raw = JSON.parse(jsonText);
  } catch (error) {
    // V8's message can quote part of the file, which may hold a key. Keep only the position.
    const position = /position (\d+)/.exec(String((error as Error).message))?.[1];
    const offset = position === undefined ? findJsonErrorPosition(text) : Number(position) + (jsonText === text ? 0 : 1);
    const where = offset === undefined ? "" : ` at ${lineAndColumn(text, offset)}`;
    throw new ConfigError(`The config file ${path} is not valid JSON${where}.`);
  }
  const parsed = storedConfigSchema.safeParse(raw);
  if (!parsed.success) {
    throw new ConfigError(`The config file ${path} has an invalid setting: ${describeIssues(parsed.error)}.`);
  }
  return parsed.data as StoredFile;
}

function sameUrl(a: string | undefined, b: string | undefined): boolean {
  const norm = (u: string | undefined) => u?.trim().replace(/\/+$/, "");
  return norm(a) === norm(b);
}

function oneOf<T extends string>(values: readonly T[], value: string, envName: string): T {
  if ((values as readonly string[]).includes(value)) return value as T;
  throw new ConfigError(`${envName} must be one of ${values.join(", ")}.`);
}

function withPath(error: unknown, path: string): never {
  if (error instanceof ConfigError) throw new ConfigError(`${error.message} (config file: ${path})`);
  throw error;
}

function resolveModel(stored: StoredModel | null | undefined, env: NodeJS.ProcessEnv, path: string) {
  const envPreset = envValue(env, "CLIPY_MODEL_PROVIDER");
  const envBase = envValue(env, "CLIPY_MODEL_BASE_URL");
  const envKey = envValue(env, "CLIPY_MODEL_API_KEY");
  const envModel = envValue(env, "CLIPY_MODEL");

  let draft: Partial<StoredModel> = stored ? { ...stored } : {};
  if (envPreset) {
    const preset = oneOf(MODEL_PRESETS, envPreset, "CLIPY_MODEL_PROVIDER");
    if (preset !== draft.preset) draft = { preset };
  }
  if (envBase) {
    // A different endpoint never inherits the saved key. The model name is kept.
    const savedBase = draft.baseUrl ?? (draft.preset && draft.preset !== "custom" ? PROVIDER_BASE_URLS[draft.preset] : undefined);
    if (!sameUrl(envBase, savedBase)) draft = { preset: draft.preset ?? "custom", model: draft.model };
    draft.baseUrl = envBase;
  }
  // A key or model name alone picks the default provider, OpenRouter.
  if (!draft.preset && (envKey || envModel)) draft = { preset: "openrouter" };
  if (envKey) draft.apiKey = envKey;
  if (envModel) draft.model = envModel;

  if (!draft.preset) return { model: null, modelPreset: null };
  try {
    return { model: presetProvider(draft.preset, draft.apiKey, draft.model, draft.baseUrl), modelPreset: draft.preset };
  } catch (error) {
    return withPath(error, path);
  }
}

/** Where an OpenAI-compatible transcription draft would send audio, if anywhere. */
function transcriptionBase(draft: { kind?: StoredTranscriptionKind; baseUrl?: string }): string | undefined {
  if (draft.kind === "openai" || draft.kind === "groq") return TRANSCRIPTION_PRESETS[draft.kind].baseUrl;
  if (draft.kind === "openai-compatible") return draft.baseUrl;
  return undefined;
}

function resolveTranscription(stored: StoredTranscription | undefined, env: NodeJS.ProcessEnv, path: string): TranscriptionConfig {
  const envKind = envValue(env, "CLIPY_TRANSCRIBE");
  const envKey = envValue(env, "CLIPY_TRANSCRIBE_API_KEY");
  const envModel = envValue(env, "CLIPY_TRANSCRIBE_MODEL");
  const envBase = envValue(env, "CLIPY_TRANSCRIBE_BASE_URL");

  type Draft = { kind: StoredTranscriptionKind; apiKey?: string; model?: string; baseUrl?: string };
  let draft: Draft = { ...(stored ?? DEFAULT_TRANSCRIPTION) };
  if (envKind) {
    const kind = oneOf(TRANSCRIPTION_KINDS, envKind, "CLIPY_TRANSCRIBE");
    if (kind !== draft.kind) draft = { kind };
  }
  if (envBase) {
    if (envKind && !["openai", "groq", "openai-compatible"].includes(envKind)) {
      throw new ConfigError(`CLIPY_TRANSCRIBE_BASE_URL only applies to OpenAI-compatible transcription, not ${envKind}.`);
    }
    // A different endpoint never inherits the saved key. The model name is kept.
    const model = draft.model ?? defaultTranscriptionModel(draft.kind);
    draft = sameUrl(envBase, transcriptionBase(draft))
      ? { kind: "openai-compatible", baseUrl: envBase, apiKey: draft.apiKey, model }
      : { kind: "openai-compatible", baseUrl: envBase, model: draft.model };
  }
  if (envKey) draft.apiKey = envKey;
  if (envModel) draft.model = envModel;

  const needKey = (who: string) =>
    new ConfigError(
      `Transcription with ${who} needs an API key. Set CLIPY_TRANSCRIBE_API_KEY or "transcription.apiKey" (config file: ${path}).`,
    );

  switch (draft.kind) {
    case "none":
      return { kind: "none" };
    case "local": {
      const model = draft.model ?? "english-fast";
      if (!(LOCAL_TRANSCRIPTION_MODELS as readonly string[]).includes(model)) {
        throw new ConfigError(
          `The local transcription model must be one of ${LOCAL_TRANSCRIPTION_MODELS.join(", ")} (CLIPY_TRANSCRIBE_MODEL or "transcription.model", config file: ${path}).`,
        );
      }
      return { kind: "local", model: model as LocalTranscriptionModel };
    }
    case "openai":
    case "groq": {
      if (!draft.apiKey) throw needKey(draft.kind === "openai" ? "OpenAI" : "Groq");
      const preset = TRANSCRIPTION_PRESETS[draft.kind];
      return { kind: "openai-compatible", baseUrl: preset.baseUrl, apiKey: draft.apiKey, model: draft.model ?? preset.model };
    }
    case "openai-compatible": {
      if (!draft.baseUrl) {
        throw new ConfigError(
          `OpenAI-compatible transcription needs a base URL. Set CLIPY_TRANSCRIBE_BASE_URL or "transcription.baseUrl" (config file: ${path}).`,
        );
      }
      if (!draft.model) {
        throw new ConfigError(
          `OpenAI-compatible transcription needs a model name. Set CLIPY_TRANSCRIBE_MODEL or "transcription.model" (config file: ${path}).`,
        );
      }
      return { kind: "openai-compatible", baseUrl: draft.baseUrl, apiKey: draft.apiKey ?? "", model: draft.model };
    }
    default: {
      if (!draft.apiKey) throw needKey(draft.kind);
      return draft.model
        ? { kind: draft.kind, apiKey: draft.apiKey, model: draft.model }
        : { kind: draft.kind, apiKey: draft.apiKey };
    }
  }
}

function defaultTranscriptionModel(kind: StoredTranscriptionKind): string | undefined {
  return kind === "openai" || kind === "groq" ? TRANSCRIPTION_PRESETS[kind].model : undefined;
}

/**
 * The user's settings: the file at `configPath(env)` with env vars on top. A
 * missing file gives the defaults (rules only, local "English, fast"
 * transcription). Throws a ConfigError, safe to print, when the file is
 * malformed or a provider is missing something it needs.
 */
export function loadConfig(env: NodeJS.ProcessEnv = process.env): LocalConfig {
  const path = configPath(env);
  const stored = readStored(path);
  const { model, modelPreset } = resolveModel(stored.model, env, path);
  return { model, modelPreset, transcription: resolveTranscription(stored.transcription, env, path), telemetry: false };
}

/**
 * Update the settings file. Each top-level field in `patch` replaces the saved
 * one whole (`model: null` clears the provider); fields left out, or
 * undefined, are kept. Creates the directory if needed and writes the file
 * with mode 0600, replacing it in one step so a crash never leaves half a
 * file. Env vars are not written. Refuses to overwrite a malformed file.
 */
export function saveConfig(patch: Partial<StoredConfig>, env: NodeJS.ProcessEnv = process.env): void {
  const path = configPath(env);
  const next: StoredFile = { ...readStored(path), version: 1 };
  for (const [key, value] of Object.entries(patch)) {
    if (value !== undefined) next[key] = value;
  }
  const parsed = storedConfigSchema.safeParse(next);
  if (!parsed.success) throw new ConfigError(`Cannot save settings: ${describeIssues(parsed.error)}.`);

  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  const temp = `${path}.${randomBytes(6).toString("hex")}.tmp`;
  try {
    writeFileSync(temp, `${JSON.stringify(parsed.data, null, 2)}\n`, { mode: 0o600 });
    chmodSync(temp, 0o600);
    renameSync(temp, path);
  } catch (error) {
    rmSync(temp, { force: true });
    const code = (error as NodeJS.ErrnoException).code;
    throw new ConfigError(`Cannot write the config file ${path} (${code ?? "unknown error"}).`);
  }
}
