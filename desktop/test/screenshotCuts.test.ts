import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { applyCuts } from "../src/vendor/lib/screenshots/render";
import type { Cut } from "../src/vendor/lib/screenshots/types";

// A canvas stub: enough of the 2D API for applyCuts, recording each drawImage.
interface DrawCall {
  source: unknown;
  sx: number;
  sy: number;
  sw: number;
  sh: number;
}
function fakeCanvas(width = 0, height = 0) {
  const draws: DrawCall[] = [];
  return {
    width,
    height,
    draws,
    getContext: () => ({
      drawImage: (source: unknown, sx: number, sy: number, sw: number, sh: number) =>
        draws.push({ source, sx, sy, sw, sh }),
    }),
  };
}
type FakeCanvas = ReturnType<typeof fakeCanvas>;

function cut(axis: Cut["axis"], from: number, to: number): Cut {
  return { axis, from, to };
}
const run = (source: FakeCanvas, cuts: Cut[]) =>
  applyCuts(source as unknown as HTMLCanvasElement, cuts, null) as unknown as FakeCanvas;

describe("applyCuts", () => {
  beforeEach(() => {
    (globalThis as { document?: unknown }).document = { createElement: () => fakeCanvas() };
  });
  afterEach(() => {
    delete (globalThis as { document?: unknown }).document;
  });

  it("keeps a valid column cut when a full-row removal clears the other axis", () => {
    const out = run(fakeCanvas(100, 100), [cut("rows", 0, 100), cut("columns", 0, 20)]);
    expect([out.width, out.height]).toEqual([80, 100]);
    expect(out.draws).toEqual([{ source: expect.anything(), sx: 20, sy: 0, sw: 80, sh: 100 }]);
  });

  it("keeps a valid row cut when a full-column removal clears the other axis", () => {
    const out = run(fakeCanvas(100, 100), [cut("columns", 0, 100), cut("rows", 0, 20)]);
    expect([out.width, out.height]).toEqual([100, 80]);
  });

  it("applies an ordinary single-axis cut", () => {
    const out = run(fakeCanvas(100, 100), [cut("columns", 0, 20)]);
    expect([out.width, out.height]).toEqual([80, 100]);
  });

  it("returns the source when both axes are fully removed", () => {
    const source = fakeCanvas(100, 100);
    expect(run(source, [cut("rows", 0, 100), cut("columns", 0, 100)])).toBe(source);
  });
});
