import { readFileSync } from "node:fs";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { IntlProvider } from "use-intl";
import { describe, expect, it } from "vitest";
import { ControlModel } from "../src/components/recorder/DoTab";
import type { ActControlModel } from "../src/lib/bridge";

const LOCALES = ["en", "es", "hi", "ja", "pt-BR", "zh-CN"] as const;
type Locale = (typeof LOCALES)[number];

const fresh: ActControlModel = { runs: true, on: false, installed: false, downloading: false, keptBytes: 0, sizeBytes: 3_193_123_456 };

function page(model: ActControlModel, locale: Locale = "en") {
  const file = new URL(`../../i18n/messages/${locale}/desktop.json`, import.meta.url);
  const desktop = JSON.parse(readFileSync(file, "utf8"));
  const card = createElement(ControlModel, { model, saving: false, onSave: () => {}, onChanged: () => {} });
  const html = renderToStaticMarkup(
    createElement(IntlProvider, { locale, messages: { desktop }, timeZone: "UTC", children: card }),
  );
  return html.replace(/<[^>]*>/g, "|");
}

describe("the card for the model that picks controls", () => {
  it("says how large it is, where it comes from and where it stays before the button", () => {
    const text = page(fresh);
    const button = text.indexOf("Download (3.2 GB)");
    for (const fact of ["3.2 GB, from Hugging Face", "stays on this Mac", "without internet", "Apache License 2.0"]) {
      expect(text.indexOf(fact), fact).toBeGreaterThan(-1);
      expect(text.indexOf(fact), fact).toBeLessThan(button);
    }
    expect(text).not.toContain("Remove");
  });

  it("is a choice: Do works without it and nothing comes unasked", () => {
    const text = page(fresh);
    const button = text.indexOf("Download (3.2 GB)");
    for (const word of ["(optional)", "Do works without it", "Nothing is downloaded or used until you press Download"]) {
      expect(text.indexOf(word), word).toBeGreaterThan(-1);
      expect(text.indexOf(word), word).toBeLessThan(button);
    }
    expect(text).not.toContain("cannot run it");
  });

  it("says what a Mac that cannot run it needs, and offers no download", () => {
    const text = page({ ...fresh, runs: false });
    expect(text).toContain("macOS 27 or later and 16 GB");
    expect(text).not.toContain("Download (");
    // What came from another Mac can still go.
    expect(page({ ...fresh, runs: false, installed: true })).toContain("Remove");
  });

  it("goes on with a stopped download, or throws it away", () => {
    const text = page({ ...fresh, keptBytes: 5 });
    expect(text).toContain("Continue the download");
    expect(text).toContain("Remove");
  });

  it("can be stopped while it downloads, also when the page was opened again", () => {
    const text = page({ ...fresh, downloading: true });
    expect(text).toContain("Stop");
    expect(text).not.toContain("Download (");
  });

  it("can be turned off or removed once it is there", () => {
    const text = page({ ...fresh, installed: true, on: true });
    expect(text).toContain("Downloaded.");
    expect(text).toContain("Remove");
    expect(text).not.toContain("Download (");
  });

  it("speaks every language of the app", () => {
    const words = LOCALES.map((locale) => page(fresh, locale));
    for (const text of words) {
      expect(text).toContain("3.2 GB");
      expect(text).not.toContain("desktop.settings");
    }
    expect(new Set(words).size).toBe(6);
  });
});
