#!/usr/bin/env node
/**
 * Generates plugins/gemini-watch/commands/watch.toml from the Claude Code
 * skill at plugins/watch/skills/watch/SKILL.md so the two never drift.
 *
 * Run `node scripts/sync-gemini-watch.mjs` after editing SKILL.md, or
 * `node scripts/sync-gemini-watch.mjs --check` to verify the copy is current.
 */
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
export const SOURCE_SKILL = join(root, "plugins", "watch", "skills", "watch", "SKILL.md");
export const SOURCE_PLUGIN_MANIFEST = join(root, "plugins", "watch", ".claude-plugin", "plugin.json");
export const GEMINI_DIR = join(root, "plugins", "gemini-watch");
export const GEMINI_MANIFEST = join(GEMINI_DIR, "gemini-extension.json");
export const GEMINI_COMMAND = join(GEMINI_DIR, "commands", "watch.toml");

const HEADER =
  "# GENERATED from plugins/watch/skills/watch/SKILL.md. Do not edit here.\n" +
  "# Edit plugins/watch/skills/watch/SKILL.md and run `node scripts/sync-gemini-watch.mjs`.\n";

/**
 * Minimal, exact adaptations from the Claude Code skill to a Gemini CLI
 * custom command. Each must match once so an upstream wording change fails
 * loudly instead of silently diverging.
 */
const REPLACEMENTS = [
  ["Their input: `$ARGUMENTS`", "Their input: `{{args}}`"],
  ["If that is empty (you picked this skill up on your own),", "If that is empty,"],
  ["Read `recording.arec` with the Read tool.", "Read `recording.arec`."],
];

function normalizeLF(text) {
  return text.replace(/\r\n/g, "\n");
}

function parseFrontmatter(markdown) {
  const match = markdown.match(/^---\n([\s\S]*?)\n---\n+([\s\S]*)$/);
  if (!match) {
    throw new Error("plugins/watch/skills/watch/SKILL.md is missing YAML frontmatter");
  }
  const descMatch = match[1].match(/^description:\s*(.+)$/m);
  if (!descMatch) {
    throw new Error("plugins/watch/skills/watch/SKILL.md frontmatter is missing description");
  }
  return {
    description: descMatch[1].trim().replace(/^["']|["']$/g, ""),
    body: match[2],
  };
}

function escapeTomlBasicString(value) {
  return value.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
}

function escapeTomlMultilineBasicString(value) {
  let out = value.replace(/\\/g, "\\\\").replace(/"""/g, '\\"\\"\\"');
  if (out.endsWith('"')) out = `${out.slice(0, -1)}\\" `.trimEnd();
  return out;
}

export function renderWatchToml(skillMarkdown = readFileSync(SOURCE_SKILL, "utf8")) {
  const { description, body } = parseFrontmatter(normalizeLF(skillMarkdown));
  let prompt = body.trimEnd();
  for (const [from, to] of REPLACEMENTS) {
    const count = prompt.split(from).length - 1;
    if (count !== 1) {
      throw new Error(
        `plugins/watch/skills/watch/SKILL.md: expected exactly one "${from}", found ${count}. Update REPLACEMENTS in scripts/sync-gemini-watch.mjs.`,
      );
    }
    prompt = prompt.replace(from, to);
  }
  assert.ok(prompt.includes("{{args}}"), "generated prompt must use Gemini CLI {{args}} placeholder");
  assert.ok(!prompt.includes("$ARGUMENTS"), "generated prompt must not leave Claude $ARGUMENTS behind");
  return (
    `${HEADER}\n` +
    `description = "${escapeTomlBasicString(description)}"\n\n` +
    `prompt = """\n` +
    `${escapeTomlMultilineBasicString(prompt)}\n` +
    `"""\n`
  );
}

export function checkGeminiWatchSync() {
  const expected = renderWatchToml();
  const actual = normalizeLF(readFileSync(GEMINI_COMMAND, "utf8"));
  assert.equal(
    actual,
    expected,
    "plugins/gemini-watch/commands/watch.toml is out of sync with plugins/watch/skills/watch/SKILL.md. Run `node scripts/sync-gemini-watch.mjs`.",
  );

  const claudeManifest = JSON.parse(readFileSync(SOURCE_PLUGIN_MANIFEST, "utf8"));
  const geminiManifest = JSON.parse(readFileSync(GEMINI_MANIFEST, "utf8"));
  assert.equal(geminiManifest.name, "gemini-watch", "gemini-extension.json name must be gemini-watch");
  assert.equal(
    geminiManifest.version,
    claudeManifest.version,
    `gemini-extension.json version (${geminiManifest.version}) must match plugins/watch (${claudeManifest.version})`,
  );
  assert.ok(
    typeof geminiManifest.description === "string" && geminiManifest.description.trim().length > 0,
    "gemini-extension.json must have a non-empty description",
  );
}

function main() {
  if (process.argv.includes("--check")) {
    checkGeminiWatchSync();
    console.log("gemini-watch sync: ok");
    return;
  }
  const rendered = renderWatchToml();
  mkdirSync(dirname(GEMINI_COMMAND), { recursive: true });
  writeFileSync(GEMINI_COMMAND, rendered, "utf8");
  console.log("wrote plugins/gemini-watch/commands/watch.toml");
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
