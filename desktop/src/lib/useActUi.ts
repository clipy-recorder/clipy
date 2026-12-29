import { useEffect, useState } from "react";
import { getActUi, onActUi, type ActUi } from "./bridge";

/** What a run of Do or Guide shows now. Null: nothing. */
export function useActUi(): ActUi | null {
  const [ui, setUi] = useState<ActUi | null>(null);
  useEffect(() => {
    let disposed = false;
    let received = false;
    let off: (() => void) | undefined;
    void onActUi((next) => {
      received = true;
      if (!disposed) setUi(next);
    }).then(async (stop) => {
      if (disposed) return stop();
      off = stop;
      const now = await getActUi().catch(() => null);
      if (!disposed && !received) setUi(now);
    });
    return () => {
      disposed = true;
      off?.();
    };
  }, []);
  return ui;
}
