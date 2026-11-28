#!/usr/bin/env node
/**
 * Every package a plugin runs through npx is pinned to an exact version, and
 * all plugins pin the same @clipy/cli. The Claude plugin directory refuses
 * unpinned npx packages, and a skill pinned to an older CLI than the Record
 * button would behave differently in the same session.
 *
 * When a new @clipy/cli is released, bump every pin in plugins/ together.
 */
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const pluginsDir = join(root, "plugins");
const recordButtonPath = join(pluginsDir, "clipy-record", "hooks", "register.tsx");
const recordSkillPath = join(pluginsDir, "record", "skills", "record", "SKILL.md");
const recordReadmePath = join(pluginsDir, "clipy-record", "README.md");

function walk(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (name === "node_modules") return [];
    return statSync(path).isDirectory() ? walk(path) : [path];
  });
}

const files = walk(pluginsDir).filter((f) => /\.(md|tsx?|json|mjs|js)$/.test(f));
const versions = new Map();
const problems = [];
for (const file of files) {
  const text = readFileSync(file, "utf8");
  const rel = relative(root, file);
  for (const m of text.matchAll(/npx(?:'|")?\s*,?\s*(?:'|")?(?:-y(?:'|")?\s*,?\s*(?:'|")?)?(@?[a-z0-9@/._-]+)/gi)) {
    const spec = m[1];
    const at = spec.lastIndexOf("@");
    const version = at > 0 ? spec.slice(at + 1) : "";
    if (!/^\d+\.\d+\.\d+$/.test(version)) {
      problems.push(`${rel}: npx ${spec} is not pinned to an exact version`);
      continue;
    }
    const name = spec.slice(0, at);
    if (!versions.has(name)) versions.set(name, new Set());
    versions.get(name).add(`${version} (${rel})`);
  }
}

assert.deepEqual(problems, [], problems.join("\n"));
const cli = [...(versions.get("@clipy/cli") ?? [])];
const distinct = new Set(cli.map((v) => v.split(" ")[0]));
assert.ok(cli.length > 0, "expected the plugins to run @clipy/cli through npx");
assert.equal(distinct.size, 1, `plugins pin different @clipy/cli versions:\n${cli.join("\n")}`);

const minVersionMatch = readFileSync(recordButtonPath, "utf8").match(
  /const MIN_VERSION = '(\d+\.\d+\.\d+)'/,
);
assert.ok(minVersionMatch, "expected register.tsx to define MIN_VERSION");
const minVersion = minVersionMatch[1];
for (const [file, wording] of [
  [recordSkillPath, /when the version is (\d+\.\d+\.\d+) or later/],
  [recordReadmePath, /It needs version (\d+\.\d+\.\d+) or later/],
]) {
  const text = readFileSync(file, "utf8");
  const match = text.match(wording);
  assert.ok(match, `${relative(root, file)}: expected CLI minimum-version wording`);
  assert.equal(
    match[1],
    minVersion,
    `${relative(root, file)}: CLI minimum must match register.tsx MIN_VERSION (${minVersion})`,
  );
}

function compareVersions(left, right) {
  const a = left.split(".").map(Number);
  const b = right.split(".").map(Number);
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return a[i] - b[i];
  }
  return 0;
}

for (const file of files.filter((f) => /[\\/]skills[\\/].*SKILL\.md$/.test(f))) {
  const text = readFileSync(file, "utf8");
  const fallbackVersions = [...text.matchAll(/npx -y @clipy\/cli@(\d+\.\d+\.\d+)/g)].map(
    (match) => match[1],
  );
  const features = [...text.matchAll(/CLI (\d+\.\d+\.\d+) or later/g)];
  if (features.length === 0) continue;
  assert.ok(
    fallbackVersions.length > 0,
    `${relative(root, file)}: expected a pinned @clipy/cli npx fallback for versioned features`,
  );
  const paragraphs = text.split(/\n\s*\n/);
  for (const match of features) {
    const featureVersion = match[1];
    for (const fallbackVersion of fallbackVersions) {
      if (compareVersions(featureVersion, fallbackVersion) <= 0) continue;
      const paragraph = paragraphs.find((part) => part.includes(match[0]));
      assert.match(
        paragraph ?? "",
        /pinned.*fallback.*(?:does not|doesn't) support (?:this )?(?:feature|option)/i,
        `${relative(root, file)}: CLI ${featureVersion} feature exceeds the pinned npx fallback ${fallbackVersion}; explain that the fallback does not support it`,
      );
    }
  }
}

console.log(`plugin pins: ok (@clipy/cli@${[...distinct][0]} in ${cli.length} places)`);
