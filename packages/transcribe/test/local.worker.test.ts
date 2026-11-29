import { fork, type ChildProcess } from "node:child_process";
import { EventEmitter, getEventListeners } from "node:events";
import { fileURLToPath } from "node:url";
import { expect, it, vi } from "vitest";
import { transcribeLocal } from "../src/local.js";
import { audioInput } from "./helpers.js";

vi.mock("node:child_process", async (importOriginal) => ({
  ...await importOriginal<typeof import("node:child_process")>(),
  fork: vi.fn(),
}));

vi.mock("../src/models.js", async (importOriginal) => ({
  ...await importOriginal<typeof import("../src/models.js")>(),
  modelStatus: () => ({ installed: true, dir: "models" }),
}));

async function startWorker() {
  const worker = Object.assign(new EventEmitter(), { kill: vi.fn(), send: vi.fn() });
  vi.mocked(fork).mockReturnValueOnce(worker as unknown as ChildProcess);

  const controller = new AbortController();
  const input = { ...await audioInput(1), signal: controller.signal };
  const transcription = transcribeLocal(input, "english-fast", undefined, fileURLToPath(import.meta.url));
  await vi.waitFor(() => expect(worker.send).toHaveBeenCalledOnce());
  return { worker, controller, transcription };
}

function expectListenersRemoved(worker: EventEmitter, signal: AbortSignal) {
  for (const event of ["message", "error", "exit"]) {
    expect(worker.listenerCount(event), event).toBe(0);
  }
  expect(getEventListeners(signal, "abort")).toEqual([]);
}

it("removes worker listeners when transcription is aborted", async () => {
  const { worker, controller, transcription } = await startWorker();
  controller.abort();

  await expect(transcription).rejects.toMatchObject({ name: "AbortError" });
  expect(worker.kill).toHaveBeenCalledExactlyOnceWith("SIGKILL");
  expectListenersRemoved(worker, controller.signal);
});

it("removes worker listeners after a successful exit", async () => {
  const { worker, controller, transcription } = await startWorker();
  worker.emit("message", { type: "result", index: 0, text: "hello", tokens: [], timestamps: [] });
  worker.emit("exit", 0, null);

  await expect(transcription).resolves.toMatchObject({ segments: [{ text: "hello" }] });
  expectListenersRemoved(worker, controller.signal);
});

it("removes worker listeners after a process error", async () => {
  const { worker, controller, transcription } = await startWorker();
  worker.emit("error", new Error("spawn failed"));

  await expect(transcription).rejects.toThrow("the local speech engine could not start: spawn failed");
  expectListenersRemoved(worker, controller.signal);
});
