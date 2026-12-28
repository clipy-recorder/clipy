// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { IntlProvider } from "use-intl";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import LocalModePanel from "../src/components/LocalModePanel";
import { MeetingPanel } from "../src/components/MeetingPanel";
import Library from "../src/routes/Library";
import Viewer from "../src/routes/Viewer";
import type { LocalLibraryRowDto, LocalRecordingDto, MeetingDto } from "../src/lib/bridge";
import messages from "../src/vendor/i18n/messages/en/desktop.json";

const { playSpy } = vi.hoisted(() => ({ playSpy: vi.fn().mockResolvedValue(undefined) }));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  convertFileSrc: (path: string) => `asset://${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@tauri-apps/plugin-shell", () => ({
  open: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("../src/lib/recorderLook", () => ({ followSystemLook: () => () => {} }));
vi.mock("../src/lib/recordingVideo", () => ({
  useRecordingVideoSrc: (path: string | null | undefined) => (path ? `asset://${path}` : undefined),
}));

const RECORDING: LocalRecordingDto = {
  id: "rec-1",
  title: "Initial Title",
  directory: "/tmp/rec-1",
  videoPath: "/tmp/rec-1/recording.mp4",
  arecPath: "/tmp/rec-1/recording.arec",
  durationMs: 10_000,
  recordedAtMs: 1_700_000_000_000,
  stage: "ready",
  message: "",
  segments: [
    { startMs: 1000, endMs: 2500, text: "hello world" },
    { startMs: 5000, endMs: 6500, text: "hello again" },
  ],
  transcriptGaps: [],
  frames: [],
  clickCount: 0,
  sealed: true,
};

const LIBRARY_ROW: LocalLibraryRowDto = {
  id: "rec-1",
  stage: "ready",
  message: "",
  updatedAtMs: 1_700_000_000_000,
  recordedAtMs: 1_700_000_000_000,
  bytes: 4096,
  kept: false,
  expiresAtMs: null,
  arecPath: "/tmp/rec-1/recording.arec",
  videoPath: "/tmp/rec-1/recording.mp4",
  durationMs: 10_000,
  title: "Initial Title",
  preview: "hello world",
  thumbnailPath: null,
  momentCount: 0,
  sealed: true,
  origin: "user",
};

const MEETING_DTO: MeetingDto = {
  meeting: {
    version: 1,
    durationMs: 10_000,
    speakers: [{ id: "p1", suggestedName: "Maya", isSelf: false }],
    utterances: [{ startMs: 0, endMs: 2000, speaker: "p1", text: "Hi" }],
    echoDropped: 0,
    voicesSplit: true,
    notesState: { state: "ready" },
  },
  status: { stage: "ready", message: "" },
  noteLines: [],
  running: false,
  notesPath: null,
};

let container: HTMLDivElement;
let root: Root;

const IME_CASES: KeyboardEventInit[] = [
  { isComposing: true },
  { isComposing: false, keyCode: 229 },
];

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  Object.defineProperty(HTMLElement.prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
  Object.defineProperty(HTMLMediaElement.prototype, "play", { configurable: true, value: playSpy });
  vi.stubGlobal("CSS", { escape: (value: string) => value });
  playSpy.mockClear();
  window.location.hash = "#viewer?id=rec-1";

  vi.mocked(invoke).mockImplementation(async (command: string) => {
    if (command === "read_local_recording") return RECORDING;
    if (command === "get_meeting") return null;
    if (command === "list_local_library") return [LIBRARY_ROW];
    if (command === "search_local_library") return [];
    if (command === "get_local_retention_days") return 14;
    if (command === "list_local_recordings") {
      return {
        retention_days: 14,
        recordings: [
          {
            id: "rec-1",
            stage: "ready",
            message: "",
            directory: "/tmp/rec-1",
            arec_path: "/tmp/rec-1/recording.arec",
            recorded_at_ms: 1_700_000_000_000,
            bytes: 4096,
            kept: false,
            expires_at_ms: null,
            title: "Initial Title",
          },
        ],
      };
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
  delete (HTMLElement.prototype as Partial<HTMLElement>).scrollIntoView;
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

async function renderWithIntl(element: React.ReactElement) {
  await act(async () => {
    root.render(
      createElement(IntlProvider, {
        locale: "en",
        timeZone: "UTC",
        messages: { desktop: messages },
        children: element,
      }),
    );
  });
}

async function setInputValue(input: HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function pressKey(target: Element, key: string, options: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...options });
  await act(async () => {
    target.dispatchEvent(event);
  });
  return event;
}

describe("Viewer IME composition guards", () => {
  it("ignores Enter and Escape during IME composition in transcript search", async () => {
    await renderWithIntl(createElement(Viewer));
    const search = container.querySelector<HTMLInputElement>('input[type="search"]')!;
    expect(search).not.toBeNull();
    await setInputValue(search, "hello");

    for (const composition of IME_CASES) {
      const enterEvent = await pressKey(search, "Enter", composition);
      expect(enterEvent.defaultPrevented).toBe(false);
      expect(playSpy).not.toHaveBeenCalled();

      const escapeEvent = await pressKey(search, "Escape", composition);
      expect(escapeEvent.defaultPrevented).toBe(false);
      expect(search.value).toBe("hello");
    }

    const realEnter = await pressKey(search, "Enter");
    expect(realEnter.defaultPrevented).toBe(true);
    expect(playSpy).toHaveBeenCalledTimes(1);

    const realEscape = await pressKey(search, "Escape");
    expect(realEscape.defaultPrevented).toBe(true);
    expect(search.value).toBe("");
  });

  it("ignores Escape during IME composition in Viewer rename input", async () => {
    await renderWithIntl(createElement(Viewer));
    const renameButton = container.querySelector<HTMLButtonElement>(`button[aria-label="${messages.viewer.rename}"]`)!;
    await act(async () => renameButton.click());

    const input = container.querySelector<HTMLInputElement>(`input[aria-label="${messages.viewer.renameLabel}"]`)!;
    expect(input).not.toBeNull();
    await setInputValue(input, "日本語タイトル");

    for (const composition of IME_CASES) {
      const event = await pressKey(input, "Escape", composition);
      expect(event.defaultPrevented).toBe(false);
      expect(container.querySelector(`input[aria-label="${messages.viewer.renameLabel}"]`)).not.toBeNull();
      expect(input.value).toBe("日本語タイトル");
    }

    const realEscape = await pressKey(input, "Escape");
    expect(realEscape.defaultPrevented).toBe(true);
    expect(container.querySelector(`input[aria-label="${messages.viewer.renameLabel}"]`)).toBeNull();
  });
});

describe("Library IME composition and Escape target guards", () => {
  it("keeps search query when Escape is pressed during IME composition or inside another input", async () => {
    window.location.hash = "#library?id=rec-1";
    await renderWithIntl(createElement(Library));

    const search = container.querySelector<HTMLInputElement>('input[type="search"]')!;
    expect(search).not.toBeNull();
    await setInputValue(search, "Initial");

    // IME Escape inside the library search box should not clear the query.
    for (const composition of IME_CASES) {
      await pressKey(search, "Escape", composition);
      expect(search.value).toBe("Initial");
    }

    // Opening RecordingTitle rename and pressing IME Escape must neither cancel
    // the rename nor bubble to Library's window handler to clear the search query.
    const renameButton = container.querySelector<HTMLButtonElement>(`button[aria-label="${messages.local.rename}"]`)!;
    await act(async () => renameButton.click());
    const renameInput = container.querySelector<HTMLInputElement>(`input[aria-label="${messages.local.renameLabel}"]`)!;
    expect(renameInput).not.toBeNull();
    await setInputValue(renameInput, "日本語");

    for (const composition of IME_CASES) {
      await pressKey(renameInput, "Escape", composition);
      expect(container.querySelector(`input[aria-label="${messages.local.renameLabel}"]`)).not.toBeNull();
      expect(renameInput.value).toBe("日本語");
      expect(search.value).toBe("Initial");
    }

    // Real Escape inside the search box still clears the query.
    await pressKey(search, "Escape");
    expect(search.value).toBe("");
  });
});

describe("LocalModePanel and MeetingPanel rename IME guards", () => {
  it("ignores Escape during IME composition in LocalModePanel rename input", async () => {
    await renderWithIntl(createElement(LocalModePanel, { signedIn: false, listAll: true }));
    const renameButton = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === messages.local.rename,
    )!;
    await act(async () => renameButton.click());

    const input = container.querySelector<HTMLInputElement>(`input[aria-label="${messages.local.renameLabel}"]`)!;
    expect(input).not.toBeNull();
    await setInputValue(input, "新しい名前");

    for (const composition of IME_CASES) {
      const event = await pressKey(input, "Escape", composition);
      expect(event.defaultPrevented).toBe(false);
      expect(container.querySelector(`input[aria-label="${messages.local.renameLabel}"]`)).not.toBeNull();
      expect(input.value).toBe("新しい名前");
    }

    const realEscape = await pressKey(input, "Escape");
    expect(realEscape.defaultPrevented).toBe(true);
    expect(container.querySelector(`input[aria-label="${messages.local.renameLabel}"]`)).toBeNull();
  });

  it("ignores Escape during IME composition in MeetingPanel speaker rename input", async () => {
    await renderWithIntl(
      createElement(MeetingPanel, {
        id: "rec-1",
        dto: MEETING_DTO,
        position: 0,
        seek: vi.fn(),
        onChange: vi.fn(),
      }),
    );

    const speakerButton = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Maya"),
    )!;
    await act(async () => speakerButton.click());

    const label = messages.viewer.meeting.nameLabel.replace("{speaker}", messages.viewer.meeting.person.replace("{n}", "1"));
    const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`)!;
    expect(input).not.toBeNull();
    await setInputValue(input, "田中");

    for (const composition of IME_CASES) {
      await pressKey(input, "Escape", composition);
      expect(container.querySelector(`input[aria-label="${label}"]`)).not.toBeNull();
      expect(input.value).toBe("田中");
    }

    await pressKey(input, "Escape");
    expect(container.querySelector(`input[aria-label="${label}"]`)).toBeNull();
  });
});
