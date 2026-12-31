import { describe, expect, it } from "vitest";
import { nextUpgradeOfferCheck, parseUpgradeOffer, upgradeMessageAt } from "../src/lib/upgradeOffer";

const STANDARD = { title: "Upgrade to Clipy Pro", text: "$9 a month, or $72 a year.", cta: "Upgrade", page: "/pricing" };
const OFFER = {
  id: "holiday",
  title: "Holiday sale: Pro for $49",
  text: "First year, then $72 a year.",
  cta: "Upgrade",
  page: "/pricing?code=CLIPYBF26",
  price: "$49",
  endsAt: "2027-01-02T23:59:59Z",
  image: "/offers/holiday.png",
};
const DURING = Date.parse("2026-12-28T00:00:00Z");
const AFTER = Date.parse("2027-01-03T00:00:00Z");
const answer = (over: Record<string, unknown> = {}) => ({ version: 1, offer: OFFER, standard: STANDARD, ...over });

describe("the upgrade offer from clipy.online", () => {
  it("shows the running offer, with its poster", () => {
    const { offer, message } = upgradeMessageAt(parseUpgradeOffer(answer()), DURING);
    expect(message).toMatchObject({ title: "Holiday sale: Pro for $49", text: "First year, then $72 a year.", page: "/pricing?code=CLIPYBF26" });
    expect(offer?.image).toBe("https://clipy.online/offers/holiday.png");
  });

  it("shows the normal prices when no offer runs", () => {
    const { offer, message } = upgradeMessageAt(parseUpgradeOffer(answer({ offer: null })), DURING);
    expect(offer).toBeNull();
    expect(message).toEqual(STANDARD);
  });

  it("goes back to the normal prices when the offer ends, without asking again", () => {
    expect(upgradeMessageAt(parseUpgradeOffer(answer()), AFTER)).toEqual({ offer: null, message: STANDARD });
  });

  it("has nothing to add offline or on a bad answer, so the app's own text stays", () => {
    for (const raw of [null, undefined, "", [], {}, { version: 2, standard: STANDARD }, { version: 1, offer: OFFER }]) {
      expect(parseUpgradeOffer(raw)).toBeNull();
    }
    expect(upgradeMessageAt(null, DURING)).toEqual({ offer: null, message: null });
  });

  it("opens and loads only clipy.online", () => {
    for (const page of ["https://evil.example/pricing", "//evil.example", "/\\evil.example", "javascript:alert(1)", "pricing"]) {
      expect(parseUpgradeOffer(answer({ offer: { ...OFFER, page } }))?.offer).toBeNull();
      expect(parseUpgradeOffer(answer({ offer: { ...OFFER, image: page } }))?.offer?.image).toBeNull();
    }
  });

  it("drops an offer that is missing words or whose end does not read", () => {
    expect(parseUpgradeOffer(answer({ offer: { ...OFFER, title: " " } }))?.offer).toBeNull();
    expect(parseUpgradeOffer(answer({ offer: { ...OFFER, endsAt: "soon" } }))?.offer).toBeNull();
    expect(parseUpgradeOffer(answer({ offer: { ...OFFER, endsAt: null } }))?.offer?.endsAt).toBeNull();
  });

  it("asks again when the offer ends, and at least every half hour", () => {
    const end = Date.parse(OFFER.endsAt);
    expect(nextUpgradeOfferCheck(parseUpgradeOffer(answer()), end - 5000)).toBe(6000);
    expect(nextUpgradeOfferCheck(parseUpgradeOffer(answer()), DURING)).toBe(30 * 60 * 1000);
    expect(nextUpgradeOfferCheck(null, DURING)).toBe(30 * 60 * 1000);
  });
});
