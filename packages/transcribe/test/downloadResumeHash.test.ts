import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Readable } from "node:stream";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fakeServer, tempDir, type FakeServer } from "./helpers.js";

const fsControl = vi.hoisted(() => ({
  chunkSize: 1024,
  chunkDelayMs: 0,
  chunksRead: 0,
  destroyed: false,
  onChunk: null as null | ((chunkIndex: number) => void),
  openedForAppend: 0,
}));

vi.mock("node:fs", async (importOriginal) => {
  const real = await importOriginal<typeof import("node:fs")>();
  return {
    ...real,
    createReadStream: (path: Parameters<typeof real.createReadStream>[0], options?: Parameters<typeof real.createReadStream>[1]) => {
      if (fsControl.chunkDelayMs === 0 && !fsControl.onChunk) {
        return real.createReadStream(path, options);
      }
      const bytes = real.readFileSync(path);
      let offset = 0;
      let timer: ReturnType<typeof setTimeout> | undefined;
      return new Readable({
        read() {
          if (offset >= bytes.length) {
            this.push(null);
            return;
          }
          const pushNext = () => {
            if (this.destroyed) return;
            const end = Math.min(offset + fsControl.chunkSize, bytes.length);
            const chunk = bytes.subarray(offset, end);
            offset = end;
            fsControl.chunksRead += 1;
            fsControl.onChunk?.(fsControl.chunksRead);
            if (!this.destroyed) this.push(chunk);
          };
          if (fsControl.chunkDelayMs > 0) {
            timer = setTimeout(pushNext, fsControl.chunkDelayMs);
          } else {
            pushNext();
          }
        },
        destroy(err, cb) {
          if (timer) clearTimeout(timer);
          fsControl.destroyed = true;
          cb(err);
        },
      });
    },
  };
});

vi.mock("node:fs/promises", async (importOriginal) => {
  const real = await importOriginal<typeof import("node:fs/promises")>();
  return {
    ...real,
    open: async (...args: Parameters<typeof real.open>) => {
      if (args[1] === "a") fsControl.openedForAppend += 1;
      return real.open(...args);
    },
  };
});

const { downloadModel, downloadResumable, LOCAL_MODELS } = await import("../src/models.js");

const sha = (b: Buffer) => createHash("sha256").update(b).digest("hex");
const body = Buffer.from(Array.from({ length: 16_384 }, (_, i) => i % 251));
const savedMultilingual = structuredClone(LOCAL_MODELS.multilingual);
let server: FakeServer;

beforeEach(() => {
  fsControl.chunkSize = 1024;
  fsControl.chunkDelayMs = 0;
  fsControl.chunksRead = 0;
  fsControl.destroyed = false;
  fsControl.onChunk = null;
  fsControl.openedForAppend = 0;
});

afterEach(async () => {
  fsControl.onChunk = null;
  LOCAL_MODELS.multilingual = structuredClone(savedMultilingual);
  if (server) await server.close();
});

describe("downloadResumable pre-hash idle timer and cancellation", () => {
  it("pauses the network idle timer while hashing existing bytes on disk", async () => {
    server = await fakeServer((req, res) => {
      const m = /^bytes=(\d+)-$/.exec(String(req.headers.range ?? ""));
      const from = m ? Number(m[1]) : 0;
      const slice = body.subarray(from);
      res.statusCode = 206;
      res.setHeader("content-range", `bytes ${from}-${body.length - 1}/${body.length}`);
      res.setHeader("content-length", slice.length);
      res.end(slice);
    });

    const dest = join(tempDir(), "partial.bin");
    const partialBytes = 4096;
    writeFileSync(dest, body.subarray(0, partialBytes));

    // 4 chunks * 60 ms = ~240 ms of local hashing, well above the 80 ms network idle limit.
    fsControl.chunkDelayMs = 60;
    const progress: number[] = [];
    await downloadResumable(
      `${server.url}/model.bin`,
      dest,
      sha(body),
      "Test model",
      undefined,
      (n) => progress.push(n),
      body.length,
      80,
    );

    expect(readFileSync(dest)).toEqual(body);
    expect(progress[0]).toBe(partialBytes);
    expect(progress.reduce((sum, n) => sum + n, 0)).toBe(body.length);
  });

  it("still reports a stall when the network stops sending after local hashing finishes", async () => {
    server = await fakeServer((req, res) => {
      const m = /^bytes=(\d+)-$/.exec(String(req.headers.range ?? ""));
      const from = m ? Number(m[1]) : 0;
      res.statusCode = 206;
      res.setHeader("content-range", `bytes ${from}-${body.length - 1}/${body.length}`);
      res.setHeader("content-length", body.length - from);
      res.write(body.subarray(from, from + 128));
      // Leave the response open without sending the rest.
    });

    const dest = join(tempDir(), "stall-after-hash.bin");
    writeFileSync(dest, body.subarray(0, 2048));
    fsControl.chunkDelayMs = 60;

    await expect(
      downloadResumable(`${server.url}/model.bin`, dest, sha(body), "Test model", undefined, undefined, body.length, 80),
    ).rejects.toThrow(/stalled/);
  });

  it("stops hashing immediately, cancels the response, and skips opening dest when aborted mid-hash", async () => {
    let serverClosed!: () => void;
    const closed = new Promise<void>((r) => {
      serverClosed = r;
    });
    server = await fakeServer((req, res) => {
      const m = /^bytes=(\d+)-$/.exec(String(req.headers.range ?? ""));
      const from = m ? Number(m[1]) : 0;
      res.statusCode = 206;
      res.setHeader("content-range", `bytes ${from}-${body.length - 1}/${body.length}`);
      res.setHeader("content-length", body.length - from);
      res.flushHeaders();
      res.on("close", () => serverClosed());
    });

    const dest = join(tempDir(), "abort-mid-hash.bin");
    const partial = body.subarray(0, 8192);
    writeFileSync(dest, partial);

    const controller = new AbortController();
    fsControl.chunkDelayMs = 40;
    fsControl.onChunk = (n) => {
      if (n === 1) controller.abort();
    };

    await expect(
      downloadResumable(`${server.url}/model.bin`, dest, sha(body), "Test model", controller.signal, undefined, body.length),
    ).rejects.toMatchObject({ name: "AbortError" });

    expect(fsControl.chunksRead).toBe(1);
    expect(fsControl.destroyed).toBe(true);
    expect(fsControl.openedForAppend).toBe(0);
    await closed;
    expect(readFileSync(dest)).toEqual(partial);
  });

  it("cancels the response and skips opening dest when onBytes(offset) aborts during resume", async () => {
    let serverClosed!: () => void;
    const closed = new Promise<void>((r) => {
      serverClosed = r;
    });
    server = await fakeServer((req, res) => {
      const m = /^bytes=(\d+)-$/.exec(String(req.headers.range ?? ""));
      const from = m ? Number(m[1]) : 0;
      res.statusCode = 206;
      res.setHeader("content-range", `bytes ${from}-${body.length - 1}/${body.length}`);
      res.setHeader("content-length", body.length - from);
      res.flushHeaders();
      res.on("close", () => serverClosed());
    });

    const dest = join(tempDir(), "abort-onbytes.bin");
    const partial = body.subarray(0, 4096);
    writeFileSync(dest, partial);

    const controller = new AbortController();
    await expect(
      downloadResumable(
        `${server.url}/model.bin`,
        dest,
        sha(body),
        "Test model",
        controller.signal,
        () => controller.abort(),
        body.length,
      ),
    ).rejects.toMatchObject({ name: "AbortError" });

    expect(fsControl.openedForAppend).toBe(0);
    await closed;
  });

  it("stops verifying a pre-existing staged file in downloadModel when aborted mid-hash", async () => {
    server = await fakeServer((_req, res) => {
      res.statusCode = 404;
      res.end();
    });

    const root = tempDir();
    const stage = join(root, ".multilingual.partial-4194305-abcd1234");
    mkdirSync(stage);
    writeFileSync(join(stage, "model.bin"), body);
    LOCAL_MODELS.multilingual = {
      label: "Test multilingual",
      sizeBytes: body.length,
      files: [{ url: `${server.url}/model.bin`, sha256: sha(body), path: "model.bin", bytes: body.length }],
    };

    const controller = new AbortController();
    fsControl.chunkDelayMs = 40;
    fsControl.onChunk = (n) => {
      if (n === 1) controller.abort();
    };

    await expect(downloadModel("multilingual", { modelDir: root, signal: controller.signal })).rejects.toMatchObject({
      name: "AbortError",
    });
    expect(fsControl.chunksRead).toBe(1);
    expect(fsControl.destroyed).toBe(true);
    expect(server.requests).toEqual([]);
  });
});
