#!/usr/bin/env node
/**
 * Regenerate config.schema.json from the Zod schema in src/schema.ts:
 *
 *   pnpm --filter @clipy/local-config run schema
 *
 * test/json-schema.test.ts fails while the checked-in file is stale. Node 20
 * cannot import TypeScript, so this transpiles the two source files the schema
 * needs into a scratch folder under node_modules (where `zod` resolves from
 * this package) and imports them from there. No build of the package or of
 * @clipy/moments is needed.
 */
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import ts from "typescript";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const SOURCES = ["schema.ts", "json-schema.ts"];

const cache = join(pkg, "node_modules", ".cache");
mkdirSync(cache, { recursive: true });
const scratch = mkdtempSync(join(cache, "config-schema-"));
try {
  // Below node_modules there is no package scope, so mark the scratch folder as ESM.
  writeFileSync(join(scratch, "package.json"), '{ "type": "module" }\n');
  for (const name of SOURCES) {
    const source = readFileSync(join(pkg, "src", name), "utf8");
    const { outputText } = ts.transpileModule(source, {
      compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
      fileName: name,
    });
    writeFileSync(join(scratch, name.replace(/\.ts$/, ".js")), outputText);
  }
  const { configJsonSchemaText } = await import(pathToFileURL(join(scratch, "json-schema.js")).href);
  const out = join(pkg, "config.schema.json");
  writeFileSync(out, configJsonSchemaText());
  console.log(`Wrote ${out}`);
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
