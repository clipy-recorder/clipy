import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { CONFIG_SCHEMA_URL, configJsonSchema, configJsonSchemaText } from "../src/json-schema.js";
import { HTTP_URL_PATTERN, NON_EMPTY_PATTERN, storedConfigSchema } from "../src/schema.js";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8").replace(/\r\n/g, "\n");

type JsonSchema = boolean | { [keyword: string]: unknown };

const KEYWORDS = new Set([
  "$schema", "$id", "title", "description", // annotations
  "type", "const", "enum", "anyOf", "oneOf", "properties", "required", "additionalProperties", "minLength", "pattern",
]);

function typeOf(value: unknown): string {
  if (value === null) return "null";
  if (Array.isArray(value)) return "array";
  return typeof value;
}

/**
 * The draft-07 keywords config.schema.json uses, and no more. Any other keyword
 * throws, so if a Zod upgrade starts emitting one, this fails loudly instead of
 * passing documents it never checked.
 */
function errors(schema: JsonSchema, value: unknown, at = "$"): string[] {
  if (schema === true) return [];
  if (schema === false) return [`${at}: not allowed`];
  for (const keyword of Object.keys(schema)) {
    if (!KEYWORDS.has(keyword)) throw new Error(`the test validator does not know "${keyword}" (at ${at})`);
  }
  const out: string[] = [];
  const type = typeOf(value);
  if (schema.type !== undefined && schema.type !== type) return [`${at}: expected ${String(schema.type)}, got ${type}`];
  if ("const" in schema && JSON.stringify(schema.const) !== JSON.stringify(value)) out.push(`${at}: expected ${JSON.stringify(schema.const)}`);
  if (Array.isArray(schema.enum) && !schema.enum.includes(value)) out.push(`${at}: not one of ${schema.enum.join(", ")}`);
  if (typeof value === "string") {
    if (typeof schema.minLength === "number" && [...value].length < schema.minLength) out.push(`${at}: too short`);
    if (typeof schema.pattern === "string" && !new RegExp(schema.pattern, "u").test(value)) out.push(`${at}: does not match ${schema.pattern}`);
  }
  if (type === "object") {
    const object = value as Record<string, unknown>;
    const properties = (schema.properties ?? {}) as Record<string, JsonSchema>;
    for (const key of (schema.required ?? []) as string[]) if (!(key in object)) out.push(`${at}.${key}: required`);
    for (const [key, child] of Object.entries(object)) {
      const sub = key in properties ? properties[key] : ((schema.additionalProperties ?? true) as JsonSchema);
      out.push(...errors(sub, child, `${at}.${key}`));
    }
  }
  if (Array.isArray(schema.anyOf)) {
    const branches = (schema.anyOf as JsonSchema[]).map((branch) => errors(branch, value, at));
    if (!branches.some((e) => e.length === 0)) out.push(`${at}: matches none of anyOf (${branches.map((e) => e[0]).join(" | ")})`);
  }
  // Zod emits oneOf for a discriminated union: exactly one branch may match.
  if (Array.isArray(schema.oneOf)) {
    const branches = (schema.oneOf as JsonSchema[]).map((branch) => errors(branch, value, at));
    const matched = branches.filter((e) => e.length === 0).length;
    if (matched === 0) out.push(at + ": matches none of oneOf (" + branches.map((e) => e[0]).join(" | ") + ")");
    if (matched > 1) out.push(at + ": matches " + matched + " branches of oneOf, expected exactly 1");
  }
  return out;
}

const schema = configJsonSchema();
const jsonValid = (doc: unknown) => errors(schema, doc).length === 0;
const zodValid = (doc: unknown) => storedConfigSchema.safeParse(doc).success;

/** The JSON example in the StoredConfig doc comment, as written there. */
function docExample(): unknown {
  const block = /```json\n([\s\S]*?)\n\s*\*\s*```/.exec(read("../src/schema.ts"));
  if (!block) throw new Error("no ```json example in src/schema.ts");
  return JSON.parse(block[1].replace(/^\s*\* ?/gm, ""));
}

describe("config.schema.json", () => {
  it("is up to date with storedConfigSchema", () => {
    expect(
      read("../config.schema.json"),
      "config.schema.json is stale: run `pnpm --filter @clipy/local-config run schema` and commit the result",
    ).toBe(configJsonSchemaText());
  });

  it("accepts the StoredConfig doc example, which points editors at it", () => {
    const example = docExample();
    expect(errors(schema, example)).toEqual([]);
    expect(zodValid(example)).toBe(true);
    expect((example as { $schema?: string }).$schema).toBe(CONFIG_SCHEMA_URL);
    expect(schema.$id).toBe(CONFIG_SCHEMA_URL);
  });

  const valid: Array<[string, unknown]> = [
    ["an empty file", {}],
    ["rules only", { version: 1, model: null }],
    ["Ollama on another host", { model: { preset: "ollama", model: "llama3.2", baseUrl: "http://10.0.0.5:11434/v1" } }],
    ["a custom endpoint in upper case", { model: { preset: "custom", model: "m", baseUrl: "HTTPS://example.com/v1" } }],
    ["a key with spaces around it", { model: { preset: "openai", apiKey: "  sk-1  " } }],
    ["no transcription", { transcription: { kind: "none" } }],
    ["the default local model", { transcription: { kind: "local" } }],
    ["the multilingual model", { transcription: { kind: "local", model: "multilingual" } }],
    ["Groq with a model", { transcription: { kind: "groq", apiKey: "gsk", model: "whisper-large-v3" } }],
    ["an OpenAI-compatible endpoint", { transcription: { kind: "openai-compatible", baseUrl: " http://localhost:8000/v1 ", model: "whisper-1" } }],
    ["Deepgram", { transcription: { kind: "deepgram", apiKey: "dg" } }],
    ["an unknown top-level key", { futureSetting: { a: 1 }, $schema: "./config.schema.json" }],
  ];
  const invalid: Array<[string, unknown]> = [
    ["not an object", []],
    ["another version", { version: 2 }],
    ["an unknown preset", { model: { preset: "nope" } }],
    ["a typo inside model", { model: { preset: "openai", apikey: "sk" } }],
    ["an empty key", { model: { preset: "openai", apiKey: "" } }],
    ["a key of only spaces", { model: { preset: "openai", apiKey: "   " } }],
    ["a URL without its scheme", { model: { preset: "ollama", baseUrl: "localhost:11434" } }],
    ["an ftp URL", { model: { preset: "custom", model: "m", baseUrl: "ftp://example.com" } }],
    ["model as a string", { model: "openai" }],
    ["an unknown transcription kind", { transcription: { kind: "whisper" } }],
    ["OpenAI without a key", { transcription: { kind: "openai" } }],
    ["openai-compatible without a model", { transcription: { kind: "openai-compatible", baseUrl: "http://x" } }],
    ["an unknown local model", { transcription: { kind: "local", model: "tiny" } }],
    ["a key on kind none", { transcription: { kind: "none", apiKey: "k" } }],
  ];

  it.each(valid)("accepts %s, as the parser does", (_name, doc) => {
    expect(errors(schema, doc)).toEqual([]);
    expect(zodValid(doc)).toBe(true);
  });

  it.each(invalid)("rejects %s, as the parser does", (_name, doc) => {
    expect(jsonValid(doc)).toBe(false);
    expect(zodValid(doc)).toBe(false);
  });

  // The patterns stand in for trim() and the URL refinement. An editor may let
  // through a value the parser rejects (it does not parse URLs), but must never
  // flag one the parser accepts.
  it("never flags a key or URL the parser accepts", () => {
    const strings = ["k", " k ", "\tk\n", "", " ", "\t\n", " ", "http://a", "HTTP://a", " https://a/v1 ", "http:a", "https:/a",
      "localhost:11434", "ftp://a", "file:///a", "javascript:alert(1)", "httpx://a", "http://", "mailto:a@b"];
    for (const s of strings) {
      if (zodValid({ model: { preset: "openai", apiKey: s } })) expect(new RegExp(NON_EMPTY_PATTERN, "u").test(s), JSON.stringify(s)).toBe(true);
      if (zodValid({ model: { preset: "custom", baseUrl: s } })) expect(new RegExp(HTTP_URL_PATTERN, "u").test(s), JSON.stringify(s)).toBe(true);
    }
    expect(new RegExp(HTTP_URL_PATTERN, "u").test("localhost:11434")).toBe(false);
  });
});
