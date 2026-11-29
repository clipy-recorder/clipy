import { expect, it } from "vitest";
import { rectFromPoints, resizeRect } from "./areaSelectGeometry";

it("normalizes a selection dragged from bottom right to top left", () => {
  expect(rectFromPoints({ x: 90, y: 70 }, { x: 10, y: 20 })).toEqual({
    x: 10, y: 20, width: 80, height: 50,
  });
});

it("keeps the opposite corner fixed when a grip crosses it", () => {
  const start = { x: 10, y: 20, width: 80, height: 50 };
  expect(resizeRect(start, "nw", { x: 100, y: 100 }, { width: 160, height: 120 }))
    .toEqual({ x: 82, y: 62, width: 8, height: 8 });
});
