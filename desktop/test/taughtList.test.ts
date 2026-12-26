import { readFileSync } from "node:fs";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { IntlProvider } from "use-intl";
import { describe, expect, it } from "vitest";
import { TaughtList } from "../src/components/recorder/DoTab";
import type { ActTaught } from "../src/lib/bridge";

const desktop = JSON.parse(readFileSync(new URL("../../i18n/messages/en/desktop.json", import.meta.url), "utf8"));

function page(taught: ActTaught[]) {
  const list = createElement(TaughtList, { taught, saving: false, onTeach: async () => true, onForget: () => {} });
  return renderToStaticMarkup(createElement(IntlProvider, { locale: "en", messages: { desktop }, timeZone: "UTC", children: list }));
}

describe("what the person taught Do", () => {
  it("shows each thing with a way to remove it", () => {
    const html = page([{ said: "my mail", means: "Gmail" }, { said: "", means: "I use Brave" }]);
    for (const text of ["my mail", "Gmail", "For every task", "I use Brave"]) expect(html).toContain(text);
    for (const name of ["Remove my mail", "Remove I use Brave"]) expect(html).toContain(`aria-label="${name}"`);
  });

  it("says how to teach it, where it stays and that it allows nothing", () => {
    const html = page([]);
    for (const text of ["Remember, my mail means Gmail", "stays on this computer", "never lets a task skip a question"]) {
      expect(html).toContain(text);
    }
    expect(html).not.toContain("<ul");
  });
});
