import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { readCappedText } from "../src/providers/http.js";

const tooLarge = () => new Error("response too large");

describe("readCappedText", () => {
  it("decodes a split UTF-8 character at the byte limit and releases the reader", async () => {
    const bytes = new TextEncoder().encode("aé");
    const res = new Response(new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(bytes.subarray(0, 2));
        controller.enqueue(bytes.subarray(2));
        controller.close();
      },
    }));
    let chunks = 0;
    assert.equal(await readCappedText(res, bytes.length, tooLarge, () => { chunks++; }), "aé");
    assert.equal(chunks, 2);
    assert.equal(res.body!.locked, false);
  });

  it("cancels an oversized streamed response and releases the reader", async () => {
    let cancelled = false;
    const res = new Response(new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new Uint8Array([1, 2]));
        controller.enqueue(new Uint8Array([3, 4]));
      },
      cancel() { cancelled = true; },
    }));
    await assert.rejects(readCappedText(res, 3, tooLarge), /response too large/);
    assert.equal(cancelled, true);
    assert.equal(res.body!.locked, false);
  });

  it("releases the reader when reading fails", async () => {
    const failure = new Error("connection dropped");
    const res = new Response(new ReadableStream<Uint8Array>({
      start(controller) { controller.error(failure); },
    }));
    await assert.rejects(readCappedText(res, 10, tooLarge), (err: unknown) => err === failure);
    assert.equal(res.body!.locked, false);
  });

  it("rejects an oversized declared length without acquiring a reader", async () => {
    let cancelled = false;
    const res = new Response(new ReadableStream<Uint8Array>({
      cancel() { cancelled = true; },
    }), { headers: { "content-length": "4" } });
    await assert.rejects(readCappedText(res, 3, tooLarge), /response too large/);
    assert.equal(cancelled, true);
    assert.equal(res.body!.locked, false);
  });
});
