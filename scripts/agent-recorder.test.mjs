#!/usr/bin/env node
// The agent-recorder plugin's script: which screen it records, what the
// recorder inherits, the captions, and the short video (with ffmpeg).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const script = join(root, "plugins/agent-recorder/skills/agent-recorder/scripts/agent-recorder.mjs");
const m = await import(new URL("../plugins/agent-recorder/skills/agent-recorder/scripts/agent-recorder.mjs", import.meta.url));
const linux = process.platform === "linux" ? {} : { skip: "agent screens are Linux only" };

function temp(t) {
  const dir = mkdtempSync(join(tmpdir(), "agent-recorder-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test("an agent that another agent started uses its own session id", () => {
  const both = { CLAUDE_CODE_SESSION_ID: "claude-1", CODEX_THREAD_ID: "codex-1" };
  assert.equal(m.sessionKey({ ...both, T3OS_AGENT: "claude" }), "claude-1");
  assert.equal(m.sessionKey({ ...both, T3OS_AGENT: "codex" }), "codex-1");
  assert.equal(m.sessionKey(both), "claude-1");
  assert.equal(m.sessionKey({ CLAUDE_CODE_SESSION_ID: "../../etc" }), "", "an id is part of a path");
  assert.equal(m.sessionKey({}), "");
});

test("it finds the screen that t3os gave this session", linux, (t) => {
  const spaces = join(temp(t), "t3os-spaces");
  mkdirSync(join(spaces, "by-key"), { recursive: true });
  writeFileSync(join(spaces, "by-key", "me"), ":101\n");
  writeFileSync(join(spaces, "by-key", "bad"), ":99\n");
  assert.equal(m.t3osScreen("me", spaces), ":101");
  assert.equal(m.t3osScreen("someone-else", spaces), null);
  assert.equal(m.t3osScreen("bad", spaces), null, "never the shared screen");
  const link = `${spaces}-link`;
  symlinkSync(spaces, link);
  assert.equal(m.t3osScreen("me", link), null, "a link in /tmp can point into someone else's folder");

  const env = { CLAUDE_CODE_SESSION_ID: "me", DISPLAY: ":99" };
  assert.equal(m.pickScreen({ env, spaces, t3os: true }), ":101", "the session's own screen wins over DISPLAY");
  assert.equal(m.pickScreen({ asked: ":7", env, spaces, t3os: true }), ":7");
  assert.throws(() => m.pickScreen({ env: { CLAUDE_CODE_SESSION_ID: "new", DISPLAY: ":101" }, spaces, t3os: true }), /screen_info/, "DISPLAY can name another agent's screen");
});

test("it refuses the shared t3os screen and a missing screen", () => {
  const spaces = "/nonexistent";
  for (const DISPLAY of [":99", ":99.0", "unix:99", "localhost:10.0", "", undefined]) {
    assert.throws(() => m.pickScreen({ env: { DISPLAY }, spaces, t3os: true }), /screen_info/);
  }
  assert.equal(m.pickScreen({ env: { DISPLAY: ":99" }, spaces, t3os: false }), ":99", "elsewhere :99 is any display");
  assert.throws(() => m.pickScreen({ env: {}, spaces, t3os: false }), /--screen :N/);
  assert.throws(() => m.pickScreen({ asked: ":99", env: {}, spaces, t3os: true }), /shared screen/);
  assert.throws(() => m.pickScreen({ env: { DISPLAY: "localhost:10.0" }, spaces, t3os: false }), /another computer/, "over SSH that is the user's own screen");
  assert.throws(() => m.pickScreen({ asked: "101", env: {}, spaces, t3os: false }), /takes an X display/);
});

test("the recorder does not inherit what t3os uses to stop a session's programs", () => {
  const env = m.recorderEnv({ PATH: "/bin", HOME: "/h", DISPLAY: ":101", CLAUDE_CODE_SESSION_ID: "a", CODEX_THREAD_ID: "b", CLIPY_SESSION_FILE: "/f", CLIPY_MODEL_API_KEY: "k", CLIPY_LOCAL_CONFIG: "/c" }, "/w");
  assert.deepEqual(env, { PATH: "/bin", HOME: "/h", CLIPY_LOCAL_CONFIG: join("/w", "no-settings.json") }, "and no model provider");
});

test("the agent is told when a recording ended before stop", () => {
  assert.deepEqual(m.endedEarly([{ startMs: 0, text: "Narration: Did it" }]), []);
  assert.match(m.endedEarly([{ startMs: 4000, text: "Narration: [auto] session auto-stopped at the 4s max duration" }])[0], /time limit/);
  assert.match(m.endedEarly([{ startMs: 4000, text: "Narration: [auto] screen capture stopped: gone" }])[0], /ended early/);
});

test("marks become captions", () => {
  const captions = m.captionsFrom(
    [
      { startMs: 0, text: "Narration: [verification] 2 driver-attested: 1 passed, 1 failed" },
      { startMs: 4000, text: "Narration: Saved it [≈ ASSERT driver-attested; observed=ok]" },
      { startMs: 2000, text: "Narration: Opened   the form" },
      { startMs: 6000, text: "Narration: [auto] window resized to 10x10" },
      { startMs: 9000, text: "Narration: The total is right [≈ FAILED driver-attested; observed=items[0]=$0]" },
      { startMs: 99_000, text: "Narration: after the end" },
    ],
    12_000,
    "Change\n the address",
  );
  assert.deepEqual(captions, [
    { startMs: 0, endMs: 1000, text: "Change the address" },
    { startMs: 1000, endMs: 3000, text: "Opened the form" }, // marks 2 s apart share the time between them
    { startMs: 3000, endMs: 5500, text: "Saved it" }, // from the step before it to just after its mark
    { startMs: 5500, endMs: 12_000, text: "The total is right (failed)" },
  ]);
  assert.deepEqual(m.captionsFrom([], 9000), []);
  assert.deepEqual(m.captionsFrom([], 9000, "Only a title"), [{ startMs: 0, endMs: 9000, text: "Only a title" }]);

  const ass = m.assFile([{ startMs: 61_230, endMs: 3_600_000, text: "{\\b1}bold\\N" }], { width: 1440, height: 900, bar: 78, font: 24 });
  assert.match(ass, /Dialogue: 0,0:01:01\.23,1:00:00\.00,Mark,,0,0,0,,\{\\pos\(720,939\)\}\(\/b1\)bold\/N$/m, "a mark cannot carry subtitle commands");
  const long = m.assFile([{ startMs: 0, endMs: 1000, text: "word ".repeat(200) }], { width: 1440, height: 900, bar: 78, font: 24 });
  assert.match(long, /word…$/m);
});

test("each change and caption is kept for a while, and the waiting is not", () => {
  assert.deepEqual(m.partsToKeep([10, 11.5, 30], 31), [[0, 2], [9.9, 13.5], [29.9, 31]]);
  assert.deepEqual(m.partsToKeep([], 1), [[0, 1]]);
});

const hasFfmpeg = ["ffmpeg", "ffprobe"].every((cmd) => spawnSync(cmd, ["-version"]).status === 0);
test("the short video leaves out the waiting and keeps the changes", { skip: hasFfmpeg ? false : "needs ffmpeg" }, (t) => {
  const dir = temp(t);
  // 20 s: a still picture, a box from second 10, a 2 px "text cursor" that
  // blinks all the time and must not keep the still parts in, and at second 13
  // a small dot, too small to count as a change by itself.
  const source = [
    "color=c=white:s=640x400:r=30:d=20",
    "drawbox=x=300:y=150:w=2:h=18:color=black:t=fill:enable='lt(mod(t,1),0.5)'",
    "drawbox=x=40:y=40:w=120:h=80:color=red:t=fill:enable='gte(t,10)'",
    "drawbox=x=500:y=300:w=8:h=8:color=black:t=fill:enable='gte(t,13)'",
  ].join(",");
  const made = spawnSync("ffmpeg", ["-v", "error", "-f", "lavfi", "-i", source, "-pix_fmt", "yuv420p", join(dir, "recording.mp4")], { encoding: "utf8" });
  assert.equal(made.status, 0, made.stderr);
  writeFileSync(join(dir, "metadata.json"), JSON.stringify({ title: "It's a test: 100%" }));
  writeFileSync(join(dir, "transcript.json"), JSON.stringify({ segments: [{ startMs: 14_000, endMs: 16_000, text: "Narration: The box is red" }] }));
  const { short, durationMs, overview } = m.makeShort(dir);
  // The title, the caption, the box, the mark and the last half second.
  const expected = (4 * m.HOLD_SEC + 0.5 + m.END_SEC) * 1000;
  assert.ok(durationMs >= expected - 500 && durationMs <= expected + 1500, `short video is ${durationMs} ms`);
  const dot = spawnSync("ffmpeg", ["-v", "error", "-sseof", "-1", "-i", short, "-vf", "crop=2:2:503:303,format=gray", "-frames:v", "1", "-f", "rawvideo", "-"]);
  assert.ok(dot.stdout.length > 0 && dot.stdout[0] < 80, "the last picture shows what was on the screen at the mark");
  assert.deepEqual(overview, [join(dir, "overview-1.jpg")]);
  assert.ok(existsSync(short));
  assert.ok(!existsSync(join(dir, "captions.ass")), "no work files are left behind");
  assert.throws(() => m.makeShort(join(dir, "nothing-here")), /no recording\.mp4/);
});

test("the commands drive a local CLI session, one per agent session", linux, (t) => {
  const dir = temp(t);
  const log = join(dir, "log");
  const out = join(dir, "take");
  const fake = join(dir, "fake-clipy.mjs");
  writeFileSync(
    fake,
    `import { appendFileSync, mkdirSync } from "node:fs";
const args = process.argv.slice(2);
appendFileSync(${JSON.stringify(log)}, JSON.stringify({ args, cwd: process.cwd(), display: process.env.DISPLAY ?? null }) + "\\n");
if (args[1] === "start") mkdirSync(${JSON.stringify(out)});
console.log(JSON.stringify(args[1] === "start" ? { state: "recording", xDisplay: ":7", maxSec: 60, out: ${JSON.stringify(out)} } : args[1] === "abort" ? { state: "aborted" } : { tMs: 1500, text: args[1] }));`,
  );
  const run = (id, ...args) => {
    const r = spawnSync(process.execPath, [script, ...args], {
      encoding: "utf8",
      env: { ...process.env, CLIPY_COMMAND: `${process.execPath} ${fake}`, XDG_STATE_HOME: join(dir, "state"), CLAUDE_CODE_SESSION_ID: id, CODEX_THREAD_ID: "", T3OS_AGENT: "", DISPLAY: ":7" },
    });
    return { code: r.status, ...JSON.parse(r.stdout) };
  };
  assert.equal(run("one", "start").code, 2, "a title is required");
  assert.equal(run("one", "start", "--title", "x", "--max", "9999").code, 2);
  assert.match(run("one", "mark", "too early").error, /Run start first/);
  const started = run("one", "start", "--title", "A job", "--max", "60");
  assert.deepEqual({ ...started }, { code: 0, state: "recording", screen: ":7", stopsAfterSec: 60, folder: out, uploaded: false });
  assert.equal(run("one", "mark", "Did it").atSec, 1.5);
  assert.match(run("two", "mark", "Not mine").error, /Run start first/, "another session does not see it");
  assert.equal(run("one", "mark", "- a list item").code, 2);
  assert.equal(run("one", "cancel").state, "cancelled");
  assert.ok(!existsSync(out), "cancel leaves no empty folder");
  assert.equal(run("one", "status").state, "none");

  const calls = readFileSync(log, "utf8").trim().split("\n").map((l) => JSON.parse(l));
  assert.deepEqual(calls[0].args, ["session", "start", "--source", "screen", "--x-display", ":7", "--local", "--max", "60", "--title=A job", "--json"]);
  assert.ok(calls.every((c) => c.display === null), "the recorder does not inherit DISPLAY");
  assert.equal(new Set(calls.map((c) => c.cwd)).size, 1);
});
