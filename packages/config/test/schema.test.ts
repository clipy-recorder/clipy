import { readFileSync } from "node:fs";
import { assert, describe, expect, it } from "vitest";
import { z } from "zod";
import { configSchemaJson, describeIssues, isHttpUrl, storedConfigSchema } from "../src/schema.js";

const schemaFile = new URL("../config.schema.json", import.meta.url);

function checkedInSchema() {
  return z.fromJSONSchema(JSON.parse(readFileSync(schemaFile, "utf8")));
}

describe("config.schema.json", () => {
  it("matches the current stored config schema", () => {
    const checkedIn = readFileSync(schemaFile, "utf8").replace(/\r\n/g, "\n");
    expect(checkedIn, "run pnpm --filter @clipy/local-config run schema to regenerate config.schema.json").toBe(configSchemaJson());
  });

  it("accepts the JSON example in the StoredConfig doc comment", () => {
    const source = readFileSync(new URL("../src/schema.ts", import.meta.url), "utf8");
    const beforeInterface = source.split("export interface StoredConfig")[0];
    const comment = beforeInterface.slice(beforeInterface.lastIndexOf("/**"));
    const fence = /```json\r?\n([\s\S]*?)```/.exec(comment);
    assert(fence, "StoredConfig needs a fenced JSON example");
    const example: unknown = JSON.parse(fence[1].replace(/^[ \t]*\* ?/gm, ""));

    storedConfigSchema.parse(example);
    checkedInSchema().parse(example);
  });

  it("allows omitted settings, a null model and extra top-level keys", () => {
    const schema = checkedInSchema();
    expect(schema.parse({})).toEqual({});
    const config = { $schema: "./config.schema.json", model: null, futureSetting: { enabled: true } };
    expect(schema.parse(config)).toEqual(config);
    expect(storedConfigSchema.parse(config)).toEqual(config);
  });

  it("rejects nested typos and accepts hosted transcription keys from outside the file", () => {
    const schema = checkedInSchema();
    expect(schema.safeParse({ model: { preset: "openai", apikey: "example" } }).success).toBe(false);
    expect(schema.safeParse({ transcription: { kind: "local", modle: "english-fast" } }).success).toBe(false);
    expect(schema.safeParse({ transcription: { kind: "groq" } }).success).toBe(true);
  });
});

describe("isHttpUrl", () => {
  it("accepts http and https URLs", () => {
    expect(isHttpUrl("http://127.0.0.1:11434/v1")).toBe(true);
    expect(isHttpUrl("https://api.openai.com/v1")).toBe(true);
    expect(isHttpUrl("HTTPS://example.com")).toBe(true);
  });

  it("rejects other schemes", () => {
    expect(isHttpUrl("ftp://example.com/file")).toBe(false);
    expect(isHttpUrl("file:///etc/passwd")).toBe(false);
    expect(isHttpUrl("javascript:alert(1)")).toBe(false);
  });

  it("rejects values that are not URLs", () => {
    expect(isHttpUrl("")).toBe(false);
    expect(isHttpUrl("example.com")).toBe(false);
    expect(isHttpUrl("localhost:11434")).toBe(false);
    expect(isHttpUrl("not a url")).toBe(false);
  });
});

describe("storedConfigSchema base URLs", () => {
  it("accepts an http base URL for the model and trims it", () => {
    const parsed = storedConfigSchema.parse({ model: { preset: "custom", model: "m", baseUrl: "  http://box:8080/v1  " } });
    expect(parsed.model?.baseUrl).toBe("http://box:8080/v1");
  });

  it("rejects a non-http base URL for an openai-compatible transcription server", () => {
    const result = storedConfigSchema.safeParse({
      transcription: { kind: "openai-compatible", baseUrl: "localhost:8000", model: "large-v3" },
    });
    expect(result.success).toBe(false);
    if (!result.success) {
      expect(describeIssues(result.error)).toBe('"transcription.baseUrl": must be an http:// or https:// URL');
    }
  });

  it("never puts the rejected value in the message", () => {
    const result = storedConfigSchema.safeParse({ model: { preset: "custom", model: "m", baseUrl: "ftp://secret-host/v1" } });
    expect(result.success).toBe(false);
    if (!result.success) expect(describeIssues(result.error)).not.toContain("secret-host");
  });
});