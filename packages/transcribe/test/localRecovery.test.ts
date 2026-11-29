import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { readWavInfo, wavFromPcm } from "../src/audio.js";
import { transcribeLocal } from "../src/local.js";
import { modelStatus } from "../src/models.js";
import type { AudioInput } from "../src/providers/common.js";
import { tempDir } from "./helpers.js";

const FAKE_ENGINE_PATH = fileURLToPath(new URL("./fixtures/fake-engine.cjs", import.meta.url));

interface FakeEngineResponse {
  text?: string;
  tokens?: string[];
  timestamps?: number[];
  lang?: string;
}

interface FakeEngineConfig {
  mode: "decode" | "crash-once" | "crash-all" | "load-throw" | "load-exit";
  crashAtDecode?: number;
  crashMarkerFile?: string;
  errorMessage?: string;
  responses?: Record<string, FakeEngineResponse>;
}

interface FakeEngineState {
  loadCalls: number;
  decodeCalls: number;
  sampleRates: number[];
}

const tempDirs: string[] = [];
const controllers: AbortController[] = [];
const prevConfigEnv = process.env.CLIPY_FAKE_ENGINE_CONFIG;
const prevStateEnv = process.env.CLIPY_FAKE_ENGINE_STATE;
const prevNodeOptions = process.env.NODE_OPTIONS;

function makeTempDir(): string {
  const dir = tempDir("clipy-local-recovery-");
  tempDirs.push(dir);
  return dir;
}

function setupFakeModel(root: string): string {
  const modelDir = join(root, "english-fast");
  mkdirSync(modelDir, { recursive: true });
  writeFileSync(join(modelDir, "model.int8.onnx"), "fake-onnx-weights");
  writeFileSync(join(modelDir, "tokens.txt"), "a 0\n");
  writeFileSync(join(modelDir, ".installed.json"), JSON.stringify({ version: "parakeet-tdt-ctc-110m-en-int8-1" }));
  expect(modelStatus("english-fast", root).installed).toBe(true);
  return root;
}

async function createSyntheticInput(dir: string, seconds: number): Promise<AudioInput & { progress: number[] }> {
  const wavPath = join(dir, "audio.wav");
  const pcm = Buffer.alloc(Math.round(seconds * 16000) * 2);
  writeFileSync(wavPath, wavFromPcm(pcm));
  const progress: number[] = [];
  const ac = new AbortController();
  controllers.push(ac);
  return {
    wavPath,
    info: await readWavInfo(wavPath),
    silences: async () => [],
    signal: ac.signal,
    onProgress: (f) => progress.push(f),
    progress,
  };
}

function configureEngine(dir: string, config: FakeEngineConfig): string {
  const configPath = join(dir, "engine-config.json");
  const statePath = join(dir, "engine-state.json");
  writeFileSync(configPath, JSON.stringify(config));
  writeFileSync(
    statePath,
    JSON.stringify({ loadCalls: 0, decodeCalls: 0, sampleRates: [] }),
  );
  process.env.CLIPY_FAKE_ENGINE_CONFIG = configPath;
  process.env.CLIPY_FAKE_ENGINE_STATE = statePath;
  return statePath;
}

function readState(statePath: string): FakeEngineState {
  return JSON.parse(readFileSync(statePath, "utf8")) as FakeEngineState;
}

beforeAll(() => {
  // local.ts forks localWorker.ts directly when running from source; Node 22.6–22.17 needs --experimental-strip-types.
  const [major, minor] = process.versions.node.split(".").map(Number);
  if (major === 22 && minor >= 6 && minor < 18) {
    const current = process.env.NODE_OPTIONS ?? "";
    if (!current.includes("--experimental-strip-types")) {
      process.env.NODE_OPTIONS = `${current} --experimental-strip-types`.trim();
    }
  }
});

afterEach(() => {
  while (controllers.length > 0) {
    controllers.pop()!.abort();
  }

  if (prevConfigEnv === undefined) delete process.env.CLIPY_FAKE_ENGINE_CONFIG;
  else process.env.CLIPY_FAKE_ENGINE_CONFIG = prevConfigEnv;

  if (prevStateEnv === undefined) delete process.env.CLIPY_FAKE_ENGINE_STATE;
  else process.env.CLIPY_FAKE_ENGINE_STATE = prevStateEnv;

  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    rmSync(dir, { recursive: true, force: true, maxRetries: 3, retryDelay: 20 });
  }
});

afterAll(() => {
  if (prevNodeOptions === undefined) delete process.env.NODE_OPTIONS;
  else process.env.NODE_OPTIONS = prevNodeOptions;
});

describe("transcribeLocal crash recovery", () => {
  it("records only the crashed piece as a gap and keeps segments from remaining pieces", async () => {
    const dir = makeTempDir();
    const modelRoot = setupFakeModel(join(dir, "models"));
    const input = await createSyntheticInput(dir, 400);
    const crashMarkerFile = join(dir, "crashed-once.marker");
    const statePath = configureEngine(dir, {
      mode: "crash-once",
      crashAtDecode: 2,
      crashMarkerFile,
      responses: {
        "1": { text: "First piece", tokens: [" First", " piece"], timestamps: [1.0, 1.4] },
        "3": { text: "Third piece", tokens: [" Third", " piece"], timestamps: [5.0, 5.4] },
      },
    });

    const result = await transcribeLocal(input, "english-fast", modelRoot, FAKE_ENGINE_PATH);

    expect(existsSync(crashMarkerFile)).toBe(true);
    expect(result.engine).toBe("local:english-fast");
    expect(result.language).toBe("en");
    expect(result.segments).toEqual([
      { startMs: 1000, endMs: 1800, text: "First piece" },
      { startMs: 262500, endMs: 263300, text: "Third piece" },
    ]);
    expect(result.gaps).toEqual([
      { startMs: 130000, endMs: 260000, reason: "the local model could not transcribe this part" },
    ]);

    const state = readState(statePath);
    expect(state.loadCalls).toBe(2);
    expect(state.decodeCalls).toBe(3);
    expect(state.sampleRates).toEqual([16000, 16000, 16000]);
  });

  it("reports monotonically non-decreasing progress ending at 1 during recovery", async () => {
    const dir = makeTempDir();
    const modelRoot = setupFakeModel(join(dir, "models"));
    const input = await createSyntheticInput(dir, 400);
    const crashMarkerFile = join(dir, "progress-crash.marker");
    const statePath = configureEngine(dir, {
      mode: "crash-once",
      crashAtDecode: 2,
      crashMarkerFile,
      responses: {
        "1": { text: "First", tokens: [" First"], timestamps: [1.0] },
        "3": { text: "Third", tokens: [" Third"], timestamps: [5.0] },
      },
    });

    const result = await transcribeLocal(input, "english-fast", modelRoot, FAKE_ENGINE_PATH);

    expect(existsSync(crashMarkerFile)).toBe(true);
    expect(result.gaps).toHaveLength(1);
    expect(readState(statePath).loadCalls).toBe(2);

    expect(input.progress.length).toBeGreaterThanOrEqual(3);
    expect(input.progress[0]).toBeLessThan(1);
    for (let i = 0; i < input.progress.length; i++) {
      expect(input.progress[i]).toBeGreaterThanOrEqual(0);
      expect(input.progress[i]).toBeLessThanOrEqual(1);
      if (i > 0) expect(input.progress[i]).toBeGreaterThanOrEqual(input.progress[i - 1]);
    }
    expect(input.progress[input.progress.length - 1]).toBe(1);
  });

  it("rejects when every decode crashes", async () => {
    const dir = makeTempDir();
    const modelRoot = setupFakeModel(join(dir, "models"));
    const input = await createSyntheticInput(dir, 400);
    const statePath = configureEngine(dir, { mode: "crash-all" });

    await expect(
      transcribeLocal(input, "english-fast", modelRoot, FAKE_ENGINE_PATH),
    ).rejects.toThrow("Local transcription failed on every part of this recording.");

    const state = readState(statePath);
    expect(state.loadCalls).toBe(3);
    expect(state.decodeCalls).toBe(3);
  });

  it("surfaces the model loading error when the engine throws during initialization", async () => {
    const dir = makeTempDir();
    const modelRoot = setupFakeModel(join(dir, "models"));
    const input = await createSyntheticInput(dir, 10);
    const statePath = configureEngine(dir, {
      mode: "load-throw",
      errorMessage: "corrupt onnx weights",
    });

    await expect(
      transcribeLocal(input, "english-fast", modelRoot, FAKE_ENGINE_PATH),
    ).rejects.toThrow("Local transcription failed: the speech model could not be loaded: corrupt onnx weights");

    const state = readState(statePath);
    expect(state.loadCalls).toBe(1);
    expect(state.decodeCalls).toBe(0);
  });

  it("attempts exactly three child processes when the engine exits during loading before reporting", async () => {
    const dir = makeTempDir();
    const modelRoot = setupFakeModel(join(dir, "models"));
    const input = await createSyntheticInput(dir, 10);
    const statePath = configureEngine(dir, { mode: "load-exit" });

    await expect(
      transcribeLocal(input, "english-fast", modelRoot, FAKE_ENGINE_PATH),
    ).rejects.toThrow("Local transcription failed on every part of this recording.");

    const state = readState(statePath);
    expect(state.loadCalls).toBe(3);
    expect(state.decodeCalls).toBe(0);
  });
});
