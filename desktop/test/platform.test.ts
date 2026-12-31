import { afterEach, describe, expect, it, vi } from "vitest";
import { appShortcut, formatHotkey, hotkeyKeycaps } from "../src/lib/hotkey";
import { onboardingSteps } from "../src/lib/onboardingSteps";
import { byPlatform, detectHostPlatform, platformTraits, type HostPlatform } from "../src/lib/platform";
import englishDesktop from "../src/vendor/i18n/messages/en/desktop.json";

// The user agents of the webviews Clipy ships on, and two it does not.
const UA = {
  // WebKitGTK 2.44 (Tauri on Ubuntu 24.04).
  linux: "Mozilla/5.0 (X11; Ubuntu; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15",
  // WebView2.
  windows:
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0",
  // WKWebView.
  macos: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)",
  android: "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
  unknown: "SomeEmbeddedBrowser/1.0",
};

describe("host platform detection", () => {
  it("knows every webview Clipy ships on", () => {
    expect(detectHostPlatform(UA.linux, "Linux x86_64")).toBe("linux");
    expect(detectHostPlatform(UA.windows, "Win32")).toBe("windows");
    expect(detectHostPlatform(UA.macos, "MacIntel")).toBe("macos");
  });

  it("finds Linux by navigator.platform when the UA hides it", () => {
    expect(detectHostPlatform("Mozilla/5.0 AppleWebKit/605.1.15 (KHTML, like Gecko)", "Linux x86_64")).toBe("linux");
    // A bare X11 UA without the platform field is Linux too.
    expect(detectHostPlatform("Mozilla/5.0 (X11; Fedora) AppleWebKit/605.1.15")).toBe("linux");
  });

  it("treats anything else as an unknown webview, never as the Mac", () => {
    expect(detectHostPlatform(UA.android, "Linux armv8l")).toBe("other");
    expect(detectHostPlatform(UA.unknown)).toBe("other");
    expect(detectHostPlatform("")).toBe("other");
  });
});

describe("platform words", () => {
  it("calls the machine a Mac, a PC, or a computer", () => {
    expect(platformTraits("macos").deviceName).toBe("Mac");
    expect(platformTraits("windows").deviceName).toBe("PC");
    expect(platformTraits("linux").deviceName).toBe("computer");
    expect(platformTraits("other").deviceName).toBe("computer");
  });

  it("uses ⌘ only on the Mac and Ctrl everywhere else", () => {
    expect(platformTraits("macos").primaryModifier).toBe("Meta");
    for (const p of ["windows", "linux", "other"] as HostPlatform[]) {
      expect(platformTraits(p).primaryModifier).toBe("Ctrl");
    }
  });

  it("names a reveal button after the file manager there is", () => {
    expect(platformTraits("macos").fileManager).toBe("finder");
    expect(platformTraits("windows").fileManager).toBe("explorer");
    expect(platformTraits("linux").fileManager).toBe("folder");
    expect(platformTraits("other").fileManager).toBe("folder");
  });

  it("picks the Linux variant for Linux and unknown webviews", () => {
    const choices = { mac: "m", windows: "w", linux: "l" };
    expect(byPlatform(choices, "macos")).toBe("m");
    expect(byPlatform(choices, "windows")).toBe("w");
    expect(byPlatform(choices, "linux")).toBe("l");
    expect(byPlatform(choices, "other")).toBe("l");
  });

  it("has the Linux-only copy it refers to, without Mac or PC words", () => {
    const en = englishDesktop as Record<string, any>;
    const linuxStrings = [
      en.local.showInFolder,
      en.library.actions.showInFolder,
      en.viewer.showInFolder,
      en.viewer.notOnDevice,
      en.viewer.onThisDevice,
      en.screenshotEditor.result.showInFolder,
      en.home.localStage.transcribingOnDevice,
      en.settings.launchAtLogin.subtitleLinux,
      en.whatsNew.features.clipboard.blurbLinux,
      en.whatsNew.features.local_ai.blurbLinux,
      en.onboarding.find.bodyLinux,
      ...Object.values(en.onboarding.session).flatMap((v) => (typeof v === "string" ? [v] : Object.values(v as object))),
    ];
    for (const text of linuxStrings) {
      expect(typeof text).toBe("string");
      expect(text).not.toMatch(/\bMac\b|macOS|\bPC\b|Finder|Explorer|System Settings|⌘/);
    }
    // The Windows lines Linux shares name the device instead of saying "PC".
    expect(en.settings.transcription.moreWindows).toContain("{device}");
    expect(en.modelNotice.downloadingBodyWindows).toContain("{device}");
    expect(en.modelNotice.finishedWindows).toContain("{device}");
    expect(en.local.preferences.transcription.windowsSubtitle).toContain("{device}");
  });
});

describe("hotkey labels per platform", () => {
  it("draws the stored modifiers, not the Mac's symbols, on Linux", () => {
    // The defaults Rust stores off the Mac (commands.rs, recorder_actions.rs).
    expect(formatHotkey("Control+Alt+KeyR", "linux")).toBe("Ctrl+Alt+R");
    expect(formatHotkey("Alt+Shift+Digit2", "linux")).toBe("Alt+Shift+2");
    expect(hotkeyKeycaps("Control+Shift+KeyV", "linux")).toEqual(["Ctrl", "Shift", "V"]);
    // The shortcut editor records the Super key as Meta.
    expect(formatHotkey("Meta+Shift+KeyS", "linux")).toBe("Super+Shift+S");
    expect(formatHotkey("Ctrl+Delete", "linux")).toBe("Ctrl+Del");
    expect(formatHotkey("Ctrl+Enter", "linux")).toBe("Ctrl+Enter");
  });

  it("keeps Windows and Mac labels as they were", () => {
    expect(formatHotkey("Control+Alt+KeyR", "windows")).toBe("Ctrl+Alt+R");
    expect(formatHotkey("Meta+KeyR", "windows")).toBe("Win+R");
    expect(formatHotkey("Meta+Alt+KeyR", "mac")).toBe("⌘⌥R");
    expect(formatHotkey("Control+Alt+KeyR", "mac")).toBe("⌃⌥R");
  });

  it("writes app shortcuts on the primary modifier", () => {
    expect(appShortcut("KeyC", { style: "mac" })).toBe("⌘C");
    expect(appShortcut("KeyZ", { shift: true, style: "mac" })).toBe("⇧⌘Z");
    expect(appShortcut("KeyC", { style: "linux" })).toBe("Ctrl+C");
    expect(appShortcut("KeyZ", { shift: true, style: "linux" })).toBe("Ctrl+Shift+Z");
    expect(appShortcut("Enter", { style: "windows" })).toBe("Ctrl+Enter");
  });
});

describe("setup steps per platform", () => {
  const macOnly = ["permissions", "transcription"];

  it("skips the macOS permission steps on Linux and explains the session instead", () => {
    for (const local of [true, false]) {
      const steps = onboardingSteps("linux", local);
      for (const step of [...macOnly, "media", "dictation"]) expect(steps).not.toContain(step);
      expect(steps).toContain("session");
      expect(steps[0]).toBe("welcome");
      expect(steps.slice(-2)).toEqual(["find", "done"]);
    }
    expect(onboardingSteps("linux", true)).not.toContain("signin");
    expect(onboardingSteps("linux", false)).toContain("signin");
  });

  it("keeps the Mac and Windows steps", () => {
    expect(onboardingSteps("macos", true)).toEqual(["welcome", "permissions", "media", "recordings", "find", "done"]);
    expect(onboardingSteps("windows", true)).toEqual(["welcome", "media", "recordings", "find", "done"]);
    expect(onboardingSteps("windows", false)).toEqual(["welcome", "signin", "media", "recordings", "show", "dictation", "find", "done"]);
  });

  it("introduces Show on every platform of the official app, before Dictation", () => {
    for (const platform of ["macos", "windows", "linux"] as const) {
      const steps = onboardingSteps(platform, false);
      expect(steps, platform).toContain("show");
      if (steps.includes("dictation")) expect(steps.indexOf("dictation")).toBe(steps.indexOf("show") + 1);
      expect(onboardingSteps(platform, true)).not.toContain("show");
    }
  });

  it("asks where recordings are saved on every platform, after the device steps", () => {
    for (const platform of ["macos", "windows", "linux", "other"] as const) {
      for (const local of [true, false]) {
        const steps = onboardingSteps(platform, local);
        expect(steps, `${platform} ${local}`).toContain("recordings");
        const devices = steps.indexOf(platform === "linux" ? "session" : "media");
        expect(steps.indexOf("recordings")).toBe(devices + 1);
      }
    }
  });

  it("never asks an unknown webview for macOS grants", () => {
    for (const local of [true, false]) {
      const steps = onboardingSteps("other", local);
      for (const step of [...macOnly, "session"]) expect(steps).not.toContain(step);
    }
  });
});

/** Load the platform-dependent modules as a webview with this UA would. */
async function loadAs(userAgent: string, platform: string) {
  vi.resetModules();
  vi.stubGlobal("navigator", { userAgent, platform });
  const [platformModule, hotkey, whatsNew] = await Promise.all([
    import("../src/lib/platform"),
    import("../src/lib/hotkey"),
    import("../src/lib/whatsNew"),
  ]);
  return { platform: platformModule, hotkey, whatsNew };
}

describe("module defaults in each webview", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.resetModules();
  });

  it("Linux: computer, Ctrl glyphs, its own What's new lines", async () => {
    const { platform, hotkey, whatsNew } = await loadAs(UA.linux, "Linux x86_64");
    expect(platform.hostPlatform).toBe("linux");
    expect(platform.isLinux && !platform.isMacOS && !platform.isWindows).toBe(true);
    expect(platform.deviceName).toBe("computer");
    expect(platform.osName).toBe("Linux");
    expect(platform.usesCtrlShortcuts).toBe(true);
    expect(platform.hasAppleSpeech).toBe(false);
    expect(hotkey.formatHotkey("Control+Alt+KeyR")).toBe("Ctrl+Alt+R");
    expect(hotkey.formatHotkey("Control+Alt+KeyR")).not.toMatch(/[⌘⌃⌥⇧]/);
    expect(whatsNew.currentFeaturePlatform()).toBe("linux");
    const features = whatsNew.featuresFor("linux");
    expect(features.length).toBeGreaterThan(0);
    for (const feature of features) expect(feature.blurb.linux).not.toMatch(/\bMac\b|\bPC\b/);
  });

  it("Windows: PC and Ctrl, as before", async () => {
    const { platform, hotkey, whatsNew } = await loadAs(UA.windows, "Win32");
    expect(platform.hostPlatform).toBe("windows");
    expect(platform.deviceName).toBe("PC");
    expect(platform.osName).toBe("Windows");
    expect(platform.usesCtrlShortcuts).toBe(true);
    expect(hotkey.formatHotkey("Control+Alt+KeyR")).toBe("Ctrl+Alt+R");
    expect(whatsNew.currentFeaturePlatform()).toBe("windows");
  });

  it("macOS: Mac and ⌘, as before", async () => {
    const { platform, hotkey, whatsNew } = await loadAs(UA.macos, "MacIntel");
    expect(platform.hostPlatform).toBe("macos");
    expect(platform.deviceName).toBe("Mac");
    expect(platform.osName).toBe("macOS");
    expect(platform.usesCtrlShortcuts).toBe(false);
    expect(platform.hasAppleSpeech).toBe(true);
    expect(hotkey.formatHotkey("Meta+Alt+KeyR")).toBe("⌘⌥R");
    expect(whatsNew.currentFeaturePlatform()).toBe("macos");
  });

  it("an unknown webview: neutral words, no Mac copy", async () => {
    const { platform, hotkey } = await loadAs(UA.unknown, "");
    expect(platform.hostPlatform).toBe("other");
    expect(platform.isMacOS || platform.isWindows || platform.isLinux).toBe(false);
    expect(platform.deviceName).toBe("computer");
    expect(platform.usesCtrlShortcuts).toBe(true);
    expect(hotkey.formatHotkey("Control+Alt+KeyR")).toBe("Ctrl+Alt+R");
  });

  it("Linux says computer in the current language; Mac and PC stay product names", async () => {
    const linux = (await loadAs(UA.linux, "Linux x86_64")).platform;
    linux.setComputerWord("computadora");
    expect(linux.deviceName).toBe("computadora");
    linux.setComputerWord(undefined);
    expect(linux.deviceName).toBe("computer");
    vi.resetModules();
    const windows = (await loadAs(UA.windows, "Win32")).platform;
    windows.setComputerWord("computadora");
    expect(windows.deviceName).toBe("PC");
  });
});

describe("permissions on Linux", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.resetModules();
    vi.doUnmock("@tauri-apps/api/core");
  });

  async function bridgeAs(userAgent: string, platform: string) {
    vi.resetModules();
    vi.stubGlobal("navigator", { userAgent, platform });
    vi.doMock("@tauri-apps/api/core", () => ({
      invoke: vi.fn((command: string) => Promise.reject(new Error(`${command} is not supported on Linux yet.`))),
    }));
    return import("../src/lib/bridge");
  }

  it("never holds the recorder behind setup when Rust cannot read permissions", async () => {
    const bridge = await bridgeAs(UA.linux, "Linux x86_64");
    await expect(bridge.checkDesktopPermissions()).resolves.toEqual({
      screenRecording: "notNeeded",
      accessibility: "notNeeded",
      microphone: "notNeeded",
      camera: "notNeeded",
      ready: true,
    });
    await expect(bridge.getDesktopSession()).resolves.toBe("unknown");
  });

  it("still reports the failure on the Mac", async () => {
    const bridge = await bridgeAs(UA.macos, "MacIntel");
    await expect(bridge.checkDesktopPermissions()).rejects.toThrow();
  });
});

describe("no-camera copy", () => {
  const locales = import.meta.glob<{ home: { camera: Record<string, string> } }>(
    "../src/vendor/i18n/messages/*/desktop.json",
    { eager: true, import: "default" },
  );

  it("tells PC and Linux users to connect a camera, not to open a MacBook lid", () => {
    expect(Object.keys(locales).length).toBeGreaterThan(1);
    for (const [file, messages] of Object.entries(locales)) {
      const text = messages.home.camera.noCameraOnDevice;
      expect(text, file).toBeTypeOf("string");
      expect(text, file).not.toMatch(/MacBook/);
    }
    // One sentence for every computer, so translations need no device word.
    expect(englishDesktop.home.camera.noCameraOnDevice).not.toMatch(/\{device\}|\bMac\b|\bPC\b/);
  });
});

describe("the computer word", () => {
  const locales = import.meta.glob<{ app: { computer?: string } }>(
    "../src/vendor/i18n/messages/*/desktop.json",
    { eager: true, import: "default" },
  );

  it("is in every language's catalog, translated outside English", () => {
    expect(Object.keys(locales).length).toBeGreaterThan(1);
    for (const [file, messages] of Object.entries(locales)) {
      const word = messages.app.computer;
      expect(word, file).toBeTypeOf("string");
      if (!file.includes("/en/")) expect(word, file).not.toBe("computer");
    }
  });
});
