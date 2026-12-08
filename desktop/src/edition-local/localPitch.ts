/// <reference types="vite/client" />
/**
 * The cards Clipy Local pitches on its home sheet, served by clipy.online
 * (`lib/desktop/localPitch.ts` in the monorepo) so they change without an app
 * release. The request sends only the app's language: no account, cookie or
 * device id. Offline, or on any bad answer, the app shows no card.
 */

/** `VITE_LOCAL_PITCH_URL` points a dev run at a local webapp; release builds ignore it. */
const DEV_PITCH_URL: string | undefined = import.meta.env.DEV ? import.meta.env.VITE_LOCAL_PITCH_URL : undefined;
export const LOCAL_PITCH_URL = DEV_PITCH_URL || "https://clipy.online/api/desktop/local-pitch";
const SITE_ORIGIN = "https://clipy.online";
const DISMISSED_KEY = "clipy-local:pitch-dismissed";
/** A dismissed card comes back after this long. */
const DISMISS_FOR_MS = 7 * 24 * 60 * 60 * 1000;
const MAX_TEXT = 280;

export interface LocalPitchCard {
  id: string;
  title: string;
  body: string;
  cta: string;
  url: string;
  note?: string;
}

function text(value: unknown, max = MAX_TEXT): string | null {
  return typeof value === "string" && value.trim() && value.length <= max ? value : null;
}

/** Only https://clipy.online links: a bad response must not open anything else. */
function siteUrl(value: unknown): string | null {
  if (typeof value !== "string") return null;
  try {
    const url = new URL(value);
    return url.origin === SITE_ORIGIN ? url.toString() : null;
  } catch {
    return null;
  }
}

/** Keeps the cards that are well formed and drops the rest. */
export function parseLocalPitch(raw: unknown): LocalPitchCard[] {
  if (!raw || typeof raw !== "object") return [];
  const { version, cards } = raw as { version?: unknown; cards?: unknown };
  if (version !== 1 || !Array.isArray(cards)) return [];
  return cards.flatMap((card): LocalPitchCard[] => {
    if (!card || typeof card !== "object") return [];
    const c = card as Record<string, unknown>;
    const id = text(c.id, 64);
    const title = text(c.title, 80);
    const body = text(c.body);
    const cta = text(c.cta, 40);
    const url = siteUrl(c.url);
    if (!id || !title || !body || !cta || !url) return [];
    const note = text(c.note, 120) ?? undefined;
    return [{ id, title, body, cta, url, ...(note ? { note } : {}) }];
  });
}

/** `locale` is the app's language, so the card comes back in it. */
export async function fetchLocalPitch(locale: string, signal?: AbortSignal): Promise<LocalPitchCard[]> {
  try {
    const url = `${LOCAL_PITCH_URL}?lang=${encodeURIComponent(locale)}`;
    const res = await fetch(url, { signal, credentials: "omit", cache: "no-store" });
    return res.ok ? parseLocalPitch(await res.json()) : [];
  } catch {
    return [];
  }
}

function readDismissed(): Record<string, number> {
  try {
    const parsed = JSON.parse(localStorage.getItem(DISMISSED_KEY) ?? "{}");
    return parsed && typeof parsed === "object" ? (parsed as Record<string, number>) : {};
  } catch {
    return {};
  }
}

export function dismissLocalPitch(id: string, now = Date.now()): void {
  try {
    localStorage.setItem(DISMISSED_KEY, JSON.stringify({ ...readDismissed(), [id]: now }));
  } catch {
    // Storage full or blocked: the card just shows again next time.
  }
}

/** The first card not dismissed in the last week. */
export function pickLocalPitch(cards: LocalPitchCard[], now = Date.now()): LocalPitchCard | null {
  const dismissed = readDismissed();
  return cards.find((card) => !(now - (dismissed[card.id] ?? 0) < DISMISS_FOR_MS)) ?? null;
}
