// @vitest-environment jsdom
import { act, createElement as h, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { IntlProvider } from "use-intl";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import desktop from "../src/vendor/i18n/messages/en/desktop.json";
import type { ActCard as Card, ActTaskForm, ActUi } from "../src/lib/bridge";

const shown = vi.hoisted(() => ({ ui: null as ActUi | null }));
vi.mock("../src/lib/useActUi", () => ({ useActUi: () => shown.ui }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));

import { SavedTasks } from "../src/components/recorder/SavedTasks";
import ActCard from "../src/routes/ActCard";
import ActTask, { kept, textsOf } from "../src/routes/ActTask";

const inEnglish = (children: ReactNode) => h(IntlProvider, { locale: "en", messages: { desktop }, timeZone: "UTC", children });

type Ended = Extract<Card, { kind: "ended" }>;

function card(change: Partial<Ended>): string {
  const ended: Ended = { kind: "ended", how: "done", summary: "", steps: [], recording: false, guide: false, note: null, againAtMs: null, saving: "no", finish: false, ...change };
  shown.ui = { phase: "done", mode: "background", task: "Add Ada", line: "", handsFree: false, recording: null, card: ended };
  return renderToStaticMarkup(inEnglish(h(ActCard)));
}

describe("the card of a run that ended", () => {
  const words = desktop.act.ended;
  it("offers to save only what can be saved, and says why not", () => {
    expect(card({})).not.toContain(words.saveToRepeat);
    expect(card({ saving: "offer" })).toContain(words.saveToRepeat);
    const cannot = card({ saving: { cannot: "drag" } });
    expect(cannot).toContain(words.cannotSave.drag);
    expect(cannot).not.toContain(words.saveToRepeat);
  });

  it("offers the AI for the rest of a saved task that stopped at a step", () => {
    expect(card({ how: "question" })).not.toContain(words.finishWithAi);
    const lost = card({ how: "lost", finish: true, summary: "Step 2 of 3 could not be done." });
    expect(lost).toContain(words.finishWithAi);
    expect(lost).toContain(words.title.lost);
    expect(lost).toContain("Step 2 of 3");
  });
});

describe("the texts of a task to save", () => {
  const form: ActTaskForm = {
    kind: "save",
    name: "Add Ada",
    texts: [
      { field: "Name", text: "Ada", secret: false },
      { field: "Note", text: "", secret: false },
      { field: "Code", text: "", secret: true },
    ],
  };

  it("asks for what was not kept, and always for a secret", () => {
    expect(textsOf(form).map((text) => text.ask)).toEqual([false, true, true]);
    expect(kept(textsOf(form))).toEqual(["Ada", null, null]);
  });

  it("keeps a text only while it is not to be asked for", () => {
    const [name, note] = textsOf(form);
    expect(kept([{ ...name, ask: true }, { ...note, ask: false, text: "Hi" }])).toEqual([null, "Hi"]);
  });
});

describe("in a window", () => {
  let container: HTMLDivElement;
  let root: Root;
  let answers: Record<string, unknown>;
  beforeEach(() => {
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
    answers = {};
    vi.mocked(invoke).mockImplementation((command) => Promise.resolve(answers[command]) as ReturnType<typeof invoke>);
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.clearAllMocks();
  });
  const press = (label: string) =>
    act(async () => {
      const button = [...container.querySelectorAll("button")].find((b) => b.textContent === label || b.ariaLabel === label);
      expect(button, label).toBeTruthy();
      expect(button?.disabled, label).toBe(false);
      button?.click();
    });
  const write = (id: string, text: string) =>
    act(async () => {
      const field = container.querySelector<HTMLTextAreaElement>(`#${id}`);
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(field, text);
      field?.dispatchEvent(new Event("input", { bubbles: true }));
    });

  it("saves a task under its name, with the texts the person keeps", async () => {
    const words = desktop.act.saved;
    answers.act_task_form = { kind: "save", name: "Add Ada", texts: [{ field: "Name", text: "", secret: false }, { field: "Code", text: "", secret: true }] };
    await act(async () => root.render(inEnglish(h(ActTask))));
    expect(container.querySelector<HTMLInputElement>("#ask-1")?.disabled).toBe(true);
    await act(async () => container.querySelector<HTMLInputElement>("#ask-0")?.click());
    // Nothing is kept yet, and nothing would be asked for either.
    expect([...container.querySelectorAll("button")].find((b) => b.textContent === words.save)?.disabled).toBe(true);
    await write("text-0", "Ada");
    await press(words.save);
    expect(invoke).toHaveBeenCalledWith("act_task_save", { name: "Add Ada", texts: ["Ada", null] });
  });

  it("asks for the texts of a task before it runs", async () => {
    answers.act_task_form = { kind: "fill", id: "1", name: "Add a person", fields: ["Name"] };
    await act(async () => root.render(inEnglish(h(ActTask))));
    expect(container.textContent).toContain("Add a person");
    await write("text-0", "Grace");
    await press(desktop.act.saved.run);
    expect(invoke).toHaveBeenCalledWith("act_task_fill", { texts: ["Grace"] });
  });

  it("lists the saved tasks, and shows nothing before there is one", async () => {
    const words = desktop.settings.do.saved;
    answers.get_saved_tasks = { tasks: [], last: null };
    await act(async () => root.render(inEnglish(h(SavedTasks))));
    expect(container.textContent).toBe("");
    await act(async () => root.render(null));
    answers.get_saved_tasks = { tasks: [{ id: "a1", name: "Weekly report", steps: 3, asks: ["Name"] }], last: "Add Ada" };
    answers.delete_saved_task = { tasks: [], last: null };
    await act(async () => root.render(inEnglish(h(SavedTasks))));
    expect(container.textContent).toContain("3 steps. Asks for: Name");
    await press(words.saveLast);
    expect(invoke).toHaveBeenCalledWith("act_task_name");
    await press("Run Weekly report");
    expect(invoke).toHaveBeenCalledWith("run_saved_task", { id: "a1" });
    await press(words.rename);
    await press(words.save);
    expect(invoke).toHaveBeenCalledWith("rename_saved_task", { id: "a1", name: "Weekly report" });
    await press(words.cancel);
    await press(words.delete);
    expect(invoke).toHaveBeenCalledWith("delete_saved_task", { id: "a1" });
    expect(container.textContent).toBe("");
  });
});
