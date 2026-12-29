import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { onSignInFailed, type SignInFailureReason } from "./bridge";

const KEYS = {
  certificate: "certificate",
  unreachable: "unreachable",
  refused: "refused",
  stale_link: "staleLink",
} as const satisfies Record<SignInFailureReason, string>;

/**
 * The reason the last sign-in link did not sign in, as a sentence for the
 * sign-in screen, or null. Without it a link that reached the app but could
 * not finish (a network that blocks clipy.online, a certificate the computer
 * does not trust, an old tab) left the screen on "Sign in" with nothing said.
 * `clear` hides it, for a new attempt.
 */
export function useSignInFailure(): [string | null, () => void] {
  const t = useTranslations("desktop.signInHelp.failedReasons");
  const [reason, setReason] = useState<SignInFailureReason | null>(null);
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let active = true;
    void onSignInFailed((next) => setReason(next)).then((fn) => {
      if (active) unlisten = fn;
      else fn();
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);
  return [reason ? t(KEYS[reason]) : null, () => setReason(null)];
}
