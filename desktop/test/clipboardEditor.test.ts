// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ClipboardHistory from "../src/routes/ClipboardHistory";

const { invoke, platform } = vi.hoisted(() => ({
  invoke: vi.fn(),
  platform: { isMacOS: false, deviceName: "PC" },
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-store", () => ({
  LazyStore: class { get() { return Promise.resolve(true); } },
}));
vi.mock("../src/lib/platform", () => platform);
vi.mock("../src/lib/recorderLook", () => ({ followSystemLook: () => () => {} }));
vi.mock("../src/lib/messages", () => ({ useDesktopT: () => (key: string) => key }));

let container: HTMLDivElement;
let root: Root;
const original = "Synthetic saved entry";
const draft = "Distinct unsaved draft 日本語";

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  Object.defineProperty(HTMLElement.prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
  invoke.mockReset();
  invoke.mockImplementation(async (command: string) => {
    if (command === "get_clipboard_history") return [{ id: 7, copiedAt: 0, text: original }];
    if (["edit_clipboard_entry", "paste_clipboard_entry", "hide_clipboard_history"].includes(command)) return;
    throw new Error(`Unexpected command: ${command}`);
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => root.render(createElement(ClipboardHistory)));
  invoke.mockClear();
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  delete (HTMLElement.prototype as Partial<HTMLElement>).scrollIntoView;
  vi.unstubAllGlobals();
});

async function key(target: Element, name: string, options: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...options });
  await act(async () => { target.dispatchEvent(event); });
  return event;
}

function editor() { return container.querySelector("textarea"); }
function search() { return container.querySelector("input")!; }
function modifier() { return platform.isMacOS ? { metaKey: true } : { ctrlKey: true }; }

async function edit() {
  await key(search(), "e", modifier());
  const field = editor()!;
  expect(field.value).toBe(original);
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field, draft);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(editor()?.value).toBe(draft);
  return field;
}

for (const mac of [false, true]) {
  describe(mac ? "macOS editor shortcuts" : "Control editor shortcuts", () => {
    beforeEach(() => { platform.isMacOS = mac; });

    for (const composition of [{ isComposing: true }, { isComposing: false, keyCode: 229 }]) {
      for (const shortcut of ["Escape", "Enter"]) {
        it(`preserves the draft for ${shortcut} with ${JSON.stringify(composition)}`, async () => {
          const field = await edit();
          const bubbled = vi.fn();
          const outer = document.createElement("div");
          container.before(outer);
          outer.append(container);
          outer.addEventListener("keydown", bubbled);
          const event = await key(field, shortcut, {
            ...(shortcut === "Enter" ? modifier() : {}),
            ...composition,
          });
          outer.replaceWith(container);
          expect(editor()?.value).toBe(draft);
          expect(event.defaultPrevented).toBe(false);
          expect(bubbled).not.toHaveBeenCalled();
          expect(invoke).not.toHaveBeenCalled();
          // Once composition ends the same draft can still be saved.
          await key(field, "Enter", modifier());
          expect(invoke).toHaveBeenCalledWith("edit_clipboard_entry", { id: 7, text: draft });
          expect(editor()).toBeNull();
        });
      }
    }

    it("still cancels on ordinary Escape without altering the saved entry", async () => {
      const event = await key(await edit(), "Escape");
      expect(event.defaultPrevented).toBe(true);
      expect(editor()).toBeNull();
      expect(invoke).not.toHaveBeenCalled();
      await key(search(), "e", modifier());
      expect(editor()?.value).toBe(original);
    });

    it("still saves on the ordinary platform modifier plus Enter", async () => {
      const event = await key(await edit(), "Enter", modifier());
      expect(event.defaultPrevented).toBe(true);
      expect(invoke).toHaveBeenCalledWith("edit_clipboard_entry", { id: 7, text: draft });
      expect(invoke.mock.calls.filter(([command]) => command === "edit_clipboard_entry")).toHaveLength(1);
      expect(editor()).toBeNull();
    });

    it("leaves plain Enter and the other platform's modifier to the textarea", async () => {
      const field = await edit();
      expect((await key(field, "Enter")).defaultPrevented).toBe(false);
      expect((await key(field, "Enter", mac ? { ctrlKey: true } : { metaKey: true })).defaultPrevented).toBe(false);
      expect(editor()?.value).toBe(draft);
      expect(invoke).not.toHaveBeenCalled();
    });
  });
}

it("retains picker/search composition protection", async () => {
  for (const composition of [{ isComposing: true }, { isComposing: false, keyCode: 229 }]) {
    for (const name of ["Escape", "Enter"]) {
      expect((await key(search(), name, composition)).defaultPrevented).toBe(false);
      expect(invoke).not.toHaveBeenCalled();
    }
  }
  await key(search(), "Enter");
  expect(invoke).toHaveBeenCalledWith("paste_clipboard_entry", { id: 7 });
});
