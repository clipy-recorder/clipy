#!/usr/bin/env node
/**
 * Differential test of the Rust moment planner against this package.
 *
 * The desktop app's `clipy-local-moments` crate is a port of `planMoments`
 * (rules-only and model paths), held to it by the golden files that
 * `make-golden.mjs` writes. This script checks the same promise on many more
 * inputs: it generates seeded, synthetic recordings (pointer paths, clicks,
 * double clicks and drags, Control holds with chords and auto-repeat, typing,
 * pen drawings, scrolls, click labels and transcript words), plans each one
 * with both planners, and compares the moments the way `tests/golden.rs` does
 * (same keys, same order, numbers to 1e-6, strings made well formed as in
 * make-golden.mjs).
 *
 * On a difference it shrinks the input to a small one that still differs and
 * writes it in the golden file shape (`{name, description, input, rules}` or
 * `model`), with the Rust plan beside it, ready to review and to add to the
 * crate's tests/golden/ once the port is fixed.
 *
 *   node packages/moments/scripts/parity-fuzz.mjs [--cases 2000] [--seed 1]
 *     [--chaos] [--model] [--out parity-failures] [--crate <dir>]
 *
 * --model checks the model path as well: a local stub (127.0.0.1 only)
 * stands in for the OpenAI-compatible provider and gives both planners the
 * same generated answer for every window of the recording, now and then cut
 * off for the first few requests (a question about late retractions gets its own
 * answer, made from the numbers in it), and the script compares every request each
 * planner sent (byte for byte, as tests/golden.rs does) and the fused plan.
 *
 * --chaos adds what a real sidecar can hold and the base generator does not:
 * equal and out-of-order timestamps, fractional times and coordinates, and
 * labels and words made of unusual whitespace, control and format characters.
 *
 * Exit code: 0 when the planners agree on every input, 1 when they differ,
 * 2 for a usage error or when the harness itself fails (an input TypeScript
 * rejects, an answer that never comes).
 *
 * Run it from the workspace root after `pnpm install`. It needs a Rust
 * toolchain: it builds the crate's `plan_rules` or `plan_with_model` example.
 * Deterministic: the same arguments generate the same inputs.
 */
import { execFileSync, spawn } from "node:child_process";
import { createServer } from "node:http";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const USAGE = "usage: parity-fuzz.mjs [--cases N] [--seed N] [--chaos] [--model] [--out dir] [--crate dir]\n";
let args;
try {
  ({ values: args } = parseArgs({
    options: {
      cases: { type: "string", default: "2000" },
      seed: { type: "string", default: "1" },
      chaos: { type: "boolean", default: false },
      model: { type: "boolean", default: false },
      out: { type: "string", default: "parity-failures" },
      crate: { type: "string" },
      help: { type: "boolean", short: "h", default: false },
    },
  }));
} catch (error) {
  process.stderr.write(`[parity] ${error.message}\n${USAGE}`);
  process.exit(2);
}
if (args.help) {
  process.stdout.write(USAGE);
  process.exit(0);
}
const CASES = Number(args.cases);
const SEED = Number(args.seed);
if (!Number.isInteger(CASES) || CASES < 1 || !Number.isInteger(SEED)) {
  process.stderr.write(`[parity] --cases must be a positive integer and --seed an integer\n${USAGE}`);
  process.exit(2);
}

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const oss = join(pkg, "..", "..");
const CRATE = ["desktop", "src-tauri", "crates", "clipy-local-moments"];
// The monorepo keeps oss/ beside desktop/; the exported repo has both at its root.
const crate = args.crate ? resolve(args.crate) : [join(oss, "..", ...CRATE), join(oss, ...CRATE)].find((dir) => existsSync(join(dir, "Cargo.toml")));
if (!crate) {
  process.stderr.write("[parity] crate not found; pass --crate <dir>\n");
  process.exit(2);
}

// The TypeScript planner, compiled as make-golden.mjs does.
execFileSync(process.execPath, [join(oss, "scripts", "sync-from-monorepo.mjs")], { stdio: "inherit" });
const tsc = createRequire(join(pkg, "package.json")).resolve("typescript/bin/tsc");
execFileSync(process.execPath, [tsc, "-p", join(pkg, "tsconfig.json")], { stdio: "inherit" });
const { planMoments, MAX_PLANNER_INTERACTIONS } = await import(pathToFileURL(join(pkg, "dist", "index.js")).href);
const { buildIndexLines } = await import(pathToFileURL(join(pkg, "dist", "generated", "momentIndex.js")).href);
const { localPlannerRetry } = await import(pathToFileURL(join(pkg, "dist", "generated", "localMomentPlan.js")).href);
// The example waits no time between attempts either.
localPlannerRetry.delaysMs = [0, 0];
// Cut-off answers are part of the test; the retry warnings would bury the result.
console.warn = () => {};

// The Rust planner, kept running: one input line in, one answer line out.
const EXAMPLE = args.model ? "plan_with_model" : "plan_rules";
execFileSync("cargo", ["build", "--quiet", "--locked", "--release", "--example", EXAMPLE], { cwd: crate, stdio: "inherit" });
const targetDir = process.env.CARGO_TARGET_DIR ? resolve(crate, process.env.CARGO_TARGET_DIR) : join(crate, "target");
const exe = join(targetDir, "release", "examples", process.platform === "win32" ? `${EXAMPLE}.exe` : EXAMPLE);
const rust = spawn(exe, [], { stdio: ["pipe", "pipe", "inherit"] });
// One answer per question, in order. An answer that never comes would hang
// CI until the job's timeout, so each question gets a deadline.
const ANSWER_TIMEOUT_MS = 60_000;
const waiting = [];
// One answer per "\n". Not readline: from Node 24 it also ends a line at
// U+2028 and U+2029, which serde_json leaves unescaped inside strings, so a
// generated label holding one split an answer in two.
let pending = "";
rust.stdout.setEncoding("utf8");
rust.stdout.on("data", (chunk) => {
  pending += chunk;
  for (let end = pending.indexOf("\n"); end !== -1; end = pending.indexOf("\n")) {
    const line = pending.slice(0, end);
    pending = pending.slice(end + 1);
    waiting.shift()?.(line.endsWith("\r") ? line.slice(0, -1) : line);
  }
});
rust.on("exit", (code, signal) => {
  for (const done of waiting.splice(0)) done(null, `${EXAMPLE} exited (${signal ?? code})`);
});
function askRust(question) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new HarnessError(`${EXAMPLE} gave no answer in ${ANSWER_TIMEOUT_MS / 1000} s`)), ANSWER_TIMEOUT_MS);
    timer.unref();
    waiting.push((line, exited) => {
      clearTimeout(timer);
      if (exited) return reject(new HarnessError(exited));
      try {
        resolve(JSON.parse(line));
      } catch {
        reject(new HarnessError(`${EXAMPLE} printed a line that is not JSON: ${line.slice(0, 200)}`));
      }
    });
    // Lone surrogates cannot cross into Rust as they are; serde_json would
    // refuse the line. The crate reads the sidecar's well-formed UTF-8 anyway.
    rust.stdin.write(JSON.stringify(wellFormed(question)) + "\n");
  });
}

/** The harness, not the planners, went wrong: exit 2, never reported as a difference. */
class HarnessError extends Error {}

// --model: one stub provider for both planners. It answers every request
// with the current case's answer, the first `cutOff` of them cut short, and
// keeps the bodies it was sent.
const stub = { reply: "", cutOff: 0, cutLinks: false, bodies: [] };

/**
 * The answer to the question about retractions from a later window, made from
 * the numbers in it, or null for any other request. Some of what it names is
 * not an earlier moment, and some retractions get no answer.
 */
function linkReply(raw) {
  const [notes, asked] = JSON.parse(raw).messages[1].content.split("\n\nRETRACTIONS\n");
  if (asked === undefined) return null;
  const numbers = (text) => [...text.matchAll(/^\[([0-9]+)\]/gm)].map((m) => Number(m[1]));
  const earlier = numbers(notes);
  const moments = numbers(asked).filter((n) => n % 5 !== 0).map((n) => ({
    line: n,
    type: "retraction",
    caption: "the same thing",
    retracts: [earlier[n % earlier.length], earlier[(n * 7) % earlier.length], n, n + 1, 9999].slice(0, 1 + (n % 5)),
  }));
  return JSON.stringify({ moments });
}
let baseUrl = "";
const server = args.model
  ? createServer(async (req, res) => {
      let raw = "";
      for await (const chunk of req) raw += chunk;
      stub.bodies.push({ path: req.url, authorization: req.headers.authorization ?? null, body: raw });
      res.setHeader("Content-Type", "application/json");
      const cut = stub.bodies.length <= stub.cutOff || (stub.cutLinks && raw.includes("RETRACTIONS\\n"));
      const content = cut ? '{"kind":"other","moments":[{"line":1,"quote":"th' : linkReply(raw) ?? stub.reply;
      res.end(JSON.stringify({ choices: [{ message: { content } }] }));
    })
  : null;
if (server) {
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  baseUrl = `http://127.0.0.1:${server.address().port}/v1`;
}
// Exit by draining, not process.exit(), so piped output (a CI log) is never cut short.
function close(code) {
  process.exitCode = code;
  rust.stdin.end();
  server?.close();
}

async function planTs(input) {
  let result;
  try {
    result = await planMoments(input);
  } catch (error) {
    // Generated inputs are valid by construction; a rejection is a generator bug.
    throw new HarnessError(`planMoments rejected a generated input: ${error?.message ?? error}`);
  }
  if (result.planner !== "rules") throw new HarnessError(`rules-only run reported ${result.planner}`);
  return wellFormed(result.plan.moments);
}

function wellFormed(value) {
  if (typeof value === "string") return value.toWellFormed();
  if (Array.isArray(value)) return value.map(wellFormed);
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, wellFormed(v)]));
  return value;
}

/** JSON text with every string made well formed, including JSON nested in a string (the user message). */
function wellFormedJson(text) {
  const fix = (value) => {
    if (typeof value === "string") {
      if (/^\s*[{[]/.test(value)) {
        try {
          return JSON.stringify(fix(JSON.parse(value)));
        } catch {
          // not JSON after all
        }
      }
      return value.toWellFormed();
    }
    if (Array.isArray(value)) return value.map(fix);
    if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, fix(v)]));
    return value;
  };
  try {
    return JSON.stringify(fix(JSON.parse(text)));
  } catch {
    return text;
  }
}

/** First difference between two plans, as tests/golden.rs compares them, or null. */
function difference(got, want, path = "moments") {
  if (typeof got === "number" && typeof want === "number") {
    return Math.abs(got - want) <= 1e-6 ? null : `${path}: rust ${got}, typescript ${want}`;
  }
  if (Array.isArray(got) && Array.isArray(want)) {
    if (got.length !== want.length) return `${path}: rust has ${got.length}, typescript ${want.length}`;
    for (let i = 0; i < got.length; i++) {
      const d = difference(got[i], want[i], `${path}[${i}]`);
      if (d) return d;
    }
    return null;
  }
  if (got && want && typeof got === "object" && typeof want === "object") {
    const a = Object.keys(got).sort();
    const b = Object.keys(want).sort();
    if (a.join() !== b.join()) return `${path}: keys differ, rust [${a}] typescript [${b}]`;
    for (const k of a) {
      const d = difference(got[k], want[k], `${path}.${k}`);
      if (d) return d;
    }
    return null;
  }
  return got === want ? null : `${path}: rust ${JSON.stringify(got)}, typescript ${JSON.stringify(want)}`;
}

/** Rules only: the difference for one case, or null when both planners agree. */
async function compareRules({ input }) {
  const [want, got] = await Promise.all([planTs(input), askRust(input)]);
  if (got && !Array.isArray(got) && got.error) return { diff: `rust refused the input: ${got.error}`, want, got };
  const diff = difference(got, want);
  return diff ? { diff, want, got } : null;
}

// Ways a model wraps a valid answer; both planners must read the same JSON out
// of each (tests/code-fences.json lists the rules).
const WRAPS = [
  (json) => json,
  (json) => "```json\n" + json + "\n```",
  (json) => "```\n" + json + "\n```\n",
  (json) => "Here are the moments:\n```json\n" + json + "\n```",
  (json) => "Sure! ```JSON " + json + "``` Hope that helps.",
  (json) => "```json\n" + json + "\n```\nLet me know if you need more.",
  (json) => "\u00a0\ufeff```json " + json + " ```\u3000",
  (json) => "Here:\r\n```json\r\n" + json + "\r\n```\r\n",
  (json) => "Here:\n```json\n" + json + "\n````",
  (json) => "<think>Which clicks matter?</think>\n" + json,
  (json) => '\n<think>\nDraft:\n```json\n{"draft":1}\n```\n</think>\n\nHere are the moments:\n```json\n' + json + "\n```",
];
// Every wrapping but "Sure! ```JSON ...``` Hope that helps.", where the fence closes mid-line.
const LINE_FENCED = [1, 2, 3, 5, 6, 7, 8, 9, 10];

/** Model path: same stub reply to both, then the requests and the plans. */
async function compareModel({ input, head, cues, cutOff, cutLinks, wrap }) {
  stub.reply = WRAPS[wrap](JSON.stringify({ ...head, moments: cues }));
  stub.cutOff = cutOff;
  stub.cutLinks = cutLinks;
  stub.bodies = [];
  let ts;
  try {
    ts = await planMoments(input, { provider: { baseUrl, apiKey: "test-key", model: "test/model" } });
  } catch (error) {
    ts = { error: String(error?.message ?? error) };
  }
  const tsSeen = stub.bodies;
  stub.bodies = [];
  const got = await askRust({ input, baseUrl });
  const rustSeen = stub.bodies;
  const want = ts.error ? { error: ts.error } : { planner: ts.planner, moments: wellFormed(ts.plan.moments) };
  // Both refusing the same reply is agreement on the outcome; the error
  // wording differs by design (the crate README, "Known differences").
  if (ts.error && got.error) return null;
  if (ts.error) return { diff: `typescript failed and rust did not: ${ts.error}`, want, got };
  if (got.error) return { diff: `rust failed and typescript did not: ${got.error}`, want, got };
  if (tsSeen.length !== rustSeen.length) return { diff: `requests: rust sent ${rustSeen.length}, typescript ${tsSeen.length}`, want, got };
  for (let i = 0; i < tsSeen.length; i++) {
    for (const field of ["path", "authorization"]) {
      if (rustSeen[i][field] !== tsSeen[i][field])
        return { diff: `request ${i} ${field}: rust ${rustSeen[i][field]}, typescript ${tsSeen[i][field]}`, want, got };
    }
    const a = rustSeen[i].body;
    const b = tsSeen[i].body;
    // Byte for byte, except the one documented difference: where a caption
    // or label is cut through a surrogate pair, JavaScript sends the lone half
    // and Rust sends U+FFFD (js.rs, slice_utf16).
    if (a !== b && wellFormedJson(a) !== wellFormedJson(b)) {
      let at = 0;
      while (at < a.length && a[at] === b[at]) at++;
      const around = (body) => body.slice(Math.max(0, at - 60), at + 60);
      const diff = [`request ${i} body differs at character ${at}`, `rust       ...${around(a)}`, `typescript ...${around(b)}`];
      return { diff: diff.join("\n           "), want, got };
    }
  }
  const diff = difference(got, want, "plan");
  return diff ? { diff, want, got } : null;
}

const compare = args.model ? compareModel : compareRules;

// ---------------------------------------------------------------------------
// Generated recordings
// ---------------------------------------------------------------------------

function mulberry32(seed) {
  let a = seed | 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const CONTROL = [59, 62]; // macOS Control keys, the hold-to-highlight key
// Whitespace, format and control characters that JavaScript and Rust classify
// differently (or that look like nothing): NBSP, BOM, NEL, LINE SEPARATOR,
// ZERO WIDTH SPACE, IDEOGRAPHIC SPACE, MONGOLIAN VOWEL SEPARATOR, OGHAM SPACE,
// a combining acute, an emoji, RIGHT-TO-LEFT OVERRIDE, SOFT HYPHEN, WORD JOINER.
const ODD_TEXT = [
  "\u00a0",
  "\ufeff",
  "\u0085",
  "\u2028",
  "\u200b",
  "\t",
  "\n",
  "\r\n",
  "\u3000",
  "\u180e",
  "\u1680",
  "\u0301",
  "\u{1f600}",
  "\u202e",
  "'",
  '"',
  "\\",
  "  ",
  "\u000b",
  "\u001f",
  "\u00ad",
  "\u2060",
];

function makeCase(rand, chaos, withModel) {
  const int = (lo, hi) => lo + Math.floor(rand() * (hi - lo + 1));
  const pick = (xs) => xs[Math.floor(rand() * xs.length)];
  const chance = (p) => rand() < p;
  const oddText = () => {
    let s = "";
    for (let i = int(0, 12); i > 0; i--) s += chance(0.5) ? pick(ODD_TEXT) : pick(["Save", "a", "B", "ok", "é", "日本", " "]);
    return s;
  };

  // Now and then a recording long enough to be read in several windows.
  const long = withModel && chance(0.15);
  const durationMs = long ? int(400_000, 1_300_000) : int(1500, 90_000);
  const [width, height] = pick([
    [1440, 900],
    [1920, 1080],
    [1280, 720],
    [800, 600],
  ]);
  const capture = chance(0.85)
    ? {
        x: pick([0, 0, 100, -1440]),
        y: pick([0, 0, 50]),
        width,
        height,
        ...(chance(0.3) ? { output_width: width * 2, output_height: height * 2 } : {}),
      }
    : undefined;
  const left = capture?.x ?? 0;
  const top = capture?.y ?? 0;

  const events = [];
  const clicks = [];
  let t = int(0, 400);
  let x = left + int(0, width);
  let y = top + int(0, height);
  const move = (dt, step) => {
    t += dt;
    x += int(-step, step);
    y += int(-step, step);
    // Mostly inside the captured area, now and then past its edge.
    if (!chance(0.02)) {
      x = Math.max(left - 5, Math.min(left + width + 5, x));
      y = Math.max(top - 5, Math.min(top + height + 5, y));
    }
    events.push({ kind: "move", time_ms: t, x, y });
  };
  const key = (kind, key_code) => events.push({ kind, time_ms: t, key_code });

  // A long recording is mostly pauses, so the event cap is not reached early.
  while (t < durationMs - 50) {
    if (long) t += int(0, 8000);
    const r = rand();
    if (r < 0.3) {
      // Wander.
      for (let i = int(3, 30); i > 0 && t < durationMs - 50; i--) move(int(8, 40), int(2, 40));
    } else if (r < 0.4) {
      // Rest, sometimes with a repeated sample at the same spot.
      t += int(300, 4000);
      if (chance(0.3)) events.push({ kind: "move", time_ms: t, x, y });
    } else if (r < 0.58) {
      // Single, double or triple click, now and then a drag; mostly the primary button.
      const button = chance(0.85) ? 1 : pick([0, 2, 3]);
      for (let n = pick([1, 1, 1, 2, 3]); n > 0; n--) {
        t += int(10, 250);
        events.push({ kind: "down", time_ms: t, x, y, button });
        clicks.push(t);
        if (chance(0.15)) for (let i = int(1, 10); i > 0; i--) move(int(8, 30), int(5, 60));
        t += int(30, 200);
        events.push({ kind: "up", time_ms: t, x, y, button });
      }
    } else if (r < 0.7) {
      // Control hold: a flare, or a chord when another key joins it.
      const code = pick(CONTROL);
      const other = code === 59 ? 62 : 59;
      t += int(20, 200);
      key("key_down", code);
      if (chance(0.15)) {
        t += int(5, 60);
        key("key_down", other);
      }
      for (let i = int(0, 25); i > 0; i--) {
        if (chance(0.08)) {
          const k = pick([0, 8, 13, 36, 55, 56, 58]);
          t += int(5, 40);
          key("key_down", k);
          t += int(5, 60);
          key("key_up", k);
        } else if (chance(0.06)) {
          t += int(10, 100);
          key("key_down", code); // auto-repeat
        } else {
          move(int(8, 50), int(5, 80));
        }
      }
      t += int(20, 800);
      key("key_up", code);
      if (chance(0.1)) {
        t += int(0, 30);
        key("key_up", other);
      }
    } else if (r < 0.78) {
      // Typing.
      for (let i = int(2, 20); i > 0; i--) {
        const k = int(0, 50);
        t += int(30, 200);
        key("key_down", k);
        t += int(10, 90);
        key("key_up", k);
      }
    } else if (r < 0.86) {
      // Pen drawing: overlay on, strokes, usually overlay off.
      t += int(20, 300);
      events.push({ kind: "annotation", time_ms: t, active: true });
      for (let s = int(1, 3); s > 0; s--) {
        t += int(50, 400);
        events.push({ kind: "down", time_ms: t, x, y, button: 1 });
        for (let i = int(0, 30); i > 0; i--) move(int(8, 30), int(3, 40));
        t += int(10, 100);
        events.push({ kind: "up", time_ms: t, x, y, button: 1 });
      }
      if (chance(0.9)) {
        t += int(100, 1500);
        events.push({ kind: "annotation", time_ms: t, active: false });
      }
    } else {
      // Scrolls: vertical or sideways, fractional deltas, and now and then
      // no pointer position or no delta at all, as the sidecar allows.
      for (let i = int(1, 10); i > 0; i--) {
        t += pick([int(10, 80), int(850, 950)]);
        const e = { kind: "scroll", time_ms: t };
        if (!chance(0.15)) Object.assign(e, { x, y });
        if (!chance(0.1)) e.delta_y = chance(0.3) ? int(-60, 60) / 2 : int(-30, 30);
        if (chance(0.4)) e.delta_x = chance(0.5) ? int(-20, 20) / 2 : int(-8, 8);
        events.push(e);
      }
    }
  }

  if (chaos) {
    for (const e of events) {
      if (chance(0.05)) e.time_ms += rand();
      if (chance(0.03) && e.x !== undefined) {
        e.x += rand();
        e.y -= rand();
      }
    }
    for (let i = 1; i < events.length; i++) if (chance(0.02)) events[i].time_ms = events[i - 1].time_ms;
    for (let i = 0; i + 1 < events.length; i++) if (chance(0.01)) [events[i], events[i + 1]] = [events[i + 1], events[i]];
  }

  // planMoments samples a longer stream down to MAX_PLANNER_INTERACTIONS
  // (boundInteractions) before planning; plan_rules takes any length, so the
  // two are only comparable under that cap.
  const interactions = events.filter((e) => e.time_ms <= durationMs).slice(0, MAX_PLANNER_INTERACTIONS);

  const labels = [
    "Save",
    "Open the settings panel",
    "Cancel",
    "",
    "  Save  ",
    "Ünïcödé ✓",
    "\u{1f600} Emoji label",
    "x".repeat(int(50, 300)),
    "Delete account",
    "OK",
    // Controls named like a recorder's are ordinary clicks.
    "Stop recording",
    "Annotate",
  ];
  if (chaos) labels.push(oddText(), oddText(), "x".repeat(int(70, 90)) + "\u{1f600}" + "y".repeat(10));
  const clickElements = [];
  for (const at of clicks) {
    if (at > durationMs || !chance(0.7)) continue;
    const time_ms = Math.max(0, at + pick([0, 0, 0, int(-30, 30)]));
    clickElements.push({
      time_ms,
      role: chance(0.8) ? pick(["AXButton", "AXLink", "AXTextField", "AXMenuItem"]) : null,
      label: chance(0.85) ? pick(labels) : null,
    });
  }

  const words = ["this", "button", "here", "click", "save", "it", "breaks", "now", "look", "at", "that", "error.", "No,", "wait."];
  // Whole sentences, silence written as punctuation, and scripts without spaces.
  if (withModel) words.push("Move this up. It looks odd here.", "...", "यह बटन काम नहीं करता।", "这个按钮坏了。", "Can you check it?");
  if (chaos) words.push(oddText());
  const transcript = [];
  let start = int(0, 2000);
  while (chance(long ? 0.99 : 0.6) && start < durationMs - 200 && transcript.length < 200) {
    const end = Math.min(durationMs, start + int(100, long ? 6000 : 900));
    transcript.push({ startMs: start, endMs: end, text: pick(words) });
    start = end + int(0, long ? 9000 : 1500);
  }

  // The model is asked only when there is a transcript.
  if (withModel && transcript.length === 0) transcript.push({ startMs: 0, endMs: Math.min(durationMs, 800), text: pick(words) });

  const input = {
    schemaVersion: 2,
    durationMs,
    transcript,
    interactions,
    clickElements,
    interactionSelection: "bounded sample; full stream retained locally",
    ...(capture ? { capture } : {}),
  };
  if (!withModel) return { input };

  // The stub model's answer. Most moments quote the line they name; some name
  // the wrong line, a line that is not there, or words nobody said, take back
  // earlier ones, or come in a shape both planners have to refuse.
  const lines = buildIndexLines(transcript, null);
  const captions = [
    "Save button: does nothing",
    "Error under the form",
    "Total shows 40, expected 45",
    "Install command: ```npm i```",
    "  Title   wraps to a second line  ",
    "x".repeat(int(150, 200)),
  ];
  if (chaos) captions.push(`Caption ${oddText()}`, `${"\u{1F680}".repeat(int(1, 100))} rocket`);
  const cues = [];
  for (let n = int(0, long ? 40 : 8); n > 0; n--) {
    const index = int(0, Math.max(0, lines.length - 1));
    const said = (lines[index]?.text ?? "").split(" ");
    const from = int(0, said.length - 1);
    let quote = said.slice(from, from + int(1, 6)).join(" ");
    if (chance(0.1)) quote = pick(["never said", "", "...", "THIS", quote.toUpperCase()]);
    if (chaos && chance(0.1)) quote = oddText();
    let line = index + 1;
    if (chance(0.1)) line += int(-3, 3);
    const moment = { line: chance(0.05) ? pick([`${line}`, `[${line}]`, 0, 9999, 1.5, null]) : line, quote, caption: pick(captions) };
    if (chance(0.8)) moment.type = pick(["request", "problem", "step", "state", "retraction", "retraction"]);
    if (moment.type === "retraction" || chance(0.05)) moment.retracts = Array.from({ length: int(0, 3) }, () => Math.max(1, line - int(0, 6)));
    if (chance(0.1)) moment.move_to_line = int(1, lines.length + 2);
    if (chance(0.1)) moment.unclear = true;
    cues.push(moment);
  }
  if (chance(0.03)) cues.push({ timestamp_ms: 1000, reason: "The old answer format" });
  const head = chance(0.9) ? { kind: pick(["bug_report", "product_demo", "walkthrough_tutorial", "other", "nonsense"]), kind_confidence: pick([0, 0.4, 0.9, 1, 3, "0.8", null]) } : {};
  // Three cut-off answers in a row make a window be asked about in two halves.
  const cutOff = chance(0.1) ? int(1, 7) : 0;
  // And now and then only the answer about late retractions is cut off.
  const cutLinks = chance(0.1);
  // A fence opened mid-line ends at the next ``` (tests/code-fences.json), so
  // a caption holding backticks only goes in the line-delimited wrappings.
  const backticks = cues.some((q) => q.caption?.includes("```"));
  const wrap = chance(0.5) ? 0 : backticks ? pick(LINE_FENCED) : int(1, WRAPS.length - 1);
  return { input, head, cues, cutOff, cutLinks, wrap };
}

// ---------------------------------------------------------------------------
// Shrinking: drop what the difference does not need
// ---------------------------------------------------------------------------

/** A case with `input` changed. The answer stays: a line that is gone is one both planners drop. */
function withInput(c, input) {
  return { ...c, input };
}

/** Remove chunks of `input[field]` while the planners still differ (ddmin-style). */
async function shrinkList(c, field) {
  let current = c;
  let chunk = Math.ceil(current.input[field].length / 2);
  while (chunk >= 1) {
    let removed = false;
    for (let i = 0; i < current.input[field].length;) {
      const list = current.input[field];
      const candidate = withInput(current, { ...current.input, [field]: [...list.slice(0, i), ...list.slice(i + chunk)] });
      if (await compare(candidate)) {
        current = candidate;
        removed = true;
      } else {
        i += chunk;
      }
    }
    if (!removed) chunk = Math.floor(chunk / 2);
  }
  return current;
}

/** Drop moments of the answer one at a time while the planners still differ. */
async function shrinkCues(c) {
  let current = c;
  for (let i = 0; i < current.cues.length;) {
    const candidate = { ...current, cues: current.cues.filter((_, j) => j !== i) };
    if (await compare(candidate)) current = candidate;
    else i++;
  }
  return current;
}

async function shrink(c) {
  let current = c;
  for (let pass = 0; pass < 3; pass++) {
    const before = JSON.stringify(current);
    for (const field of ["interactions", "clickElements", "transcript"]) current = await shrinkList(current, field);
    if (current.cues) current = await shrinkCues(current);
    if (current.input.capture) {
      const { capture, ...rest } = current.input;
      const candidate = withInput(current, rest);
      if (await compare(candidate)) current = candidate;
    }
    // Shorten the recording to just past its last event, when that still differs.
    const { input } = current;
    const last = Math.max(
      0,
      ...input.interactions.map((e) => e.time_ms),
      ...input.clickElements.map((x) => x.time_ms),
      ...input.transcript.map((x) => x.endMs),
    );
    const durationMs = Math.max(1, Math.ceil(last) + 1);
    if (durationMs < input.durationMs) {
      const candidate = withInput(current, { ...input, durationMs });
      if (await compare(candidate)) current = candidate;
    }
    if (JSON.stringify(current) === before) break;
  }
  return current;
}

// ---------------------------------------------------------------------------

async function main() {
  const rand = mulberry32(SEED);
  const mode = `seed ${SEED}${args.chaos ? ", chaos" : ""}${args.model ? ", model path" : ""}`;
  const failures = [];
  const started = Date.now();
  for (let i = 0; i < CASES; i++) {
    const c = makeCase(rand, args.chaos, args.model);
    const found = await compare(c);
    if (!found) continue;
    failures.push({ index: i, c, found });
    if (failures.length >= 3) break; // enough to act on; each one is shrunk below
  }

  if (failures.length === 0) {
    const seconds = ((Date.now() - started) / 1000).toFixed(1);
    process.stdout.write(`[parity] ${CASES} generated recordings (${mode}): the Rust and TypeScript planners agree on every one (${seconds} s)\n`);
    return 0;
  }

  mkdirSync(args.out, { recursive: true });
  for (const { index, c, found } of failures) {
    const small = await shrink(c);
    const now = (await compare(small)) ?? found;
    const name = `parity-seed${SEED}${args.chaos ? "-chaos" : ""}${args.model ? "-model" : ""}-case${index}`;
    const file = join(args.out, `${name}.json`);
    const golden = {
      name,
      description: `Found by parity-fuzz.mjs (${mode}, case ${index}), shrunk from ${c.input.interactions.length} events. ${now.diff.split("\n")[0]}`,
      input: small.input,
    };
    if (args.model) {
      golden.answer = { reply: WRAPS[small.wrap](JSON.stringify({ ...small.head, moments: small.cues })), cutOff: small.cutOff, cutLinks: small.cutLinks };
      golden.model = { planner: now.want.planner, moments: now.want.moments };
    } else {
      golden.rules = { planner: "rules", moments: now.want };
    }
    golden.rust = now.got;
    writeFileSync(file, JSON.stringify(golden, null, 2) + "\n");
    process.stdout.write(
      `[parity] case ${index}: ${found.diff}\n` +
        `         shrunk to ${small.input.interactions.length} events, ${small.input.clickElements.length} click labels, ` +
        `${small.input.transcript.length} transcript segments${small.cues ? `, ${small.cues.length} moments in the answer` : ""}: ${file}\n`,
    );
    // Small enough to read in a CI log, where the file is out of reach.
    const shown = JSON.stringify({ input: small.input, ...(small.cues ? { cues: small.cues } : {}) });
    if (shown.length <= 4000) process.stdout.write(`         ${shown}\n`);
  }
  process.stdout.write(`[parity] the planners differ on ${failures.length} generated recording(s) (${mode}); see ${args.out}/\n`);
  return 1;
}

try {
  close(await main());
} catch (error) {
  if (!(error instanceof HarnessError)) throw error;
  process.stderr.write(`[parity] harness error: ${error.message}\n`);
  close(2);
}
