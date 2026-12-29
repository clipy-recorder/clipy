import { useEffect, useState } from "react";
import { getActMarks, onActMarks, type ActMarks as Marks, type ActShape } from "../lib/bridge";

const NOTHING: Marks = { target: null, shapes: [] };

/** A label beside a shape, kept inside the screen. */
export function labelSpot(
  x: number,
  y: number,
  above: number,
  below: number,
  screen: { width: number; height: number },
): { left: number; top: number; transform: string } {
  const left = Math.min(Math.max(x, 130), Math.max(130, screen.width - 130));
  return y - above > 44
    ? { left, top: y - above - 10, transform: "translate(-50%, -100%)" }
    : { left, top: y + below + 10, transform: "translate(-50%, 0)" };
}

function shapeLabel(shape: ActShape, screen: { width: number; height: number }) {
  switch (shape.kind) {
    case "point": {
      const half = shape.bounds ? shape.bounds.h / 2 + 6 : 26;
      return labelSpot(shape.x, shape.y, half, half, screen);
    }
    case "circle":
      return labelSpot(shape.x, shape.y, shape.r + 4, shape.r + 4, screen);
    case "arrow":
      return labelSpot(shape.x1, shape.y1, 4, 4, screen);
    case "highlight":
      return labelSpot(shape.x + shape.w / 2, shape.y + shape.h / 2, shape.h / 2 + 4, shape.h / 2 + 4, screen);
    case "clear":
      return null;
  }
}

function Drawn({ shape }: { shape: ActShape }) {
  switch (shape.kind) {
    case "point":
      return (
        <g>
          <circle className="act-ping" cx={shape.x} cy={shape.y} r={22} />
          <circle className="act-ring" cx={shape.x} cy={shape.y} r={11} />
          <circle className="act-core" cx={shape.x} cy={shape.y} r={4} />
        </g>
      );
    case "circle":
      return <circle className="act-ring" cx={shape.x} cy={shape.y} r={shape.r} />;
    case "arrow":
      return (
        <line className="act-line" x1={shape.x1} y1={shape.y1} x2={shape.x2} y2={shape.y2} markerEnd="url(#act-arrow)" />
      );
    case "highlight":
      return <rect className="act-box" x={shape.x - 4} y={shape.y - 4} width={shape.w + 8} height={shape.h + 8} rx={8} />;
    case "clear":
      return null;
  }
}

/**
 * The clear sheet over the display a run works on (`act/overlay.rs`): the
 * place of the next step, and what Guide draws. The window ignores the mouse.
 * Labels can quote what is on screen: plain text only.
 */
export default function ActMarks() {
  const [marks, setMarks] = useState<Marks>(NOTHING);
  useEffect(() => {
    let disposed = false;
    let received = false;
    let off: (() => void) | undefined;
    void onActMarks((next) => {
      received = true;
      if (!disposed) setMarks(next);
    }).then(async (stop) => {
      if (disposed) return stop();
      off = stop;
      const now = await getActMarks().catch(() => NOTHING);
      if (!disposed && !received) setMarks(now);
    });
    return () => {
      disposed = true;
      off?.();
    };
  }, []);

  const screen = { width: window.innerWidth, height: window.innerHeight };
  const { target, shapes } = marks;
  return (
    <main className="pointer-events-none relative h-full w-full overflow-hidden bg-transparent">
      <svg className="absolute inset-0 h-full w-full" aria-hidden>
        <defs>
          <marker id="act-arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto">
            <path d="M0 0 10 5 0 10z" fill="#ff4d29" />
          </marker>
        </defs>
        {target && (
          <rect className="act-target" x={target.x - 4} y={target.y - 4} width={target.w + 8} height={target.h + 8} rx={8} />
        )}
        {shapes.map((shape, i) => (
          <Drawn key={i} shape={shape} />
        ))}
      </svg>
      {shapes.map((shape, i) => {
        const at = shapeLabel(shape, screen);
        if (!at || shape.kind === "clear" || !shape.label) return null;
        return (
          <span key={i} className="act-label" style={at}>
            {shape.label}
          </span>
        );
      })}
    </main>
  );
}
