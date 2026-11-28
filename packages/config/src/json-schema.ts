/**
 * JSON Schema for `config.json`, generated from `storedConfigSchema` so the two
 * cannot drift apart: `config.schema.json` at the package root is this output,
 * checked in, and a test fails when it is stale. Regenerate it with
 * `pnpm --filter @clipy/local-config run schema`.
 */
import { z } from "zod";
import { storedConfigSchema } from "./schema.js";

/** Where editors fetch the checked-in schema from; the `$schema` value in the `StoredConfig` example. */
export const CONFIG_SCHEMA_URL = "https://raw.githubusercontent.com/clipy-recorder/clipy/main/packages/config/config.schema.json";

/**
 * The schema as an object. Draft-07, because it is the draft that editors'
 * JSON language servers (VS Code, JetBrains) support most completely. The file
 * is parsed as is, so input and output types are the same; `io: "input"` says
 * which side the file is.
 */
export function configJsonSchema(): Record<string, unknown> {
  const { $schema, properties, ...rest } = z.toJSONSchema(storedConfigSchema, { target: "draft-7", io: "input" }) as Record<string, unknown>;
  return {
    $schema,
    $id: CONFIG_SCHEMA_URL,
    title: "Clipy Local config.json",
    description: "Settings for Clipy Local: which model provider picks spoken moments and how recordings are transcribed.",
    ...rest,
    properties: {
      // Allowed anyway (unknown top-level keys are kept); listed so editors offer it.
      $schema: { type: "string", description: "The JSON Schema editors use to check this file." },
      ...(properties as Record<string, unknown>),
    },
  };
}

/** The exact text of `config.schema.json`. */
export function configJsonSchemaText(): string {
  return `${JSON.stringify(configJsonSchema(), null, 2)}\n`;
}
