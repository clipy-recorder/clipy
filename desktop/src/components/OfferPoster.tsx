import { useEffect, useState } from "react";

/** The running offer's poster (`lib/upgradeOffer.ts`), or nothing if it does not load. */
export function OfferPoster({ src, onLayoutChange }: { src: string; onLayoutChange?: () => void }) {
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => onLayoutChange?.(), [failed, onLayoutChange]);
  if (failed === src) return null;
  return <img src={src} alt="" onLoad={onLayoutChange} onError={() => setFailed(src)} className="block max-h-40 w-full object-cover" />;
}
