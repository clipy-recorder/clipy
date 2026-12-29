/**
 * What the app says where it asks for an upgrade, served by clipy.online
 * (`lib/server/upgradeOffer.ts` in the monorepo): the offer that is running,
 * and the normal title and prices for when none is. An offer starts, changes
 * and ends on the server, so none of that needs an app release.
 *
 * Offline, on an error, or on any answer that does not read, the app falls back
 * to its own plain upgrade text with no price, never to an empty card.
 */
import { useEffect, useState } from "react";
import { useLocale } from "use-intl";
import { getUpgradeOffer } from "./bridge";

const SITE_ORIGIN = "https://clipy.online";
/** Asked again this often while the card stays on screen. */
const REFRESH_MS = 30 * 60 * 1000;
/** Coming back to the app asks again only after this long. */
const FRESH_MS = 60 * 1000;

export interface UpgradeMessage {
  title: string;
  text: string;
  cta: string;
  /** A path on clipy.online. */
  page: string;
}

export interface UpgradeOffer extends UpgradeMessage {
  id: string;
  endsAt: number | null;
  /** Full https://clipy.online address of the poster, when there is one. */
  image: string | null;
}

export interface UpgradeOfferFeed {
  offer: UpgradeOffer | null;
  standard: UpgradeMessage;
}

function text(value: unknown, max: number): string | null {
  return typeof value === "string" && value.trim() && value.length <= max ? value : null;
}

function time(value: unknown): number | null {
  const at = typeof value === "string" ? Date.parse(value) : NaN;
  return Number.isFinite(at) ? at : null;
}

/** The address of a clipy.online path. A bad answer must not open or load anything else. */
export function sitePath(value: unknown): URL | null {
  if (typeof value !== "string" || !value.startsWith("/")) return null;
  try {
    const url = new URL(value, SITE_ORIGIN);
    return url.origin === SITE_ORIGIN ? url : null;
  } catch {
    return null;
  }
}

function parseMessage(raw: unknown): UpgradeMessage | null {
  if (!raw || typeof raw !== "object") return null;
  const m = raw as Record<string, unknown>;
  const title = text(m.title, 100);
  const body = text(m.text, 280);
  const cta = text(m.cta, 40);
  const page = sitePath(m.page);
  return title && body && cta && page ? { title, text: body, cta, page: page.pathname + page.search } : null;
}

function parseOffer(raw: unknown): UpgradeOffer | null {
  const message = parseMessage(raw);
  if (!message) return null;
  const o = raw as Record<string, unknown>;
  const id = text(o.id, 80);
  // An end that does not read would leave the offer up for good.
  if (!id || (o.endsAt != null && time(o.endsAt) === null)) return null;
  return {
    ...message,
    id,
    endsAt: time(o.endsAt),
    image: sitePath(o.image)?.toString() ?? null,
  };
}

/** Null when the answer is not one this app can show. */
export function parseUpgradeOffer(raw: unknown): UpgradeOfferFeed | null {
  if (!raw || typeof raw !== "object") return null;
  const { version, offer, standard } = raw as Record<string, unknown>;
  const normal = parseMessage(standard);
  if (version !== 1 || !normal) return null;
  return { offer: parseOffer(offer), standard: normal };
}

/** The offer while it runs, else the normal text. */
export function upgradeMessageAt(
  feed: UpgradeOfferFeed | null,
  now: number,
): { offer: UpgradeOffer | null; message: UpgradeMessage | null } {
  const offer = feed?.offer && (feed.offer.endsAt === null || now < feed.offer.endsAt) ? feed.offer : null;
  return { offer, message: offer ?? feed?.standard ?? null };
}

/** How long to wait before looking again: the end of the offer, or the usual rhythm. */
export function nextUpgradeOfferCheck(feed: UpgradeOfferFeed | null, now: number): number {
  const end = feed?.offer?.endsAt ?? 0;
  return end > now ? Math.min(REFRESH_MS, end - now + 1000) : REFRESH_MS;
}

/** The running offer and the text to show, null until the server has answered. */
export function useUpgradeOffer(): { offer: UpgradeOffer | null; message: UpgradeMessage | null } {
  const locale = useLocale();
  const [feed, setFeed] = useState<UpgradeOfferFeed | null>(null);
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    let active = true;
    let timer: number | undefined;
    let askedAt = 0;
    const look = async () => {
      window.clearTimeout(timer);
      askedAt = Date.now();
      const answer = parseUpgradeOffer(await getUpgradeOffer(locale).catch(() => null));
      if (!active) return;
      setFeed(answer);
      setNow(Date.now());
      timer = window.setTimeout(() => {
        // Drops an ended offer at once, even if the next answer never comes.
        setNow(Date.now());
        void look();
      }, nextUpgradeOfferCheck(answer, Date.now()));
    };
    void look();
    const onReturn = () => {
      setNow(Date.now());
      if (document.visibilityState === "visible" && Date.now() - askedAt > FRESH_MS) void look();
    };
    window.addEventListener("focus", onReturn);
    document.addEventListener("visibilitychange", onReturn);
    return () => {
      active = false;
      window.clearTimeout(timer);
      window.removeEventListener("focus", onReturn);
      document.removeEventListener("visibilitychange", onReturn);
    };
  }, [locale]);

  return upgradeMessageAt(feed, now);
}
