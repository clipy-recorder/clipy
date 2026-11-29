/**
 * The model client the generated planner calls (`chatJSON`, `LLMError`), in
 * place of Clipy's server-side OpenRouter client. It talks to any
 * OpenAI-compatible chat completions endpoint: OpenRouter (default), OpenAI,
 * Google Gemini's OpenAI endpoint, Groq, Ollama, LM Studio, or a custom URL.
 *
 * With no provider configured the planner runs on rules only: `chatJSON`
 * answers "no spoken moments", so gestures, clicks and pointer rests are still
 * found and nothing leaves the machine.
 *
 * The provider is scoped to one `planMoments` call through AsyncLocalStorage,
 * not held in module state, so concurrent calls with different providers (or
 * one with a provider and one without) never see each other's settings. The
 * generated planner calls `chatJSON` without a provider argument; this is how
 * `chatJSON` finds the provider of the call it belongs to.
 */
import { AsyncLocalStorage } from "node:async_hooks";

export interface ModelProvider {
  /** Base URL up to and including `/v1` (or the provider's equivalent). */
  baseUrl: string;
  apiKey?: string;
  model: string;
  /** Extra headers, e.g. OpenRouter's HTTP-Referer / X-Title. */
  headers?: Record<string, string>;
}

/** Ready-made base URLs for the providers the CLI and app offer. */
export const PROVIDER_BASE_URLS = {
  openrouter: "https://openrouter.ai/api/v1",
  openai: "https://api.openai.com/v1",
  gemini: "https://generativelanguage.googleapis.com/v1beta/openai",
  groq: "https://api.groq.com/openai/v1",
  ollama: "http://127.0.0.1:11434/v1",
  lmstudio: "http://127.0.0.1:1234/v1",
} as const;

/** Same model the hosted endpoint uses, so results match when the key is OpenRouter. */
export const DEFAULT_OPENROUTER_MODEL = "google/gemini-3.1-flash-lite";

interface ProviderScope {
  provider: ModelProvider | null;
  /** Model answers `chatJSON` returned in this scope. */
  answers: number;
}

const providerScope = new AsyncLocalStorage<ProviderScope>();

/**
 * Run `fn` with `provider` as the model provider for every `chatJSON` call it
 * makes, including calls in promises and timers it starts. null means rules
 * only. Outside such a scope there is no provider.
 */
export async function withModelProvider<T>(provider: ModelProvider | null, fn: () => Promise<T>): Promise<T> {
  return (await runWithModelProvider(provider, fn)).result;
}

/**
 * Like `withModelProvider`, and also says how many model answers the scope
 * used, so a caller can tell "a model picked moments" apart from "a model was
 * configured but never asked" (an empty transcript skips it).
 */
export async function runWithModelProvider<T>(
  provider: ModelProvider | null,
  fn: () => Promise<T>,
): Promise<{ result: T; modelAnswers: number }> {
  const scope: ProviderScope = { provider, answers: 0 };
  const result = await providerScope.run(scope, fn);
  return { result, modelAnswers: scope.answers };
}

/** The provider of the current `withModelProvider` scope, or null. */
export function currentModelProvider(): ModelProvider | null {
  return providerScope.getStore()?.provider ?? null;
}

export class LLMError extends Error {
  readonly transient: boolean;
  readonly upstreamStatus: number | null;
  constructor(opts: { message: string; transient: boolean; upstreamStatus?: number | null }) {
    super(opts.message);
    this.name = "LLMError";
    this.transient = opts.transient;
    this.upstreamStatus = opts.upstreamStatus ?? null;
  }
}

export interface ChatMessage {
  role: "system" | "user" | "assistant";
  content: string;
}

export interface ChatOptions {
  /** Ignored: the configured provider's model wins. */
  model?: string;
  temperature?: number;
  maxTokens?: number;
  /** Hosted analytics only; ignored here. */
  trace?: unknown;
  signal?: AbortSignal;
  messages: ChatMessage[];
}

function stripCodeFence(text: string): string {
  const fenced = /^\s*```(?:json)?\s*([\s\S]*?)\s*```\s*$/i.exec(text);
  return fenced ? fenced[1] : text;
}

export async function chatJSON<T = unknown>(opts: ChatOptions): Promise<{ parsed: T; raw: { text: string } }> {
  const scope = providerScope.getStore();
  const provider = scope?.provider ?? null;
  if (!scope || !provider) {
    // Rules only. The planner's schema accepts an empty list.
    return { parsed: { moments: [] } as T, raw: { text: "" } };
  }
  const res = await fetch(`${provider.baseUrl.replace(/\/+$/, "")}/chat/completions`, {
    method: "POST",
    redirect: "error",
    signal: opts.signal,
    headers: {
      "Content-Type": "application/json",
      ...(provider.apiKey ? { Authorization: `Bearer ${provider.apiKey}` } : {}),
      ...provider.headers,
    },
    body: JSON.stringify({
      model: provider.model,
      messages: opts.messages,
      temperature: opts.temperature,
      max_tokens: opts.maxTokens,
      response_format: { type: "json_object" },
    }),
  });
  if (!res.ok) {
    // The body can echo the transcript, so it is not included in the message.
    throw new LLMError({
      message: `Model provider returned HTTP ${res.status}`,
      transient: res.status === 408 || res.status === 429 || res.status >= 500,
      upstreamStatus: res.status,
    });
  }
  let raw: string;
  try {
    raw = await readCapped(res, MAX_COMPLETION_BYTES);
  } catch (error) {
    // Too large, cancelled and timed out keep their own classification.
    const name = (error as Error).name;
    if (error instanceof LLMError || opts.signal?.aborted || name === "AbortError" || name === "TimeoutError") throw error;
    // The connection dropped mid-answer: fetch reports a bare TypeError, which the planner would not retry.
    throw new LLMError({ message: "Model provider answer was cut off", transient: true, upstreamStatus: res.status });
  }
  type Completion = {
    choices?: Array<{ message?: { content?: string | null } }>;
    system_fingerprint?: unknown;
    usage?: { prompt_tokens?: unknown };
  } | null;
  let body: Completion;
  try {
    body = JSON.parse(raw) as Completion;
  } catch {
    body = null;
  }
  // Before the content checks: a cut prompt still gets an answer, often valid JSON.
  await throwIfOllamaCutPrompt(provider, body, opts.signal);
  const text = body?.choices?.[0]?.message?.content;
  if (!text) {
    throw new LLMError({ message: MODEL_ERROR.noCompletion, transient: true, upstreamStatus: res.status });
  }
  let parsed: T;
  try {
    parsed = JSON.parse(stripCodeFence(text)) as T;
  } catch {
    throw new LLMError({ message: MODEL_ERROR.unparseable, transient: true, upstreamStatus: res.status });
  }
  scope.answers += 1;
  return { parsed, raw: { text } };
}

/** Largest chat completion read into memory; a moment list is a few KB. */
export const MAX_COMPLETION_BYTES = 2 * 1024 * 1024;

/**
 * Error messages for a model answer that cannot be used. The generated
 * planner's describePlannerError classifies errors by these prefixes, so keep
 * them in step with the replacements in scripts/sync-from-monorepo.mjs.
 */
export const MODEL_ERROR = {
  noCompletion: "Model provider returned no completion",
  unparseable: "Model provider JSON parse failed",
  tooLarge: "Model provider answer was too large",
  contextOverflow: "Model provider cut the prompt to fit its context window",
} as const;

/** Tokens Ollama keeps from the start of a prompt it cuts (its runner's --keep). */
const OLLAMA_KEEP_TOKENS = 4;

/**
 * Ollama's /v1 endpoint cannot be given a context size, and when a prompt
 * reaches the loaded model's window it keeps the first OLLAMA_KEEP_TOKENS
 * tokens and the last half of the rest, then answers 200 as if nothing
 * happened. The only trace in the answer is `usage.prompt_tokens` equal to
 * that cut size, so compare it with the window the server reports for the
 * model. Exact match only: if Ollama changes how it cuts, this stops firing
 * instead of raising false alarms.
 */
async function throwIfOllamaCutPrompt(
  provider: ModelProvider,
  body: { system_fingerprint?: unknown; usage?: { prompt_tokens?: unknown } } | null,
  signal: AbortSignal | undefined,
): Promise<void> {
  // Only Ollama marks its answers this way, so other providers never get here.
  if (body?.system_fingerprint !== "fp_ollama") return;
  const promptTokens = body.usage?.prompt_tokens;
  if (typeof promptTokens !== "number") return;
  const contextLength = await ollamaContextLength(provider, signal);
  if (contextLength === null) return;
  if (promptTokens !== OLLAMA_KEEP_TOKENS + Math.floor((contextLength - OLLAMA_KEEP_TOKENS) / 2)) return;
  throw new LLMError({
    // Numbers only: the transcript never goes into an error message.
    message:
      `${MODEL_ERROR.contextOverflow} (${contextLength} tokens), so the transcript did not fit. ` +
      `Set OLLAMA_CONTEXT_LENGTH higher (or raise the context length in the Ollama app's settings), ` +
      `restart Ollama and try again, or use a model with a larger context.`,
    // The same prompt is cut the same way on every attempt.
    transient: false,
    upstreamStatus: 200,
  });
}

/**
 * The context window Ollama loaded `provider.model` with, from /api/ps on the
 * same server as the configured base URL (it sends no transcript). null when
 * it cannot be learned, so the caller assumes nothing was cut.
 */
async function ollamaContextLength(provider: ModelProvider, signal: AbortSignal | undefined): Promise<number | null> {
  const base = provider.baseUrl.replace(/\/+$/, "");
  if (!base.endsWith("/v1")) return null;
  const names = new Set([provider.model, provider.model.includes(":") ? provider.model : `${provider.model}:latest`]);
  try {
    const res = await fetch(`${base.slice(0, -"/v1".length)}/api/ps`, {
      redirect: "error",
      signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(5000)]) : AbortSignal.timeout(5000),
      headers: {
        ...(provider.apiKey ? { Authorization: `Bearer ${provider.apiKey}` } : {}),
        ...provider.headers,
      },
    });
    if (!res.ok) return null;
    const ps = JSON.parse(await readCapped(res, MAX_COMPLETION_BYTES)) as {
      models?: Array<{ name?: unknown; model?: unknown; context_length?: unknown }>;
    };
    const loaded = ps?.models?.find((m) => names.has(m.name as string) || names.has(m.model as string));
    const length = loaded?.context_length;
    return typeof length === "number" && Number.isInteger(length) && length > OLLAMA_KEEP_TOKENS ? length : null;
  } catch (error) {
    // A cancelled call stays cancelled; anything else means "unknown".
    if (signal?.aborted) throw error;
    return null;
  }
}

async function readCapped(res: Response, maxBytes: number): Promise<string> {
  const tooLarge = () => new LLMError({ message: MODEL_ERROR.tooLarge, transient: false, upstreamStatus: res.status });
  const declared = Number(res.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > maxBytes) {
    await res.body?.cancel().catch(() => undefined);
    throw tooLarge();
  }
  if (!res.body) return "";
  const reader = res.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > maxBytes) {
      await reader.cancel().catch(() => undefined);
      throw tooLarge();
    }
    chunks.push(value);
  }
  return Buffer.concat(chunks, total).toString("utf8");
}
