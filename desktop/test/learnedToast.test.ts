import type { ReactElement, ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LearnedToastDto } from "../src/lib/bridge";
import LearnedToast from "../src/routes/LearnedToast";

const harness = vi.hoisted(() => ({
  effects: [] as Array<() => void | (() => void)>,
  states: [] as unknown[],
  refs: [] as Array<{ current: unknown }>,
  stateIndex: 0,
  refIndex: 0,
  get: vi.fn(),
  subscribe: vi.fn(),
  undo: vi.fn(),
  close: vi.fn(),
}));

vi.mock("react", async (load) => ({
  ...(await load<typeof import("react")>()),
  useState: (initial: unknown) => {
    const idx = harness.stateIndex++;
    if (!(idx in harness.states)) harness.states[idx] = initial;
    const set = (next: unknown) => {
      harness.states[idx] =
        typeof next === "function" ? (next as (prev: unknown) => unknown)(harness.states[idx]) : next;
    };
    return [harness.states[idx], set];
  },
  useRef: (initial: unknown) => {
    const idx = harness.refIndex++;
    if (!(idx in harness.refs)) harness.refs[idx] = { current: initial };
    return harness.refs[idx];
  },
  useEffect: (effect: () => void | (() => void)) => harness.effects.push(effect),
}));

vi.mock("../src/lib/bridge", () => ({
  getLearnedToast: harness.get,
  onLearnedToastShow: harness.subscribe,
  undoLearnedWords: harness.undo,
  closeLearnedToast: harness.close,
}));
vi.mock("../src/lib/messages", () => ({ useDesktopT: () => (key: string) => key }));

beforeEach(() => {
  vi.clearAllMocks();
  harness.effects.length = 0;
  harness.states.length = 0;
  harness.refs.length = 0;
  harness.stateIndex = 0;
  harness.refIndex = 0;
  harness.undo.mockResolvedValue(undefined);
  harness.close.mockResolvedValue(undefined);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const earlier: LearnedToastDto = { id: 1, words: [{ word: "Clipy", soundsLike: "clippy" }], more: 0 };
const later: LearnedToastDto = { id: 2, words: [{ word: "Kubernetes", soundsLike: null }], more: 0 };

type ButtonEl = ReactElement<{
  onClick?: () => void;
  children?: ReactNode;
  "aria-label"?: string;
}>;

function findButton(node: ReactNode, match: (el: ButtonEl) => boolean): ButtonEl | null {
  if (!node || typeof node !== "object") return null;
  if (Array.isArray(node)) {
    for (const child of node) {
      const hit = findButton(child, match);
      if (hit) return hit;
    }
    return null;
  }
  const el = node as ButtonEl;
  if (el.type === "button" && match(el)) return el;
  return el.props?.children ? findButton(el.props.children, match) : null;
}

function renderToast(): ReactElement {
  harness.stateIndex = 0;
  harness.refIndex = 0;
  return LearnedToast();
}

function openWindow() {
  vi.useFakeTimers();
  vi.stubGlobal("window", { setTimeout, clearTimeout });
  let finishRead!: (value: LearnedToastDto | null) => void;
  harness.get.mockReturnValueOnce(
    new Promise<LearnedToastDto | null>((resolve) => {
      finishRead = resolve;
    }),
  );
  harness.subscribe.mockResolvedValueOnce(() => {});
  renderToast();
  const dispose = harness.effects[0]();
  return {
    show: harness.subscribe.mock.calls[0][0] as (event: LearnedToastDto) => void,
    load: async (value: LearnedToastDto | null = earlier) => {
      finishRead(value);
      await Promise.resolve();
    },
    render: renderToast,
    clickUndo: () => {
      const tree = renderToast();
      const btn = findButton(tree, (el) => el.props.children === "learnedToast.undo");
      if (!btn?.props.onClick) throw new Error("Undo button not found");
      btn.props.onClick();
    },
    clickClose: () => {
      const tree = renderToast();
      const btn = findButton(tree, (el) => el.props["aria-label"] === "learnedToast.close");
      if (!btn?.props.onClick) throw new Error("Close button not found");
      btn.props.onClick();
    },
    state: () => ({
      toast: harness.states[0] as LearnedToastDto | null,
      undone: harness.states[1] as boolean,
      error: harness.states[2] as string | null,
    }),
    dispose,
  };
}

describe("learned toast startup and undo lifecycle", () => {
  it("keeps a newer live toast when the initial read resolves late", async () => {
    const win = openWindow();
    win.show(later);
    await win.load(earlier);
    expect(win.state()).toEqual({ toast: later, undone: false, error: null });
    win.dispose?.();
  });

  it("loads the initial toast when no live event arrived first", async () => {
    const win = openWindow();
    await win.load(earlier);
    expect(win.state()).toEqual({ toast: earlier, undone: false, error: null });
    win.dispose?.();
  });

  it("ignores a live toast event delivered after unmount", () => {
    const win = openWindow();
    win.dispose?.();
    win.show(later);
    expect(win.state()).toEqual({ toast: null, undone: false, error: null });
  });

  it("cancels a pending undo timer when a newer toast arrives on the reused window", async () => {
    const win = openWindow();
    await win.load(earlier);

    win.clickUndo();
    expect(win.state().undone).toBe(true);

    win.show(later);
    await vi.advanceTimersByTimeAsync(350);

    expect(harness.undo).not.toHaveBeenCalled();
    expect(win.state()).toEqual({ toast: later, undone: false, error: null });
    win.dispose?.();
  });

  it("ignores a stale undo failure after a newer toast replaces it", async () => {
    let rejectUndo!: (err: unknown) => void;
    harness.undo.mockReturnValueOnce(
      new Promise<void>((_, reject) => {
        rejectUndo = reject;
      }),
    );

    const win = openWindow();
    await win.load(earlier);
    win.clickUndo();
    await vi.advanceTimersByTimeAsync(300);
    expect(harness.undo).toHaveBeenCalledWith(earlier.id);

    win.show(later);
    rejectUndo("Those words were already kept.");
    await Promise.resolve();

    expect(win.state()).toEqual({ toast: later, undone: false, error: null });
    win.dispose?.();
  });

  it("shows the error if undoing the current toast fails", async () => {
    harness.undo.mockRejectedValueOnce("Could not write dictionary.");
    const win = openWindow();
    await win.load(earlier);

    win.clickUndo();
    await vi.advanceTimersByTimeAsync(300);

    expect(harness.undo).toHaveBeenCalledWith(earlier.id);
    expect(win.state()).toEqual({
      toast: earlier,
      undone: false,
      error: "Could not write dictionary.",
    });
    win.dispose?.();
  });

  it("cancels a pending undo timer on unmount", async () => {
    const win = openWindow();
    await win.load(earlier);
    win.clickUndo();
    win.dispose?.();
    await vi.advanceTimersByTimeAsync(350);
    expect(harness.undo).not.toHaveBeenCalled();
  });

  it("cancels a pending undo timer when the toast is closed", async () => {
    const win = openWindow();
    await win.load(earlier);
    win.clickUndo();
    win.clickClose();
    await vi.advanceTimersByTimeAsync(350);
    expect(harness.close).toHaveBeenCalledTimes(1);
    expect(harness.undo).not.toHaveBeenCalled();
    win.dispose?.();
  });
});
