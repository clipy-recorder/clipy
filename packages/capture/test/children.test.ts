import { type ChildProcess, spawn } from "node:child_process";
import { EventEmitter, once } from "node:events";
import { afterEach, describe, expect, it, vi } from "vitest";
import { runningChildren, stopAllChildren, trackChild } from "../src/children.js";

const spawned: ChildProcess[] = [];

function idleChild(): ChildProcess {
  const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1e3)"], { stdio: "ignore" });
  spawned.push(child);
  return child;
}

async function exited(child: ChildProcess): Promise<void> {
  if (child.exitCode === null && child.signalCode === null) await once(child, "exit");
}

afterEach(async () => {
  stopAllChildren();
  for (const child of spawned.splice(0)) {
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
    await exited(child);
  }
  vi.restoreAllMocks();
});

describe("child process tracking", () => {
  it("sends a tracked child its registered signal on stopAllChildren", async () => {
    const child = trackChild(idleChild(), "SIGINT");
    const kill = vi.spyOn(child, "kill");
    expect(runningChildren()).toBe(1);

    stopAllChildren();
    // Windows has no SIGINT; Node ends the child either way, so check what was sent.
    expect(kill).toHaveBeenCalledWith("SIGINT");
    await exited(child);
    expect(runningChildren()).toBe(0);
  });

  it("does not track a child that has already exited", async () => {
    const child = spawn(process.execPath, ["-e", ""], { stdio: "ignore" });
    await exited(child);
    const kill = vi.spyOn(child, "kill");

    trackChild(child);
    expect(runningChildren()).toBe(0);
    stopAllChildren();
    expect(kill).not.toHaveBeenCalled();
  });

  it("keeps tracking a running child after an error event", async () => {
    // Node emits "error" on a live child when kill() or an IPC send fails.
    const child = trackChild(idleChild());
    child.on("error", () => {});
    child.emit("error", new Error("kill EPERM"));
    expect(runningChildren()).toBe(1);

    const kill = vi.spyOn(child, "kill");
    stopAllChildren();
    expect(kill).toHaveBeenCalledWith("SIGTERM");
  });

  it("forgets a child that failed to start", async () => {
    const child = trackChild(spawn("clipy-no-such-binary", [], { stdio: "ignore" }));
    child.on("error", () => {});
    await once(child, "error");
    const kill = vi.spyOn(child, "kill");
    stopAllChildren();
    expect(kill).not.toHaveBeenCalled();
    expect(runningChildren()).toBe(0);
  });

  it("counts a tracked child as running until it exits", async () => {
    const child = trackChild(idleChild());
    expect(runningChildren()).toBe(1);
    child.kill();
    await exited(child);
    expect(runningChildren()).toBe(0);
  });

  it("stops tracking a child when it emits an error event", () => {
    const child = Object.assign(new EventEmitter(), {
      exitCode: null,
      signalCode: null,
      kill: vi.fn(() => true),
    }) as unknown as ChildProcess;

    trackChild(child);
    expect(runningChildren()).toBe(1);

    child.emit("error", new Error("spawn failed"));
    expect(runningChildren()).toBe(0);
  });

  it("continues stopping other children if kill throws", async () => {
    const failing = Object.assign(new EventEmitter(), {
      exitCode: null,
      signalCode: null,
      kill: vi.fn(() => {
        throw new Error("ESRCH");
      }),
    }) as unknown as ChildProcess;
    const healthy = trackChild(idleChild());
    const kill = vi.spyOn(healthy, "kill");
    trackChild(failing);

    expect(() => stopAllChildren()).not.toThrow();
    expect(kill).toHaveBeenCalledWith("SIGTERM");
    await exited(healthy);
    expect(runningChildren()).toBe(0);
  });
});

describe("atExit", () => {
  it("runs a registered cleanup at exit, unless the returned function cancelled it", async () => {
    // A fresh copy of the module, so its exit hook can be captured instead of installed.
    vi.resetModules();
    const on = vi.spyOn(process, "on").mockImplementation(() => process);
    const { atExit } = await import("../src/children.js");
    const kept = vi.fn();
    const cancelled = vi.fn();
    atExit(kept);
    const cancel = atExit(cancelled);
    cancel();

    const exitHook = on.mock.calls.find(([event]) => event === "exit")?.[1] as () => void;
    expect(exitHook).toBeTypeOf("function");
    exitHook();
    expect(kept).toHaveBeenCalledOnce();
    expect(cancelled).not.toHaveBeenCalled();
  });

  it("runs remaining atExit callbacks even if one throws", async () => {
    vi.resetModules();
    const on = vi.spyOn(process, "on").mockImplementation(() => process);
    const { atExit } = await import("../src/children.js");
    const throwing = vi.fn(() => {
      throw new Error("cleanup boom");
    });
    const after = vi.fn();
    atExit(throwing);
    atExit(after);

    const exitHook = on.mock.calls.find(([event]) => event === "exit")?.[1] as () => void;
    expect(() => exitHook()).not.toThrow();
    expect(throwing).toHaveBeenCalledOnce();
    expect(after).toHaveBeenCalledOnce();
  });
});
