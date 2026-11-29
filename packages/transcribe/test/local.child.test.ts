import { EventEmitter } from "node:events";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import type { ChildProcess } from "node:child_process";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { transcribeLocal } from "../src/local.js";
import { audioInput } from "./helpers.js";

const mocks = vi.hoisted(() => ({ fork: vi.fn(), modelStatus: vi.fn() }));

vi.mock("node:child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:child_process")>();
  return { ...actual, fork: mocks.fork };
});

vi.mock("../src/models.js", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/models.js")>();
  return { ...actual, modelStatus: mocks.modelStatus };
});

class FakeChild extends EventEmitter {
  kill = vi.fn(() => true);
  send = vi.fn((_message: unknown) => true);
  onMessageRegistered?: () => void;

  override on(eventName: string | symbol, listener: (...args: any[]) => void): this {
    super.on(eventName, listener);
    if (eventName === "message") {
      const hook = this.onMessageRegistered;
      this.onMessageRegistered = undefined;
      hook?.();
    }
    return this;
  }
}

function observers(child: FakeChild) {
  const external = { message: vi.fn(), error: vi.fn(), exit: vi.fn() };
  child.on("message", external.message);
  child.on("error", external.error);
  child.on("exit", external.exit);
  return external;
}

function expectOnlyObservers(child: FakeChild, external: ReturnType<typeof observers>) {
  expect(child.listeners("message")).toEqual([external.message]);
  expect(child.listeners("error")).toEqual([external.error]);
  expect(child.listeners("exit")).toEqual([external.exit]);
}

const wavDirs: string[] = [];
afterEach(() => {
  for (const dir of wavDirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});
beforeEach(() => {
  mocks.fork.mockReset();
  mocks.modelStatus.mockReset();
  mocks.modelStatus.mockReturnValue({ installed: true, dir: "/fake-model" });
});

async function begin(child: FakeChild, signal?: AbortSignal) {
  mocks.fork.mockReturnValueOnce(child as unknown as ChildProcess);
  const input = await audioInput(1);
  wavDirs.push(dirname(input.wavPath));
  const progress = vi.fn<(fraction: number) => void>();
  input.signal = signal;
  input.onProgress = progress;
  return { promise: transcribeLocal(input, "english-fast", "/fake-model", process.execPath), progress };
}

function succeed(child: FakeChild) {
  child.send.mockImplementation(() => {
    queueMicrotask(() => {
      child.emit("message", { type: "started", index: 0 });
      child.emit("message", { type: "result", index: 0, text: "recognized", tokens: [], timestamps: [] });
      child.emit("exit", 0, null);
    });
    return true;
  });
}

describe("runChild listener cleanup", () => {
  it("cleans up after normal completion and preserves unrelated listeners", async () => {
    const child = new FakeChild();
    const external = observers(child);
    const controller = new AbortController();
    succeed(child);
    const { promise, progress } = await begin(child, controller.signal);
    await expect(promise).resolves.toMatchObject({ segments: [{ text: "recognized" }] });
    expectOnlyObservers(child, external);
    expect(progress).toHaveBeenCalledTimes(2);
    controller.abort();
    child.emit("message", { type: "result", index: 0, text: "late", tokens: [], timestamps: [] });
    expect(child.kill).not.toHaveBeenCalled();
    expect(progress).toHaveBeenCalledTimes(2);
    expect(external.message).toHaveBeenCalledTimes(3);
  });

  it("cleans up after child-process error", async () => {
    const child = new FakeChild();
    const external = observers(child);
    child.send.mockImplementation(() => {
      queueMicrotask(() => child.emit("error", new Error("spawn failure")));
      return true;
    });
    const { promise, progress } = await begin(child);
    await expect(promise).rejects.toThrow("the local speech engine could not start: spawn failure");
    expectOnlyObservers(child, external);
    expect(progress).not.toHaveBeenCalled();
  });

  it("cleans up after unexpected exit and records the in-flight piece as failed", async () => {
    const child = new FakeChild();
    const external = observers(child);
    child.send.mockImplementation(() => {
      queueMicrotask(() => {
        child.emit("message", { type: "started", index: 0 });
        child.emit("exit", 1, null);
      });
      return true;
    });
    const { promise, progress } = await begin(child);
    await expect(promise).rejects.toThrow("Local transcription failed on every part of this recording.");
    expectOnlyObservers(child, external);
    expect(progress).toHaveBeenCalledExactlyOnceWith(1);
  });

  it("preserves fatal worker errors and cleans up", async () => {
    const child = new FakeChild();
    const external = observers(child);
    child.send.mockImplementation(() => {
      queueMicrotask(() => {
        child.emit("message", { type: "fatal", message: "model load failed" });
        child.emit("exit", 2, null);
      });
      return true;
    });
    const { promise } = await begin(child);
    await expect(promise).rejects.toThrow("Local transcription failed: model load failed");
    expectOnlyObservers(child, external);
  });

  it("kills a running child and cleans up on abort", async () => {
    const child = new FakeChild();
    const external = observers(child);
    const controller = new AbortController();
    const { promise } = await begin(child, controller.signal);
    await vi.waitFor(() => expect(mocks.fork).toHaveBeenCalledOnce());
    controller.abort();
    await expect(promise).rejects.toMatchObject({ name: "AbortError", message: "Transcription was cancelled" });
    expect(child.kill).toHaveBeenCalledExactlyOnceWith("SIGKILL");
    expectOnlyObservers(child, external);
  });

  it("rejects an already-aborted signal without forking", async () => {
    const child = new FakeChild();
    const controller = new AbortController();
    controller.abort();
    const { promise } = await begin(child, controller.signal);
    await expect(promise).rejects.toMatchObject({ name: "AbortError", message: "Transcription was cancelled" });
    expect(mocks.fork).not.toHaveBeenCalled();
  });

  it("catches abort during child-listener registration", async () => {
    const child = new FakeChild();
    const external = observers(child);
    const controller = new AbortController();
    child.onMessageRegistered = () => controller.abort();
    const { promise } = await begin(child, controller.signal);
    await expect(promise).rejects.toMatchObject({ name: "AbortError", message: "Transcription was cancelled" });
    expect(child.kill).toHaveBeenCalledExactlyOnceWith("SIGKILL");
    expect(child.send).not.toHaveBeenCalled();
    expectOnlyObservers(child, external);
  });

  it("cleans every child during the existing automatic retry loop", async () => {
    const children = [new FakeChild(), new FakeChild(), new FakeChild()];
    const external = children.map(observers);
    for (const child of children) {
      child.send.mockImplementation(() => {
        queueMicrotask(() => child.emit("exit", 1, null));
        return true;
      });
    }
    let next = 0;
    mocks.fork.mockImplementation(() => children[next++] as unknown as ChildProcess);
    const input = await audioInput(1);
    wavDirs.push(dirname(input.wavPath));
    const promise = transcribeLocal(input, "english-fast", "/fake-model", process.execPath);
    await expect(promise).rejects.toThrow("Local transcription failed on every part of this recording.");
    expect(mocks.fork).toHaveBeenCalledTimes(3);
    children.forEach((child, i) => expectOnlyObservers(child, external[i]));
  });

  it("does not accumulate listeners across repeated abort and retry attempts", async () => {
    for (let i = 0; i < 4; i++) {
      const child = new FakeChild();
      const external = observers(child);
      const controller = new AbortController();
      const { promise } = await begin(child, controller.signal);
      await vi.waitFor(() => expect(mocks.fork).toHaveBeenCalledTimes(i + 1));
      controller.abort();
      await expect(promise).rejects.toMatchObject({ name: "AbortError" });
      expectOnlyObservers(child, external);
      expect(child.kill).toHaveBeenCalledExactlyOnceWith("SIGKILL");
    }
  });

  it("settles once when terminal events race and does not repeat callbacks", async () => {
    const child = new FakeChild();
    const external = observers(child);
    const controller = new AbortController();
    child.send.mockImplementation(() => {
      queueMicrotask(() => {
        child.emit("message", { type: "started", index: 0 });
        child.emit("error", new Error("raced failure"));
        controller.abort();
        child.emit("exit", 1, null);
        child.emit("message", { type: "result", index: 0, text: "late", tokens: [], timestamps: [] });
      });
      return true;
    });
    const { promise, progress } = await begin(child, controller.signal);
    const settled = vi.fn();
    const outcome = promise.then(
      (value) => ({ value }),
      (error: unknown) => ({ error }),
    ).then((result) => {
      settled();
      return result;
    });
    const result = await outcome;
    expect(result).toHaveProperty("error", expect.objectContaining({ message: "the local speech engine could not start: raced failure" }));
    expect(settled).toHaveBeenCalledOnce();
    expect(progress).not.toHaveBeenCalled();
    expect(child.kill).not.toHaveBeenCalled();
    expectOnlyObservers(child, external);
  });
});
