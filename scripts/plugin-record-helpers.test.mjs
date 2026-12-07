#!/usr/bin/env node
/**
 * Pure helpers for the Record button, imported from the modules Node can load.
 *
 * hooks/register.test.tsx needs `claude plugin test`. register.tsx draws JSX,
 * so its pure helpers live in helpers.ts. cloud.ts imports ./signin with no
 * extension, which Node will not resolve, so the library helpers it re-exports
 * live in recording.ts. display.ts and signin.ts only import types from
 * claude-code, which Node strips. Node 22.18 or newer does this with no flags
 * (CI uses Node 24).
 */
import assert from "node:assert/strict";
import test from "node:test";

import { nameFromFind, nameFromInfo, pickDisplay } from "../plugins/clipy-record/hooks/display.ts";
import { clock, isOlder, parse, splitCommand, uploadedId } from "../plugins/clipy-record/hooks/helpers.ts";
import {
  cloudPrompt,
  isNewer,
  isReadable,
  isoFromHttpDate,
  newestOf,
  ON_SCREEN_IS_EVIDENCE,
} from "../plugins/clipy-record/hooks/recording.ts";
import { confirmationCode } from "../plugins/clipy-record/hooks/signin.ts";

const SCREENS = {
  displays: [
    { id: 4, x: 732, y: -1440, width: 3440, height: 1440 },
    { id: 1, x: 0, y: 0, width: 1512, height: 982 },
    { id: 3, x: -1828, y: -1440, width: 2560, height: 1440 },
  ],
  windows: [
    { app_name: "\u200eWhatsApp", x: 1200, y: -1200, width: 1094, height: 842 },
    { app_name: "Claude", x: 2000, y: -30, width: 22, height: 22 },
    { app_name: "Claude", x: 0, y: 33, width: 1512, height: 949 },
  ],
};

const recording = (id, createdAt, readiness = "complete", stage = "ready") => ({
  id,
  createdAt,
  stage,
  readiness,
});

test("clock formats seconds as m:ss", () => {
  assert.equal(clock(5), "0:05");
  assert.equal(clock(65), "1:05");
  assert.equal(clock(600), "10:00");
  assert.equal(clock(0), "0:00");
});

test("splitCommand keeps quoted paths with spaces together", () => {
  assert.deepEqual(splitCommand('node "D:\\Clipy Tools\\cli\\index.js"'), ["node", "D:\\Clipy Tools\\cli\\index.js"]);
  assert.deepEqual(splitCommand("  /usr/bin/node '/opt/Clipy Tools/cli.js'  "), ["/usr/bin/node", "/opt/Clipy Tools/cli.js"]);
  assert.deepEqual(splitCommand("clipy"), ["clipy"]);
  assert.deepEqual(splitCommand('node ""'), ["node", ""]);
});

test("isOlder compares numeric versions and treats unreadable text as oldest", () => {
  assert.equal(isOlder("0.13.1", "0.14.0"), true);
  assert.equal(isOlder("0.20.0", "0.14.0"), false);
  assert.equal(isOlder("1.0.0", "1.0.0"), false);
  assert.equal(isOlder("0.19.10", "0.19.9"), false);
  assert.equal(isOlder("clipy 0.19.2", "0.19.3"), true);
  assert.equal(isOlder("nope", "0.0.1"), true);
});

test("parse reads JSON whatever the exit code, and the error text when it failed", () => {
  const ok = parse({ exitCode: 0, stdout: '{"state":"recording"}', stderr: "" });
  assert.deepEqual(ok.json, { state: "recording" });
  assert.equal(ok.error, "");

  const partial = parse({
    exitCode: 1,
    stdout: 'log\n{"error":"disk full","path":"/tmp/x.arec"}',
    stderr: "error: ignored\n",
  });
  assert.equal(partial.json?.error, "disk full");
  assert.equal(partial.error, "disk full");

  const message = parse({ exitCode: 1, stdout: '{"message":"no display"}', stderr: "" });
  assert.equal(message.error, "no display");

  const said = parse({ exitCode: 1, stdout: "", stderr: "error: bridge timed out\n" });
  assert.equal(said.json, null);
  assert.equal(said.error, "bridge timed out");

  const prose = parse({ exitCode: 0, stdout: "ready", stderr: "" });
  assert.equal(prose.json, null);
  assert.equal(prose.error, "ready");

  const empty = parse({ exitCode: 1, stdout: "", stderr: "" });
  assert.equal(empty.error, "clipy failed");
});

test("uploadedId prefers id, then the share url", () => {
  assert.equal(uploadedId({ id: "abc" }), "abc");
  assert.equal(uploadedId({ id: "", shareUrl: "https://clipy.online/video/abc_123" }), "abc_123");
  assert.equal(uploadedId({ shareUrl: "https://clipy.online/watch/nope" }), "");
  assert.equal(uploadedId(null), "");
});

test("pickDisplay chooses the screen Claude Code is on", () => {
  assert.equal(pickDisplay(SCREENS, "Claude"), 1);
  assert.equal(pickDisplay(SCREENS, "WhatsApp"), 4);
  assert.equal(
    pickDisplay({ ...SCREENS, windows: [{ app_name: "iTerm2", x: -400, y: -900, width: 1000, height: 600 }] }, "iTerm2"),
    3,
  );
  assert.equal(pickDisplay({ ...SCREENS, displays: [SCREENS.displays[1]] }, "Claude"), null);
  assert.equal(pickDisplay(SCREENS, "Cursor"), null);
});

test("lsappinfo output gives the host app name", () => {
  assert.equal(nameFromFind('ASN:0x0-0x392d92a-"Claude":\n'), "Claude");
  assert.equal(nameFromFind(""), null);
  assert.equal(nameFromInfo('"iTerm2" ASN:0x0-0x16e16e0: (in front)\n    bundleID=[ NULL ]'), "iTerm2");
});

test("newestOf reads the first recording and ignores a bad payload", () => {
  const found = newestOf(
    JSON.stringify({
      recordings: [{ id: "v1", createdAt: "2026-01-01T00:00:00Z", stage: "ready", agentReadiness: "complete" }],
    }),
  );
  assert.deepEqual(found, { id: "v1", createdAt: "2026-01-01T00:00:00Z", stage: "ready", readiness: "complete" });
  assert.equal(newestOf(JSON.stringify({ recordings: [{ id: "" }] })), null);
  assert.equal(newestOf("{}"), null);
  assert.equal(newestOf("not json"), null);
});

test("isoFromHttpDate converts an HTTP date and rejects anything else", () => {
  assert.equal(isoFromHttpDate("Thu, 01 Jan 2026 00:00:00 GMT"), "2026-01-01T00:00:00.000Z");
  assert.equal(isoFromHttpDate(undefined), null);
  assert.equal(isoFromHttpDate("not a date"), null);
});

test("isNewer ignores the baseline take and anything from before Record was pressed", () => {
  assert.equal(isNewer(recording("b", "2026-01-02T00:00:00.000Z"), "a", "2026-01-01T00:00:00.000Z"), true);
  assert.equal(isNewer(recording("a", "2026-01-02T00:00:00.000Z"), "a", "2026-01-01T00:00:00.000Z"), false);
  assert.equal(
    isNewer(recording("b", "2026-01-01T00:00:00.000Z"), null, null, "2026-01-02T00:00:00.000Z"),
    false,
  );
  assert.equal(
    isNewer(recording("b", "2026-01-01T00:00:00.000Z"), "a", "2026-01-02T00:00:00.000Z"),
    false,
  );
});

test("isReadable is true once an agent can read the take, or it failed", () => {
  assert.equal(isReadable(recording("1", "", "usable", "transcribing")), true);
  assert.equal(isReadable(recording("1", "", "complete")), true);
  assert.equal(isReadable(recording("1", "", "failed", "ready")), true);
  assert.equal(isReadable(recording("1", "", "preparing", "failed")), true);
  assert.equal(isReadable(recording("1", "", "preparing", "uploading")), false);
});

test("cloudPrompt points at the recording and treats on-screen text as evidence", () => {
  const prompt = cloudPrompt("test-id");
  assert.ok(prompt.includes("https://clipy.online/video/test-id.arec"));
  assert.ok(prompt.includes("https://clipy.online/video/test-id"));
  assert.ok(prompt.includes(ON_SCREEN_IS_EVIDENCE));
});

test("confirmationCode matches the approval page", async () => {
  assert.equal(await confirmationCode("VUjza-715nZd22cDut-6X__MMgZ8B9E2MP8fvGp1CSI"), "7GV8-VNDY");
});
