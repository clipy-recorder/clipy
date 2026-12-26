import { closeSync, mkdirSync, openSync, readSync, truncateSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { readWavInfo, wavFromPcm } from "../src/audio.js";
import { transcribeLocal } from "../src/local.js";
import { readPiece, type ReadSyncFn } from "../src/localWorker.js";
import { audioInput, tempDir } from "./helpers.js";

const enginePath = fileURLToPath(new URL("./fixtures/fake-engine.cjs", import.meta.url));

function fakeModelDir(): string {
  const root = tempDir();
  const dir = join(root, "english-fast");
  mkdirSync(dir);
  writeFileSync(join(dir, "model.int8.onnx"), "fake");
  writeFileSync(join(dir, "tokens.txt"), "a 0\n");
  writeFileSync(join(dir, ".installed.json"), JSON.stringify({ version: "parakeet-tdt-ctc-110m-en-int8-1" }));
  return root;
}

function pcmRamp(samples: number): Buffer {
  const buf = Buffer.alloc(samples * 2);
  for (let i = 0; i < samples; i++) buf.writeInt16LE(((i * 137) % 30_000) - 15_000, i * 2);
  return buf;
}

function expectedFloats(pcm: Buffer, startSample = 0, endSample = pcm.length / 2): Float32Array {
  const out = new Float32Array(endSample - startSample);
  for (let i = 0; i < out.length; i++) out[i] = pcm.readInt16LE((startSample + i) * 2) / 32768;
  return out;
}

function shortReader(maxBytesPerCall: number): ReadSyncFn {
  return (fd, buffer, offset, length, position) => readSync(fd, buffer, offset, Math.min(length, maxBytesPerCall), position);
}

describe("readPiece", () => {
  it("reads a full piece across short readSync calls", async () => {
    const pcm = pcmRamp(16_000);
    const wavPath = join(tempDir(), "full.wav");
    writeFileSync(wavPath, wavFromPcm(pcm));
    const info = await readWavInfo(wavPath);
    const fd = openSync(wavPath, "r");
    try {
      const samples = readPiece(
        fd,
        { path: wavPath, dataOffset: info.dataOffset, dataBytes: info.dataBytes, sampleRate: info.sampleRate },
        { index: 0, startSec: 0, durSec: 1 },
        shortReader(257),
      );
      expect(samples).toEqual(expectedFloats(pcm));
    } finally {
      closeSync(fd);
    }
  });

  it("reads a piece from a non-zero start offset across short reads", async () => {
    const pcm = pcmRamp(16_000);
    const wavPath = join(tempDir(), "offset.wav");
    writeFileSync(wavPath, wavFromPcm(pcm));
    const info = await readWavInfo(wavPath);
    const fd = openSync(wavPath, "r");
    try {
      const samples = readPiece(
        fd,
        { path: wavPath, dataOffset: info.dataOffset, dataBytes: info.dataBytes, sampleRate: info.sampleRate },
        { index: 1, startSec: 0.25, durSec: 0.5 },
        shortReader(257),
      );
      expect(samples).toEqual(expectedFloats(pcm, 4_000, 12_000));
    } finally {
      closeSync(fd);
    }
  });

  it("throws on unexpected EOF instead of returning zero-filled samples", async () => {
    const pcm = pcmRamp(16_000);
    const wavPath = join(tempDir(), "truncated.wav");
    writeFileSync(wavPath, wavFromPcm(pcm));
    const info = await readWavInfo(wavPath);
    truncateSync(wavPath, info.dataOffset + 16_000);
    const fd = openSync(wavPath, "r");
    try {
      expect(() =>
        readPiece(
          fd,
          { path: wavPath, dataOffset: info.dataOffset, dataBytes: info.dataBytes, sampleRate: info.sampleRate },
          { index: 0, startSec: 0, durSec: 1 },
        ),
      ).toThrow(/unexpected end of audio/);
    } finally {
      closeSync(fd);
    }
  });

  it("drops a trailing half-sample when dataBytes is odd and returns empty at the lone byte", async () => {
    const pcm = pcmRamp(16_000);
    const wavPath = join(tempDir(), "odd.wav");
    writeFileSync(wavPath, wavFromPcm(pcm).subarray(0, 44 + 31_999));
    const info = await readWavInfo(wavPath);
    expect(info.dataBytes).toBe(31_999);
    const fd = openSync(wavPath, "r");
    try {
      const wav = { path: wavPath, dataOffset: info.dataOffset, dataBytes: info.dataBytes, sampleRate: info.sampleRate };
      const tail = readPiece(fd, wav, { index: 0, startSec: 0.5, durSec: 1 }, shortReader(257));
      expect(tail).toEqual(expectedFloats(pcm, 8_000, 15_999));
      const atTrailingByte = readPiece(fd, wav, { index: 1, startSec: 15_999 / 16_000, durSec: 0.5 });
      expect(atTrailingByte).toHaveLength(0);
    } finally {
      closeSync(fd);
    }
  });
});

describe("localWorker", () => {
  it("reports a gap instead of zero-filled audio when a WAV is truncated before a piece ends", async () => {
    const input = await audioInput(260);
    // Keep the first piece plus its 2.5 s overlap intact, and cut the file mid-way through the second piece.
    truncateSync(input.wavPath, input.info.dataOffset + 150 * 16_000 * 2);

    const result = await transcribeLocal(input, "english-fast", fakeModelDir(), enginePath);
    expect(result.gaps).toEqual([
      { startMs: 130_000, endMs: 260_000, reason: "the local model could not transcribe this part" },
    ]);
    expect(result.segments).toHaveLength(1);
    expect(result.segments[0].startMs).toBe(5000);
  });
});
