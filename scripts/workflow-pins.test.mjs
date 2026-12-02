#!/usr/bin/env node
/**
 * Workflow hardening and pin checks for `.github/workflows/*.yml`:
 * - Every external action is pinned to a full 40-character commit SHA with a
 *   `# vX...` version comment (`dtolnay/rust-toolchain` excepted, as it uses
 *   release branch names).
 * - Every shared action uses the exact same SHA and version comment across all
 *   workflow files, so Dependabot updates and manual edits cannot leave stale
 *   pins behind.
 * - Every `actions/checkout` step sets `persist-credentials: false`.
 * - Every job declares an explicit positive `timeout-minutes` guard.
 */
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const workflowsDir = join(root, ".github", "workflows");
const noVersionComment = new Set(["dtolnay/rust-toolchain"]);

const files = readdirSync(workflowsDir)
  .filter((name) => /\.ya?ml$/.test(name))
  .sort()
  .map((name) => join(workflowsDir, name));
const problems = [];
const actionPins = new Map();
let pinned = 0;
let jobsChecked = 0;

function stepHasPersistCredentialsFalse(lines, usesIndex) {
  const line = lines[usesIndex];
  const usesIndent = line.search(/\S/);
  const isSequenceStart = /^\s*-\s+uses:/.test(line);

  // Scan forward within this step's indentation scope.
  for (let j = usesIndex + 1; j < lines.length; j++) {
    const next = lines[j];
    const trimmed = next.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const indent = next.search(/\S/);
    if (isSequenceStart ? indent <= usesIndent : indent < usesIndent || (/^\s*-\s/.test(next) && indent <= usesIndent)) {
      break;
    }
    if (/^\s*persist-credentials:\s*false(?:\s*(?:#.*)?)?$/.test(next)) {
      return true;
    }
  }

  // Also allow `with:` placed before `uses:` in the same mapping item.
  if (!isSequenceStart) {
    for (let j = usesIndex - 1; j >= 0; j--) {
      const prev = lines[j];
      const trimmed = prev.trim();
      if (!trimmed || trimmed.startsWith("#")) continue;
      const indent = prev.search(/\S/);
      if (indent < usesIndent && !/^\s*-\s/.test(prev)) break;
      if (/^\s*persist-credentials:\s*false(?:\s*(?:#.*)?)?$/.test(prev)) {
        return true;
      }
      if (/^\s*-\s/.test(prev) && indent <= usesIndent) break;
    }
  }

  return false;
}

for (const file of files) {
  const rel = relative(root, file).replace(/\\/g, "/");
  const lines = readFileSync(file, "utf8").split(/\r?\n/);

  let inJobs = false;
  let currentJob = null;
  const flushJob = () => {
    if (!currentJob) return;
    jobsChecked++;
    if (!currentJob.hasTimeout) {
      problems.push(`${rel}:${currentJob.line}: job "${currentJob.name}" must set timeout-minutes`);
    }
    currentJob = null;
  };

  lines.forEach((line, i) => {
    const trimmed = line.trim();
    if (trimmed && !trimmed.startsWith("#")) {
      if (/^jobs:\s*(?:#.*)?$/.test(line)) {
        inJobs = true;
      } else if (/^[A-Za-z0-9_-]+:/.test(line)) {
        flushJob();
        inJobs = false;
      } else if (inJobs) {
        const jobMatch = line.match(/^  ([A-Za-z0-9_-]+):\s*(?:#.*)?$/);
        if (jobMatch) {
          flushJob();
          currentJob = { name: jobMatch[1], line: i + 1, hasTimeout: false };
        } else if (currentJob) {
          const timeoutMatch = line.match(/^    timeout-minutes:\s*(\d+)\s*(?:#.*)?$/);
          if (timeoutMatch && Number(timeoutMatch[1]) > 0) {
            currentJob.hasTimeout = true;
          }
        }
      }
    }

    const m = line.match(/^\s*(?:-\s+)?uses:\s*(.*)$/);
    if (!m) return;
    const where = `${rel}:${i + 1}`;
    const hash = m[1].search(/\s#/);
    const spec = (hash === -1 ? m[1] : m[1].slice(0, hash)).trim().replace(/^(["'])(.*)\1$/, "$2");
    const comment = hash === -1 ? "" : m[1].slice(hash).trim();
    if (spec.startsWith("./")) return; // a local action comes from the same commit
    const at = spec.lastIndexOf("@");
    const action = at > 0 ? spec.slice(0, at) : spec;
    const ref = at > 0 ? spec.slice(at + 1) : "";
    if (!/^[0-9a-f]{40}$/.test(ref)) {
      problems.push(`${where}: ${spec} is not pinned to a 40-character commit SHA`);
    } else if (!/^#\s*v\d/.test(comment) && !noVersionComment.has(action)) {
      problems.push(`${where}: ${action} is pinned but has no "# vX" comment naming its version`);
    } else {
      pinned++;
      const pin = comment ? `${ref} ${comment}` : ref;
      if (!actionPins.has(action)) actionPins.set(action, new Map());
      const byPin = actionPins.get(action);
      if (!byPin.has(pin)) byPin.set(pin, []);
      byPin.get(pin).push(where);
    }

    if (action === "actions/checkout" && !stepHasPersistCredentialsFalse(lines, i)) {
      problems.push(`${where}: actions/checkout must set persist-credentials: false`);
    }
  });

  flushJob();
}

for (const [action, byPin] of actionPins) {
  if (byPin.size > 1) {
    const details = [...byPin.entries()].map(([pin, locs]) => `  ${pin} (${locs.join(", ")})`).join("\n");
    problems.push(`${action} is pinned to different versions across workflows:\n${details}`);
  }
}

assert.deepEqual(problems, [], problems.join("\n"));
assert.ok(pinned > 0, "expected the workflows to use at least one action");
assert.ok(jobsChecked > 0, "expected the workflows to define at least one job");
console.log(`workflow pins: ok (${pinned} actions in ${files.length} workflow files, ${jobsChecked} jobs)`);
