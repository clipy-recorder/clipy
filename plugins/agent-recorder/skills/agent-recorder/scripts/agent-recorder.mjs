#!/usr/bin/env node
/**
 * Lets an AI agent on Linux record its own private screen while it works and
 * hand its user a short video at the end. A thin layer over the Clipy CLI's
 * local sessions: nothing here uploads anything.
 *
 *   start --title "<what you are doing>" [--max <seconds>] [--screen :N]
 *   mark "<what just happened>" [--observed "<value>" --verdict pass|fail]
 *   stop | cancel | status
 *   short <recording folder>     make the short video again
 *
 * mark, stop, cancel and status take --screen too. They need it only without
 * an agent session id, when the screen is not the one in DISPLAY.
 *
 * What it adds to `clipy session --source screen --local`:
 * - it finds the agent's own screen on t3os, and refuses the shared one;
 * - each agent session has its own recording, also when two agents work in
 *   the same folder;
 * - the recording is kept when the agent's session, and so its screen, ends;
 * - it makes short.mp4: the waiting cut out, the marks shown as captions.
 *
 * Every command prints one JSON object. Node.js only, no packages.
 */
import { spawnSync } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir, hostname } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const MIN_CLI = "0.26.0";
const PINNED_CLI = ["npx", "-y", "@clipy/cli@0.28.0"];
const SPACES = "/tmp/t3os-spaces";
/** t3os's always-on screen. People and every agent can use it. */
const T3OS_SHARED_SCREEN = 99;
const DEFAULT_MAX_SEC = 600;
const MAX_SEC = 1800;

export class UsageError extends Error {}

// ---------------------------------------------------------------- the screen

/**
 * The id of the agent session that runs this. An agent started by another
 * agent inherits both ids, and t3os says which one is its own (T3OS_AGENT).
 */
export function sessionKey(env) {
  const claude = env.CLAUDE_CODE_SESSION_ID || "";
  const codex = env.CODEX_THREAD_ID || "";
  const key = env.T3OS_AGENT === "codex" ? codex : env.T3OS_AGENT === "claude" ? claude : claude || codex;
  return /^[A-Za-z0-9-]{1,64}$/.test(key) ? key : "";
}

/**
 * The screen t3os gave this agent session. Every account can write to /tmp,
 * so only this user's own folder counts, as in t3os's agent-shell.sh.
 */
export function t3osScreen(key, spaces = SPACES) {
  if (!key) return null;
  try {
    const folder = lstatSync(spaces);
    if (!folder.isDirectory() || folder.uid !== process.getuid()) return null;
    const screen = readFileSync(join(spaces, "by-key", key), "utf8").trim();
    return /^:1\d\d$/.test(screen) ? screen : null;
  } catch {
    return null;
  }
}

export function onT3os(spaces = SPACES) {
  return existsSync("/etc/t3os") || existsSync(spaces);
}

/**
 * Which screen to record. Throws with what to do when there is none.
 *
 * With a session id on t3os, only the screen that t3os gave that session
 * counts: DISPLAY can still name the screen of the agent that started this
 * one, or the user's own screen over SSH.
 */
export function pickScreen({ asked, env, spaces = SPACES, t3os = onT3os(spaces) }) {
  const local = (display) => /^:(\d+)(\.\d+)?$/.exec(display);
  if (asked !== undefined) {
    if (!local(asked)) throw new UsageError(`--screen takes an X display such as :101 (got "${asked}")`);
    if (t3os && Number(local(asked)[1]) === T3OS_SHARED_SCREEN) throw new Error(`${asked} is the shared screen of t3os. It is not recorded, because other people and agents use it.`);
    return asked;
  }
  const key = sessionKey(env);
  const own = t3osScreen(key, spaces);
  if (own) return own;
  const inherited = (env.DISPLAY || "").trim();
  if (t3os && (key || !local(inherited) || Number(local(inherited)[1]) === T3OS_SHARED_SCREEN)) {
    throw new Error(
      "you have no screen of your own yet. Call the desktop tool screen_info, wait for its reply, then run start again. " +
        "The shared screen :99 is not recorded, because other people and agents use it.",
    );
  }
  if (!inherited) {
    throw new Error("there is no screen to record: DISPLAY is not set. Start the app on an X display and pass it with --screen :N.");
  }
  if (!local(inherited)) {
    throw new Error(`DISPLAY is ${inherited}, a screen on another computer, so it is not recorded. Pass a screen of this computer with --screen :N.`);
  }
  return inherited;
}

// ----------------------------------------------------------------- the CLI

/**
 * The environment for the recorder. When an agent session ends, t3os stops
 * every program that was started with that session's screen or id. The
 * recorder has to outlive the session for a moment to save the video, so it
 * gets neither. The screen is passed as --x-display instead.
 *
 * It also runs without the user's Clipy settings: with a model provider set
 * up there, the marks would go to that provider, and nothing may leave this
 * computer here. A settings file that does not exist means no provider.
 */
export function recorderEnv(env, cwd) {
  const out = { ...env, CLIPY_LOCAL_CONFIG: join(cwd, "no-settings.json") };
  for (const name of Object.keys(out)) if (/^CLIPY_(MODEL|TRANSCRIBE)/.test(name)) delete out[name];
  for (const name of ["DISPLAY", "WAYLAND_DISPLAY", "CLAUDE_CODE_SESSION_ID", "CODEX_THREAD_ID", "T3OS_SCREEN", "BASH_ENV", "CLIPY_SESSION_FILE"]) {
    delete out[name];
  }
  return out;
}

function atLeast(version, min) {
  const [a, b] = [version, min].map((v) => v.split(".").map(Number));
  for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i] > b[i];
  return true;
}

function findCli(env) {
  if (env.CLIPY_COMMAND) return env.CLIPY_COMMAND.split(" ");
  const installed = spawnSync("clipy", ["--version"], { encoding: "utf8", env });
  const version = /\d+\.\d+\.\d+/.exec(installed.stdout || "")?.[0];
  return version && atLeast(version, MIN_CLI) ? ["clipy"] : PINNED_CLI;
}

/** Runs one CLI command in this agent session's folder and returns its JSON. */
function clipy(cli, args, cwd, timeoutMs = 120_000) {
  const r = spawnSync(cli[0], [...cli.slice(1), ...args, "--json"], {
    cwd,
    env: recorderEnv(process.env, cwd),
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: 64 * 1024 * 1024,
  });
  let json = null;
  try {
    json = JSON.parse(r.stdout);
  } catch {
    // an error without JSON: its message is on stderr
  }
  if (r.status !== 0 || !json) {
    const finishing = json?.state === "finishing" ? "the recording is already being saved. Run stop to get it." : "";
    const said = (json?.error || finishing || r.stderr || r.error?.message || "the Clipy command line failed").trim();
    throw new Error(said.replace(/^error:\s*/i, ""));
  }
  return json;
}

/** Whether the CLI still records or saves in this folder. Unknown counts as yes. */
function isActive(cwd) {
  try {
    return !["none", "done", "failed", "aborted", "dead"].includes(clipy(findCli(process.env), ["session", "status"], cwd).state);
  } catch {
    return true;
  }
}

/** One folder per agent session: the CLI keeps one recording per folder. */
function workFolder(env, screen) {
  const id = sessionKey(env) || `screen-${(screen || "").replace(/\D+/g, "-").replace(/^-|-$/g, "")}`;
  return join(env.XDG_STATE_HOME || join(homedir(), ".local", "state"), "clipy-agent-recorder", id);
}

// --------------------------------------------------------- the short video

/** How long a caption stays after its mark, so the result is seen with it. */
const AFTER_MARK_MS = 1500;
/** How long the title is shown at the start. */
const TITLE_MS = 2000;

const isAuto = (text) => /^\[(auto|verification)\]/.test(text);

/** The notes of a recording in order, on one line each: the agent's marks and Clipy's own. */
function notesFrom(segments, durationMs) {
  return segments
    .filter((s) => typeof s?.text === "string" && Number.isFinite(s.startMs) && s.startMs < durationMs)
    .map((s) => ({ atMs: Math.max(0, s.startMs), text: s.text.replace(/^\s*Narration:\s*/, "").replace(/\s+/g, " ").trim() }))
    .filter((s) => s.text)
    .sort((a, b) => a.atMs - b.atMs);
}

/** What the agent has to know when a recording did not run until `stop`. */
export function endedEarly(segments) {
  const auto = notesFrom(segments, Infinity).filter((n) => isAuto(n.text)).map((n) => n.text);
  if (auto.some((t) => t.includes("auto-stopped"))) return ["the recording ended at its time limit, so what you did after that is not in it"];
  if (auto.some((t) => t.includes("capture stopped"))) return ["the recording ended early, because the screen closed or could not be recorded any more"];
  return [];
}

/**
 * Marks as captions. An agent marks a step when it is done, so a caption runs
 * from the step before it to just after its own mark: the viewer reads what
 * happens while it happens. The last one stays to the end. Notes that Clipy
 * adds by itself are left out.
 */
export function captionsFrom(segments, durationMs, title = "") {
  const marks = notesFrom(segments, durationMs).filter((n) => !isAuto(n.text));
  const captions = [];
  let from = 0;
  if (title.trim()) {
    from = marks.length > 0 ? Math.min(TITLE_MS, Math.round(marks[0].atMs / 2)) : durationMs;
    captions.push({ startMs: 0, endMs: from, text: title.trim().replace(/\s+/g, " ") });
  }
  marks.forEach((mark, i) => {
    const next = marks[i + 1];
    // Two marks close together share the time between them.
    const to = next ? Math.min(mark.atMs + AFTER_MARK_MS, Math.round((mark.atMs + next.atMs) / 2)) : durationMs;
    // The CLI notes who checked a mark. The caption keeps only a failure.
    const text = mark.text.replace(/\s*\[≈ (?:FAILED|✗).*\]$/, " (failed)").replace(/\s*\[≈ .*\]$/, "");
    captions.push({ startMs: from, endMs: to, text });
    from = to;
  });
  return captions.filter((c) => c.endMs > c.startMs);
}

/** An ASS subtitle file that writes the captions into the bar under the picture. */
export function assFile(captions, { width, height, bar, font }) {
  const time = (ms) => {
    const cs = Math.max(0, Math.round(ms / 10));
    const pad = (n) => String(n).padStart(2, "0");
    return `${Math.floor(cs / 360000)}:${pad(Math.floor(cs / 6000) % 60)}:${pad(Math.floor(cs / 100) % 60)}.${pad(cs % 100)}`;
  };
  // Two lines fit in the bar. A backslash or a brace would be read as a command.
  const limit = Math.floor((width / (font * 0.55)) * 1.8);
  const clean = (text) => {
    const plain = text.replace(/\\/g, "/").replace(/\{/g, "(").replace(/\}/g, ")");
    return plain.length > limit ? `${plain.slice(0, limit - 1).trimEnd()}…` : plain;
  };
  return [
    "[Script Info]",
    "ScriptType: v4.00+",
    `PlayResX: ${width}`,
    `PlayResY: ${height + bar}`,
    "WrapStyle: 0",
    "",
    "[V4+ Styles]",
    "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding",
    `Style: Mark,sans-serif,${font},&H00FFFFFF,&H00FFFFFF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,0,0,5,${font},${font},0,1`,
    "",
    "[Events]",
    "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text",
    ...captions.map((c) => `Dialogue: 0,${time(c.startMs)},${time(c.endMs)},Mark,,0,0,0,,{\\pos(${width / 2},${height + bar / 2})}${clean(c.text)}`),
    "",
  ].join("\n");
}

export const SHORT_FPS = 30;
/** How long each new picture and caption stays, at least. */
export const HOLD_SEC = 2;
/** How long the last picture stays, with the last caption: the result. */
export const END_SEC = 3;

/** How often the picture is compared to find changes. */
const LOOK_FPS = 10;

/**
 * The filter that lets only new pictures through. A picture is new when more
 * than a few small blocks changed since the last new one, so a blinking text
 * cursor or a clock alone does not count.
 */
export function changesFilter({ width, height }) {
  const blocks = Math.floor(width / 16) * Math.floor(height / 16);
  return `fps=${LOOK_FPS},mpdecimate=hi=${64 * 255}:lo=${64 * 5}:frac=${(30 / blocks).toFixed(6)},showinfo`;
}

/** The parts of the recording to keep, in seconds: each change and HOLD_SEC after it. */
export function partsToKeep(changes, durationSec) {
  const parts = [];
  for (const at of [0, ...changes].sort((a, b) => a - b)) {
    const from = Math.max(0, at - 1 / LOOK_FPS);
    const to = Math.min(durationSec, at + HOLD_SEC);
    const last = parts.at(-1);
    if (last && from <= last[1]) last[1] = Math.max(last[1], to);
    else if (to > from) parts.push([from, to]);
  }
  return parts;
}

function findChanges(dir, size) {
  const r = spawnSync("ffmpeg", ["-hide_banner", "-nostats", "-i", "recording.mp4", "-an", "-vf", changesFilter(size), "-f", "null", "-"], {
    cwd: dir,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  if (r.status !== 0) throw new Error((r.stderr || r.error?.message || "ffmpeg failed").trim().split("\n").pop());
  return [...r.stderr.matchAll(/\bpts_time:\s*([\d.]+)/g)].map((m) => Number(m[1]));
}

/** The filter that writes the captions, cuts the waiting and holds the end. */
export function shortFilter({ parts, bar }) {
  return [
    `fps=${SHORT_FPS}`,
    ...(bar ? [`pad=iw:ih+${bar}:0:0:color=0x16181d`, "ass=captions.ass"] : []),
    `select='${parts.map(([from, to]) => `between(t,${from.toFixed(3)},${to.toFixed(3)})`).join("+")}'`,
    `setpts=N/${SHORT_FPS}/TB`,
    `tpad=stop_mode=clone:stop_duration=${END_SEC}`,
    "format=yuv420p",
  ].join(",");
}

function probe(file) {
  const r = spawnSync(
    "ffprobe",
    ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height:format=duration", "-of", "json", file],
    { encoding: "utf8" },
  );
  if (r.status !== 0) throw new Error((r.stderr || "ffprobe is missing").trim());
  const j = JSON.parse(r.stdout);
  return { width: j.streams[0].width, height: j.streams[0].height, durationMs: Math.round(Number(j.format.duration) * 1000) };
}

/**
 * Pictures of the short video, one every two seconds, 20 to a sheet, so the
 * agent can look through all of it before it hands it over.
 */
function makeOverview(dir) {
  for (const name of readdirSync(dir)) if (/^overview-\d+\.jpg$/.test(name)) rmSync(join(dir, name));
  const r = spawnSync(
    "ffmpeg",
    ["-hide_banner", "-loglevel", "error", "-y", "-i", "short.mp4", "-vf", "fps=1/2:round=up,scale=480:-2,tile=4x5:padding=6", "-q:v", "4", "overview-%d.jpg"],
    { cwd: dir, encoding: "utf8" },
  );
  if (r.status !== 0) throw new Error((r.stderr || "ffmpeg failed").trim().split("\n").pop());
  return readdirSync(dir).filter((name) => /^overview-\d+\.jpg$/.test(name)).sort((a, b) => parseInt(a.slice(9), 10) - parseInt(b.slice(9), 10)).map((name) => join(dir, name));
}

/** Writes short.mp4 next to recording.mp4. The full recording is not changed. */
export function makeShort(dir) {
  const video = join(dir, "recording.mp4");
  if (!existsSync(video)) throw new Error(`there is no recording.mp4 in ${dir}`);
  const { width, height, durationMs } = probe(video);
  const read = (name) => {
    try {
      return JSON.parse(readFileSync(join(dir, name), "utf8"));
    } catch {
      return {}; // no marks or no title: the short video goes without them
    }
  };
  const font = Math.max(16, Math.round(width / 60));
  const bar = Math.round(font * 1.6) * 2;
  const segments = read("transcript.json").segments ?? [];
  const captions = captionsFrom(segments, durationMs, String(read("metadata.json").title ?? ""));
  const ass = join(dir, "captions.ass");
  const changes = findChanges(dir, { width, height });
  // A result can be too small to count as a change, such as one digit. So the
  // picture at each mark and at the end is always kept.
  const always = [...captions.map((c) => c.startMs), ...notesFrom(segments, durationMs).map((n) => n.atMs), Math.max(0, durationMs - 500)];
  const parts = partsToKeep([...changes, ...always.map((ms) => ms / 1000)], durationMs / 1000);
  const run = (withCaptions) =>
    // The folder is the working directory, so no path needs escaping in the filter.
    spawnSync(
      "ffmpeg",
      ["-hide_banner", "-loglevel", "error", "-y", "-i", "recording.mp4", "-vf", shortFilter({ parts, bar: withCaptions ? bar : 0 }),
        "-an", "-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-movflags", "+faststart", "short.mp4"],
      { cwd: dir, encoding: "utf8" },
    );
  try {
    let r = null;
    if (captions.length > 0) {
      writeFileSync(ass, assFile(captions, { width, height, bar, font }), { mode: 0o600 });
      r = run(true);
    }
    // An ffmpeg without libass cannot draw captions. The short video still helps.
    if (!r || r.status !== 0) r = run(false);
    if (r.status !== 0) throw new Error((r.stderr || r.error?.message || "ffmpeg failed").trim().split("\n").pop());
  } finally {
    rmSync(ass, { force: true });
  }
  const short = join(dir, "short.mp4");
  return { short, durationMs: probe(short).durationMs, overview: makeOverview(dir), warnings: endedEarly(segments) };
}

// ---------------------------------------------------------------- commands

const seconds = (ms) => Math.round(ms / 100) / 10;

/** Quotes a path for the shell only when it needs it. */
const quoted = (path) => (/^[\w@%+=:,./-]+$/.test(path) ? path : `'${path.replace(/'/g, `'\\''`)}'`);

function start(args, screen) {
  let title, max = DEFAULT_MAX_SEC;
  for (let i = 0; i < args.length; i += 2) {
    const value = args[i + 1];
    if (value === undefined) throw new UsageError(`${args[i]} needs a value`);
    if (args[i] === "--title") title = value;
    else if (args[i] === "--max") max = Number(value);
    else throw new UsageError(`start does not know ${args[i]}`);
  }
  if (!title?.trim()) throw new UsageError('start needs --title "<what you are doing>"');
  if (!Number.isInteger(max) || max < 1 || max > MAX_SEC) throw new UsageError(`--max takes 1 to ${MAX_SEC} seconds`);
  const display = pickScreen({ asked: screen, env: process.env });
  const cwd = workFolder(process.env, display);
  mkdirSync(cwd, { recursive: true, mode: 0o700 });
  const before = folderOf(cwd);
  let r;
  try {
    r = clipy(findCli(process.env), ["session", "start", "--source", "screen", "--x-display", display, "--local", "--max", String(max), `--title=${title.trim().replace(/\s+/g, " ")}`], cwd);
  } catch (e) {
    if (/already active/.test(e.message)) throw new Error("this session is already recording. Run stop or cancel first.");
    if (!before && !isActive(cwd)) rmSync(cwd, { recursive: true, force: true });
    throw e;
  }
  writeFileSync(join(cwd, "folder"), r.out);
  return {
    state: "recording", screen: r.xDisplay ?? display, stopsAfterSec: r.maxSec ?? max, folder: r.out, uploaded: false,
    ...(before && existsSync(join(before, "recording.mp4")) ? { warnings: [`your earlier recording ended by itself and is saved in ${before}. Make its short video with the short command.`] } : {}),
  };
}

/** The folder the recording is saved in, or "" when start did not get to note it. */
function folderOf(cwd) {
  try {
    return readFileSync(join(cwd, "folder"), "utf8");
  } catch {
    return "";
  }
}

/** This session's recording: where its CLI session runs, and where it is saved. */
function openRecording(screen) {
  const byKey = sessionKey(process.env) !== "";
  const cwd = workFolder(process.env, byKey ? "" : pickScreen({ asked: screen, env: process.env }));
  // The folder of a start that was interrupted is there too, so its recording can be stopped.
  if (!existsSync(cwd)) throw new Error("this session has no recording. Run start first.");
  return { cwd, folder: folderOf(cwd) };
}

/** A recording that ended by itself (its time limit, or its screen closed) and is complete. */
function savedRecording(folder) {
  if (!folder) return null;
  const [video, arec] = [join(folder, "recording.mp4"), join(folder, "recording.arec")];
  if (!existsSync(video) || !existsSync(arec) || /^- Status: Preparing/m.test(readFileSync(arec, "utf8"))) return null;
  return { dir: folder, video, arec, durationMs: probe(video).durationMs };
}

function mark(args, screen) {
  if (!args[0]?.trim() || args[0].startsWith("--")) throw new UsageError('mark needs a text first: mark "opened the settings page"');
  if (args[0].trim().startsWith("-")) throw new UsageError("a mark cannot begin with a dash");
  const { cwd, folder } = openRecording(screen);
  // A mark on a recording that already ended would make the CLI forget it.
  if (folder && existsSync(join(folder, "recording.mp4"))) {
    throw new Error("the recording has already ended (its time limit, or its screen closed) and is saved. Run stop to get it.");
  }
  const r = clipy(findCli(process.env), ["mark", ...args], cwd);
  return { state: "recording", atSec: seconds(r.tMs ?? 0), text: r.text ?? args[0] };
}

function cancel(screen) {
  const { cwd, folder } = openRecording(screen);
  try {
    clipy(findCli(process.env), ["session", "abort"], cwd);
  } catch (e) {
    if (isActive(cwd)) throw e;
  }
  rmSync(cwd, { recursive: true, force: true });
  if (folder && existsSync(join(folder, "recording.mp4"))) {
    return { state: "already saved", folder, note: "the recording had already ended by itself, so it was saved and not thrown away. Nothing deletes it: its folder has to be deleted." };
  }
  try {
    if (folder) rmdirSync(folder); // the empty folder that start made
  } catch {
    // gone already, or not empty
  }
  return { state: "cancelled" };
}

function stop(screen) {
  const { cwd, folder } = openRecording(screen);
  let r;
  try {
    r = clipy(findCli(process.env), ["session", "stop", "--local"], cwd, 660_000);
  } catch (e) {
    r = savedRecording(folder);
    if (!r) {
      // Forget the recording only when nothing records any more.
      if (!isActive(cwd)) rmSync(cwd, { recursive: true, force: true });
      throw e;
    }
  }
  writeFileSync(join(cwd, "folder"), r.dir);
  const warnings = [...(r.warnings ?? [])];
  let short = null;
  try {
    short = makeShort(r.dir);
    warnings.push(...short.warnings);
  } catch (e) {
    warnings.push(`the short video could not be made: ${e.message}`);
  }
  // Last, so that a stop that was interrupted here can be run again.
  rmSync(cwd, { recursive: true, force: true });
  const video = short?.short ?? r.video;
  return {
    state: "done",
    video,
    lengthSec: seconds(short?.durationMs ?? r.durationMs),
    ...(short ? { overview: short.overview } : {}),
    fullVideo: r.video,
    fullLengthSec: seconds(r.durationMs),
    arec: r.arec,
    folder: r.dir,
    copyCommand: `scp ${hostname()}:${quoted(video)} .`,
    uploaded: false,
    ...(warnings.length ? { warnings } : {}),
  };
}

function main([command, ...rest]) {
  if (process.platform !== "linux") {
    throw new Error("agent-recorder records an agent's own screen on Linux. On a Mac or Windows PC, use Clipy's record plugin.");
  }
  const at = rest.indexOf("--screen");
  const screen = at < 0 ? undefined : (rest[at + 1] ?? "");
  const args = at < 0 ? rest : rest.filter((_, i) => i !== at && i !== at + 1);
  switch (command) {
    case "start":
      return start(args, screen);
    case "mark":
      return mark(args, screen);
    case "stop":
      return stop(screen);
    case "cancel":
      return cancel(screen);
    case "status": {
      let recording;
      try {
        recording = openRecording(screen);
      } catch {
        return { state: "none" };
      }
      const r = clipy(findCli(process.env), ["session", "status"], recording.cwd);
      return { state: r.state, elapsedSec: r.elapsedSec, stopsAfterSec: r.maxSec, folder: recording.folder };
    }
    case "short": {
      if (!args[0]) throw new UsageError("short needs the folder of a recording");
      const { short, durationMs, overview, warnings } = makeShort(resolve(args[0]));
      return { video: short, lengthSec: seconds(durationMs), overview, ...(warnings.length ? { warnings } : {}) };
    }
    default:
      throw new UsageError("use start, mark, stop, cancel, status or short");
  }
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    process.stdout.write(`${JSON.stringify(main(process.argv.slice(2)), null, 2)}\n`);
  } catch (e) {
    process.stdout.write(`${JSON.stringify({ state: "error", error: e.message }, null, 2)}\n`);
    process.exitCode = e instanceof UsageError ? 2 : 1;
  }
}
