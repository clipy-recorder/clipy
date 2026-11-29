import { availableParallelism } from "node:os";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { resolveThreads, transcribe } from "../src/index.js";
import { modelFilePaths } from "../src/models.js";
import { recognizerConfig, transcribeLocal } from "../src/local.js";
import { audioInput, tempDir } from "./helpers.js";

describe("resolveThreads", () => {
  it("defaults to max(1, min(4, floor(available / 2)))", () => {
    expect(resolveThreads(undefined, 1)).toBe(1);
    expect(resolveThreads(undefined, 2)).toBe(1);
    expect(resolveThreads(undefined, 4)).toBe(2);
    expect(resolveThreads(undefined, 8)).toBe(4);
    expect(resolveThreads(undefined, 16)).toBe(4);
  });

  it("accepts explicit integer counts from 1 to available", () => {
    expect(resolveThreads(1, 8)).toBe(1);
    expect(resolveThreads(6, 8)).toBe(6);
    expect(resolveThreads(8, 8)).toBe(8);
    const hostMax = Math.max(1, availableParallelism());
    expect(resolveThreads(hostMax)).toBe(hostMax);
  });

  it("rejects out-of-range and non-integer thread counts", () => {
    expect(() => resolveThreads(0, 8)).toThrow(/threads must be an integer from 1 to 8/);
    expect(() => resolveThreads(-2, 8)).toThrow(/threads must be an integer from 1 to 8/);
    expect(() => resolveThreads(9, 8)).toThrow(/threads must be an integer from 1 to 8/);
    expect(() => resolveThreads(2.5, 8)).toThrow(/threads must be an integer from 1 to 8/);
    expect(() => resolveThreads(Number.NaN, 8)).toThrow(/threads must be an integer from 1 to 8/);
  });
});

describe("recognizerConfig", () => {
  it("passes numThreads to both local model configs", () => {
    const parakeet = recognizerConfig("english-fast", "/tmp/models", 6) as { modelConfig: { numThreads: number } };
    const whisper = recognizerConfig("multilingual", "/tmp/models", 3) as { modelConfig: { numThreads: number } };
    expect(parakeet.modelConfig.numThreads).toBe(6);
    expect(whisper.modelConfig.numThreads).toBe(3);
  });
});

describe("threads validation before starting", () => {
  it("rejects invalid threads in transcribe before probing or extracting", async () => {
    const stages: string[] = [];
    await expect(
      transcribe(
        "/nonexistent/missing-recording.mp4",
        { kind: "local", model: "english-fast" },
        { threads: 0, onProgress: (p) => stages.push(p.stage) },
      ),
    ).rejects.toThrow(/threads must be an integer from 1 to/);
    expect(stages).toEqual([]);
  });

  it("rejects invalid threads in transcribeLocal before checking the model", async () => {
    const tooMany = Math.max(1, availableParallelism()) + 1;
    await expect(transcribeLocal(await audioInput(1), "english-fast", tempDir(), undefined, tooMany)).rejects.toThrow(
      /threads must be an integer from 1 to/,
    );
  });
});

describe("transcribeLocal timeline clamping", () => {
  it("clamps the last segment to the recording duration when speech continues until the end", async () => {
    const dir = tempDir();
    const modelDir = join(dir, "models");
    const modelPath = join(modelDir, "english-fast");
    mkdirSync(modelPath, { recursive: true });
    writeFileSync(join(modelPath, ".installed.json"), JSON.stringify({ version: "parakeet-tdt-ctc-110m-en-int8-1" }));
    for (const p of Object.values(modelFilePaths("english-fast", modelPath))) writeFileSync(p, "");

    const engine = join(dir, "fake-engine.cjs");
    writeFileSync(
      engine,
      `exports.OfflineRecognizer = { createAsync: async () => ({
        createStream: () => ({ acceptWaveform() {} }),
        decodeAsync: async () => ({ text: " click save", tokens: [" click", " save"], timestamps: [2.3, 2.8] }),
      }) };`,
    );

    // Audio duration is 3.0s (3000ms), but the last token starts at 2.8s,
    // so without clamping groupTokensIntoSegments would extend it by TOKEN_TAIL_SEC (0.4s) to 3.2s (3200ms).
    const input = await audioInput(3);
    const result = await transcribeLocal(input, "english-fast", modelDir, engine, 1);

    expect(result.segments).toEqual([
      { startMs: 2300, endMs: 3000, text: "click save" },
    ]);
  });
});
