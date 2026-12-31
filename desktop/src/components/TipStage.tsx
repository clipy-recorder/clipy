import { useEffect, useRef, useState, type CSSProperties } from "react";
import { TipMascot, type TipPose } from "./TipMascot";

/** How far each sound ring opens around Tip at full level, and how strong it is. */
const SOUND_RINGS = [
  { s: 0.38, o: 0.7 },
  { s: 0.72, o: 0.45 },
  { s: 1.06, o: 0.25 },
];

/**
 * Tip in the space the controls leave free. Decoration only.
 *
 * Tip hops as the pointer or the keyboard reaches Start. The hop is started
 * here rather than by a `:hover` rule, because a rule stops matching the
 * moment the pointer leaves the button and cut Tip off in mid-air: once
 * started, it runs to the end.
 */
export function TipStage({ pose, rings = false, center = false }: { pose: TipPose; rings?: boolean; center?: boolean }) {
  const stage = useRef<HTMLDivElement | null>(null);
  const [hopping, setHopping] = useState(false);
  useEffect(() => {
    const el = stage.current;
    const shell = el?.closest(".popover-shell");
    if (!el || !shell) return;
    const reached = (event: Event) => {
      const start = (event.target as Element).closest?.(".clipy-start");
      if (!start || (start as HTMLButtonElement).disabled) return;
      // From one part of the button to another is not a new arrival.
      const from = (event as MouseEvent).relatedTarget;
      if (from instanceof Node && start.contains(from)) return;
      setHopping(true);
    };
    const landed = (event: Event) => {
      if ((event as AnimationEvent).animationName === "tip-hop") setHopping(false);
    };
    shell.addEventListener("pointerover", reached);
    shell.addEventListener("focusin", reached);
    el.addEventListener("animationend", landed);
    el.addEventListener("animationcancel", landed);
    return () => {
      shell.removeEventListener("pointerover", reached);
      shell.removeEventListener("focusin", reached);
      el.removeEventListener("animationend", landed);
      el.removeEventListener("animationcancel", landed);
    };
  }, []);
  return (
    <div
      ref={stage}
      className={`clipy-stage ${center ? "clipy-stage-center" : ""} ${hopping ? "clipy-stage-hop" : ""}`}
      aria-hidden="true"
    >
      <div className="clipy-stage-in">
        {rings &&
          SOUND_RINGS.map((ring) => (
            <span key={ring.s} className="clipy-ring" style={{ "--ring-s": ring.s, "--ring-o": ring.o } as CSSProperties} />
          ))}
        <TipMascot pose={pose} size={128} />
      </div>
    </div>
  );
}
