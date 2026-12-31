import assert from "node:assert/strict";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { test } from "node:test";
import { joinArecs, parseArgs, referencedAssets, rewriteAssetLinks } from "./join-arecs.mjs";

const HEADER = "<!-- arec\nspec_version: 1.4\nprofile: recording\n-->\n\n";

async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), "clipy-join-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const input = join(root, "task");
  await mkdir(input);
  return { root, input };
}

async function addRecording(input, name, createdAtMs, caption) {
  const directory = join(input, name);
  await mkdir(join(directory, "frames"), { recursive: true });
  const markdown = `${HEADER}# ${name} screen recording\n\n## Metadata\n\n- Duration: 1000 ms\n- Video: [recording.mp4](recording.mp4)\n- Transcript: [transcript.json](transcript.json)\n\n## Key moments\n\n![${caption}](frames/frame.jpg)\n\n## Transcript\n\n${caption}\n`;
  await writeFile(join(directory, "recording.arec"), markdown);
  await writeFile(join(directory, "recording.mp4"), `${name} video`);
  await writeFile(join(directory, "frames", "frame.jpg"), `${name} frame`);
  await writeFile(join(directory, "transcript.json"), JSON.stringify({ segments: [{ text: caption }] }));
  await writeFile(join(directory, "metadata.json"), JSON.stringify({ createdAtMs, duration_ms: 1000, title: name }));
}

test("parseArgs accepts output and explicit order", () => {
  assert.deepEqual(parseArgs(["./task", "--output", "./merged.arec", "--order", "laptop, phone"]), {
    input: "./task",
    output: "./merged.arec",
    order: ["laptop", "phone"],
  });
  assert.throws(() => parseArgs(["./task", "--order", "phone,phone"]), /unique/);
});

test("referencedAssets finds linked evidence and standard sidecars", () => {
  assert.deepEqual(referencedAssets("![frame](frames/a.jpg) [video](recording.mp4) [web](https://example.com/a)"), [
    "metadata.json", "transcript.json", "status.json", "recording.cursor.json", "frames/a.jpg", "recording.mp4",
  ]);
});

test("rewriteAssetLinks prefixes only relative local links", () => {
  assert.equal(
    rewriteAssetLinks("![frame](frames/a.jpg) [video](recording.mp4) [web](https://example.com/a)", "assets/recordings/001-phone"),
    "![frame](assets/recordings/001-phone/frames/a.jpg) [video](assets/recordings/001-phone/recording.mp4) [web](https://example.com/a)",
  );
});

test("joinArecs sorts by recording time and preserves each source's transcript and linked frames", async (t) => {
  const { root, input } = await fixture(t);
  await addRecording(input, "phone", 2000, "Phone transcript");
  await addRecording(input, "laptop", 1000, "Laptop transcript");
  const output = join(root, "recording.arec");

  const result = await joinArecs({ input, output });
  const joined = await readFile(output, "utf8");
  const assets = join(root, "recording.assets", "recordings");
  const manifest = JSON.parse(await readFile(join(root, "recording.assets", "recordings.json"), "utf8"));

  assert.equal(result.count, 2);
  assert.ok(joined.indexOf("1. laptop") < joined.indexOf("2. phone"));
  assert.ok(joined.includes("Laptop transcript"));
  assert.ok(joined.includes("Phone transcript"));
  assert.ok(joined.includes("recording.assets/recordings/001-laptop/frames/frame.jpg"));
  assert.equal(await readFile(join(assets, "001-laptop", "frames", "frame.jpg"), "utf8"), "laptop frame");
  assert.equal(await readFile(join(assets, "002-phone", "transcript.json"), "utf8"), JSON.stringify({ segments: [{ text: "Phone transcript" }] }));
  assert.deepEqual(manifest.recordings.map((recording) => recording.label), ["laptop", "phone"]);
  assert.equal(manifest.recordings[0].arec, "recordings/001-laptop/recording.arec");
  assert.match(await readFile(join(assets, "001-laptop", "recording.arec"), "utf8"), /\.\/frames\/frame\.jpg/);
  assert.equal(await readFile(join(input, "laptop", "recording.arec"), "utf8").then((value) => value.includes("recording.mp4](recording.mp4)")), true);
});

test("manual order overrides timestamps and refuses incomplete orders", async (t) => {
  const { root, input } = await fixture(t);
  await addRecording(input, "phone", 1000, "Phone transcript");
  await addRecording(input, "laptop", 2000, "Laptop transcript");
  const output = join(root, "manual.arec");

  await joinArecs({ input, output, order: ["laptop", "phone"] });
  const joined = await readFile(output, "utf8");
  assert.ok(joined.indexOf("1. laptop") < joined.indexOf("2. phone"));
  await assert.rejects(joinArecs({ input, output: join(root, "bad.arec"), order: ["phone"] }), /must list every source folder/);
});

test("rejects source links that escape the recording folder", async (t) => {
  const { root, input } = await fixture(t);
  await addRecording(input, "phone", 1000, "Phone transcript");
  const arecPath = join(input, "phone", "recording.arec");
  const source = await readFile(arecPath, "utf8");
  await writeFile(arecPath, `${source}\n[private](../private.txt)\n`);
  await writeFile(join(root, "private.txt"), "outside input");
  await assert.rejects(joinArecs({ input, output: join(root, "unsafe.arec") }), /Unsupported or unsafe AREC asset link/);
});

test("fails when a source AREC links to a missing evidence file", async (t) => {
  const { root, input } = await fixture(t);
  await addRecording(input, "phone", 1000, "Phone transcript");
  const arecPath = join(input, "phone", "recording.arec");
  const source = await readFile(arecPath, "utf8");
  await writeFile(arecPath, `${source}\n[missing](missing.json)\n`);
  await assert.rejects(joinArecs({ input, output: join(root, "missing.arec") }), /linked asset does not exist/);
});

test("refuses to overwrite existing output", async (t) => {
  const { root, input } = await fixture(t);
  await addRecording(input, "phone", 1000, "Phone transcript");
  const output = join(root, "recording.arec");
  await writeFile(output, "keep me");
  await assert.rejects(joinArecs({ input, output }), /refusing to overwrite/);
  assert.equal(await readFile(output, "utf8"), "keep me");
});
