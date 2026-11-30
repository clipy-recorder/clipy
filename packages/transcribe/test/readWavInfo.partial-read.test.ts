import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

const partialReads = vi.hoisted(() => ({ enabled: false, maxBytes: 16, maxTotalBytes: undefined as number | undefined, calls: 0 }));

vi.mock("node:fs/promises", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:fs/promises")>();
  return {
    ...actual,
    open: vi.fn(async (...args: Parameters<typeof actual.open>) => {
      const file = await actual.open(...args);
      if (!partialReads.enabled) return file;

      return {
        read: (buffer: Buffer, offset: number, length: number, position: number) => {
          partialReads.calls += 1;
          if (partialReads.maxTotalBytes !== undefined && position >= partialReads.maxTotalBytes) {
            return Promise.resolve({ bytesRead: 0, buffer });
          }
          const available = partialReads.maxTotalBytes === undefined ? length : partialReads.maxTotalBytes - position;
          return file.read(buffer, offset, Math.min(length, partialReads.maxBytes, available), position);
        },
        close: () => file.close(),
      } as typeof file;
    }),
  };
});

import { readWavInfo, wavFromPcm } from "../src/audio.js";

const dirs: string[] = [];

function tempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "clipy-wav-partial-read-"));
  dirs.push(dir);
  return dir;
}

afterEach(() => {
  partialReads.enabled = false;
  partialReads.maxTotalBytes = undefined;
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

describe("readWavInfo partial reads", () => {
  it("reads the complete header when file reads return short chunks", async () => {
    const path = join(tempDir(), "pcm.wav");
    writeFileSync(path, wavFromPcm(Buffer.alloc(320)));
    partialReads.calls = 0;
    partialReads.enabled = true;

    const info = await readWavInfo(path);

    expect(info).toMatchObject({
      sampleRate: 16000,
      channels: 1,
      bitsPerSample: 16,
      dataBytes: 320,
      durationSec: 0.01,
    });
    expect(partialReads.calls).toBeGreaterThan(1);
  });

  it("does not parse zero-filled bytes when the file reaches EOF during a read", async () => {
    const path = join(tempDir(), "truncated.wav");
    writeFileSync(path, wavFromPcm(Buffer.alloc(320)));
    partialReads.calls = 0;
    partialReads.maxTotalBytes = 20;
    partialReads.enabled = true;

    await expect(readWavInfo(path)).rejects.toThrow(/incomplete WAV format chunk/i);
    expect(partialReads.calls).toBeGreaterThan(1);
  });
});

