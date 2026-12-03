// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { IntlProvider } from "use-intl";
import { invoke } from "@tauri-apps/api/core";
import { LocalPreferences } from "../src/edition-local/LocalPreferences";
import type { LocalSettingsDto, SaveLocalSettingsRequest } from "../src/edition-local/settings-api";
import messages from "../src/vendor/i18n/messages/en/desktop.json";
import { englishT as t } from "../src/lib/messages";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../src/lib/i18n", () => ({ useLanguageChoice: () => ({ locale: "en" }) }));
vi.mock("../src/components/recorder/MeetingSettings", () => ({ MeetingSettings: () => null }));

type Section = "model" | "transcription";
const initial = (): LocalSettingsDto => ({
  model: { preset: "openai", model: null, baseUrl: null, hasApiKey: false },
  transcription: { kind: "openai", localModel: null, model: null, hasApiKey: false },
});
let container: HTMLDivElement;
let root: Root;
let requests: SaveLocalSettingsRequest[];
let pending: Array<{ resolve: (value: LocalSettingsDto) => void; reject: (reason: string) => void }>;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  requests = [];
  pending = [];
  vi.mocked(invoke).mockImplementation((command, args) => {
    if (command === "get_local_settings") return Promise.resolve(initial()) as ReturnType<typeof invoke>;
    if (command === "save_local_settings") {
      requests.push((args as { settings: SaveLocalSettingsRequest }).settings);
      return new Promise((resolve, reject) => pending.push({ resolve, reject })) as ReturnType<typeof invoke>;
    }
    throw new Error(`Unexpected command: ${command}`);
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.clearAllMocks();
});
async function mount(settings = initial()) {
  vi.mocked(invoke).mockImplementationOnce(() => Promise.resolve(settings) as ReturnType<typeof invoke>);
  await act(async () => root.render(createElement(IntlProvider, { locale: "en", messages: { desktop: messages },
    children: createElement(LocalPreferences, { version: "test", onWhatsNew: () => {} }) })));
}
function labelled<T extends Element>(label: string): T | null {
  return Array.from(container.querySelectorAll("[aria-label]")).find((e) => e.getAttribute("aria-label") === label) as T | null ?? null;
}
function key(section: Section, provider = "OpenAI") {
  const label = section === "model" ? t("local.preferences.model.apiKey") : t("local.preferences.transcription.providerApiKey", { provider });
  return labelled<HTMLInputElement>(label) ?? labelled<HTMLInputElement>(t("local.preferences.key.optional", { label }));
}
function saveButton(section: Section) {
  return labelled<HTMLButtonElement>(t(`local.preferences.${section}.saveLabel`, { action: t("local.preferences.save") }))!;
}
async function change(input: HTMLInputElement | HTMLSelectElement, value: string) {
  await act(async () => {
    const prototype = input instanceof HTMLSelectElement ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event(input instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
  });
}
async function click(button: HTMLButtonElement) {
  await act(async () => button.click());
}
function storedFirst(section: Section): LocalSettingsDto {
  const next = initial();
  next[section].hasApiKey = true;
  return next;
}

for (const section of ["model", "transcription"] as const) {
  describe(`${section} preferences save`, () => {
    it("preserves a newer visible key draft and submits it next", async () => {
      await mount();
      await change(key(section)!, "first-key");
      await click(saveButton(section));
      expect(requests[0][section]?.apiKey).toEqual({ action: "set", value: "first-key" });
      await change(key(section)!, "newer-key");
      await act(async () => pending[0].resolve(storedFirst(section)));
      expect(key(section)?.value).toBe("newer-key");
      expect(saveButton(section).getAttribute("aria-disabled")).toBe("false");
      expect(saveButton(section).parentElement!.querySelector('[role="status"]')!.textContent).toBe("");
      await click(saveButton(section));
      expect(requests[1][section]?.apiKey).toEqual({ action: "set", value: "newer-key" });
    });

    it("preserves a different provider's draft even with the same key text", async () => {
      await mount();
      await change(key(section)!, "same-fake-key");
      await click(saveButton(section));
      await change(labelled<HTMLSelectElement>(t(`local.preferences.${section}.title`))!, "groq");
      await change(key(section, "Groq")!, "same-fake-key");
      await act(async () => pending[0].resolve(storedFirst(section)));
      expect(key(section, "Groq")?.value).toBe("same-fake-key");
      expect(saveButton(section).parentElement!.querySelector('[role="status"]')!.textContent).toBe("");
      await click(saveButton(section));
      expect(requests[1][section]).toMatchObject({ apiKey: { action: "set", value: "same-fake-key" } });
      expect(section === "model" ? requests[1].model?.preset : requests[1].transcription?.kind).toBe("groq");
    });

    it("preserves a newer replacement for an existing key", async () => {
      await mount(storedFirst(section));
      const label = section === "model" ? t("local.preferences.model.apiKey") : t("local.preferences.transcription.providerApiKey", { provider: "OpenAI" });
      await click(labelled<HTMLButtonElement>(t("local.preferences.key.replaceLabel", { label }))!);
      await change(key(section)!, "first-replacement");
      await click(saveButton(section));
      await change(key(section)!, "newer-replacement");
      await act(async () => pending[0].resolve(storedFirst(section)));
      expect(key(section)?.value).toBe("newer-replacement");
      await click(saveButton(section));
      expect(requests[1][section]?.apiKey).toEqual({ action: "set", value: "newer-replacement" });
    });

    it("preserves a failed draft and permits retry", async () => {
      await mount();
      await change(key(section)!, "retry-key");
      await click(saveButton(section));
      await act(async () => pending[0].reject("Synthetic save failure"));
      expect(key(section)?.value).toBe("retry-key");
      expect(saveButton(section).getAttribute("aria-disabled")).toBe("false");
      expect(saveButton(section).parentElement!.querySelector('[role="alert"]')!.textContent).toBe("Synthetic save failure");
      await click(saveButton(section));
      expect(requests[1][section]?.apiKey).toEqual({ action: "set", value: "retry-key" });
      await act(async () => pending[1].resolve(storedFirst(section)));
      expect(key(section)).toBeNull();
    });

    it("can remove a saved key normally", async () => {
      await mount(storedFirst(section));
      const label = section === "model" ? t("local.preferences.model.apiKey") : t("local.preferences.transcription.providerApiKey", { provider: "OpenAI" });
      await click(labelled<HTMLButtonElement>(t("local.preferences.key.replaceLabel", { label }))!);
      await click(saveButton(section));
      expect(requests[0][section]?.apiKey).toEqual({ action: "clear" });
      await act(async () => pending[0].resolve(initial()));
      expect(key(section)?.value).toBe("");
      if (section === "transcription") expect(saveButton(section).getAttribute("aria-disabled")).toBe("true");
    });

    it("retains a newer empty draft as an explicit removal", async () => {
      await mount();
      await change(key(section)!, "first-key");
      await click(saveButton(section));
      await change(key(section)!, "");
      await act(async () => pending[0].resolve(storedFirst(section)));
      expect(key(section)?.value).toBe("");
      await click(saveButton(section));
      expect(requests[1][section]?.apiKey).toEqual({ action: "clear" });
    });

    it("clears the submitted draft when no edit intervenes", async () => {
      await mount();
      await change(key(section)!, "first-key");
      await click(saveButton(section));
      await act(async () => pending[0].resolve(storedFirst(section)));
      expect(key(section)).toBeNull();
      expect(saveButton(section).parentElement!.querySelector('[role="status"]')!.textContent).not.toBe("");
      if (section === "transcription") expect(saveButton(section).getAttribute("aria-disabled")).toBe("true");
    });
  });
}

it("preserves newer custom model and URL edits without claiming they were saved", async () => {
  const settings = initial();
  settings.model = { preset: "custom", model: "first-model", baseUrl: "http://localhost:8000/v1", hasApiKey: false };
  await mount(settings);
  await change(key("model")!, "first-key");
  await click(saveButton("model"));
  await change(labelled<HTMLInputElement>(t("local.preferences.model.modelLabel"))!, "new-model");
  await change(labelled<HTMLInputElement>(t("local.preferences.model.baseUrlLabel"))!, "http://localhost:9000/v1");
  await act(async () => pending[0].resolve({ ...settings, model: { ...settings.model, hasApiKey: true } }));
  expect(saveButton("model").parentElement!.querySelector('[role="status"]')!.textContent).toBe("");
  await click(saveButton("model"));
  expect(requests[1].model).toMatchObject({ model: "new-model", baseUrl: "http://localhost:9000/v1" });
});

it("keeps transcription edits independent of a model save", async () => {
  await mount();
  await change(key("model")!, "model-key");
  await click(saveButton("model"));
  await change(key("transcription")!, "transcription-key");
  await act(async () => pending[0].resolve(storedFirst("model")));
  expect(key("transcription")?.value).toBe("transcription-key");
  await click(saveButton("transcription"));
  expect(requests[1]).toMatchObject({ transcription: { apiKey: { action: "set", value: "transcription-key" } } });
  expect(requests[1].model).toBeUndefined();
});

it("keeps a transcription model edit dirty after an earlier save", async () => {
  await mount();
  await change(key("transcription")!, "first-key");
  await click(saveButton("transcription"));
  await change(labelled<HTMLInputElement>(t("local.preferences.transcription.modelLabel"))!, "new-model");
  await act(async () => pending[0].resolve(storedFirst("transcription")));
  expect(saveButton("transcription").getAttribute("aria-disabled")).toBe("false");
  expect(saveButton("transcription").parentElement!.querySelector('[role="status"]')!.textContent).toBe("");
  await click(saveButton("transcription"));
  expect(requests[1].transcription?.model).toBe("new-model");
});
