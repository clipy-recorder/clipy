import tipHi from "../assets/tip/tip-hi.webp";
import tipRecord from "../assets/tip/tip-record.webp";
import tipSearch from "../assets/tip/tip-search.webp";
import tipSleep from "../assets/tip/tip-sleep.webp";
import tipWatch from "../assets/tip/tip-watch.webp";
import tipYay from "../assets/tip/tip-yay.webp";

const POSES = { hi: tipHi, record: tipRecord, search: tipSearch, sleep: tipSleep, watch: tipWatch, yay: tipYay };

export type TipPose = keyof typeof POSES;

/**
 * Tip, the mascot (not the in-app tips in `components/tips`). At most one per
 * screen, beside the thing it is about. Never on an error, a billing problem,
 * or anything that can be in the recorded picture: no overlay window, and no
 * recording or paused screen. The text next to it always says what is going
 * on, so the picture stays silent to screen readers.
 */
export function TipMascot({ pose, size = 96, className = "" }: { pose: TipPose; size?: number; className?: string }) {
  return (
    <span key={pose} className={`tip tip-drop shrink-0 ${className}`} style={{ width: size, height: size }}>
      {/* String(): the web app's type check reads these imports as Next images. */}
      <img src={String(POSES[pose])} alt="" width={size} height={size} draggable={false} />
    </span>
  );
}
