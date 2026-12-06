/**
 * Host-platform detection for the webview.
 *
 * Deliberately reads `navigator.userAgent` rather than pulling in
 * `@tauri-apps/plugin-os`: this has to resolve *synchronously* at module load
 * so `applyPlatformAttribute()` can stamp the root element before first paint.
 * An async round-trip to Rust would let one frame render with the wrong
 * platform styling, which is exactly the flash we are trying to avoid.
 *
 * The UA strings are stable for the three webviews we ship on: WebView2
 * (Edge/Chromium) always carries "Windows NT", WKWebView always carries
 * "Macintosh", and WebKitGTK carries "X11; Linux" (its `navigator.platform`
 * starts with "Linux" too, which we check as well in case a distribution
 * patches the UA). Anything else is `"other"`: a webview we do not ship on,
 * such as a browser pointed at the Vite dev server. It gets neutral words
 * ("this computer") and Ctrl shortcuts, never Mac-only copy.
 */

export type HostPlatform = "windows" | "macos" | "linux" | "other";

/** How shortcut keycaps are drawn: Mac symbols, or words for the PC keys. */
export type KeyStyle = "mac" | "windows" | "linux";

/** Pure, so tests can feed it the user agents of every webview. */
export function detectHostPlatform(userAgent: string, navigatorPlatform = ""): HostPlatform {
  if (userAgent.includes("Windows NT")) return "windows";
  // Android also says "Linux", but it is not a desktop Clipy ships on.
  if (userAgent.includes("Android")) return "other";
  if (/\b(X11|Linux)\b/.test(userAgent) || navigatorPlatform.startsWith("Linux")) return "linux";
  if (userAgent.includes("Macintosh") || userAgent.includes("Mac OS X")) return "macos";
  return "other";
}

/** What the copy and the shortcuts need to know about a platform. */
export interface PlatformTraits {
  /** Fills `{device}` in the copy: "on this Mac", "on this PC", "on this computer". */
  deviceName: "Mac" | "PC" | "computer";
  /** The system's name, for "Clipy uses the {os} …" sentences. */
  osName: "macOS" | "Windows" | "Linux" | "your system";
  /** How shortcut keycaps are labelled. */
  keyStyle: KeyStyle;
  /** The modifier app shortcuts use: ⌘ on the Mac, Ctrl everywhere else. */
  primaryModifier: "Meta" | "Ctrl";
  /** Which "Show in …" words a reveal button uses. */
  fileManager: "finder" | "explorer" | "folder";
}

export function platformTraits(platform: HostPlatform): PlatformTraits {
  switch (platform) {
    case "macos":
      return { deviceName: "Mac", osName: "macOS", keyStyle: "mac", primaryModifier: "Meta", fileManager: "finder" };
    case "windows":
      return { deviceName: "PC", osName: "Windows", keyStyle: "windows", primaryModifier: "Ctrl", fileManager: "explorer" };
    case "linux":
      // "computer", not "PC": Linux users rarely call their machine a PC, and
      // the copy reads "on this computer".
      return { deviceName: "computer", osName: "Linux", keyStyle: "linux", primaryModifier: "Ctrl", fileManager: "folder" };
    default:
      return { deviceName: "computer", osName: "your system", keyStyle: "linux", primaryModifier: "Ctrl", fileManager: "folder" };
  }
}

function detect(): HostPlatform {
  if (typeof navigator === "undefined") return "other";
  return detectHostPlatform(navigator.userAgent, navigator.platform ?? "");
}

export const hostPlatform: HostPlatform = detect();
export const isWindows = hostPlatform === "windows";
export const isMacOS = hostPlatform === "macos";
export const isLinux = hostPlatform === "linux";
const traits = platformTraits(hostPlatform);
/**
 * Fills `{device}` in the copy. "Mac" and "PC" are product names and stay as
 * they are in every language; "computer" is a word, so the language provider
 * replaces it with the catalog's `app.computer` for the current language
 * (`setComputerWord`). A live binding: every caller formats it with `t()`, so
 * a language change re-renders them and they read the new word.
 */
export let deviceName: string = traits.deviceName;

/** Called by the language provider with `app.computer` in the current language. */
export function setComputerWord(word: string | undefined): void {
  if (traits.deviceName !== "computer") return;
  deviceName = word?.trim() ? word : traits.deviceName;
}
export const osName = traits.osName;
export const keyStyle: KeyStyle = traits.keyStyle;
/** True where app shortcuts use Ctrl (everywhere but the Mac, where they use ⌘). */
export const usesCtrlShortcuts = traits.primaryModifier === "Ctrl";
export const fileManager = traits.fileManager;
/**
 * Apple Speech is the Mac's built-in transcription engine. Everywhere else
 * (Windows, Linux) transcripts come from a downloaded model or a provider, so
 * the transcription settings follow the Windows layout there.
 */
export const hasAppleSpeech = isMacOS;

/**
 * Pick the Mac, Windows or Linux variant of something (a message key, a
 * label). A webview we do not ship on gets the Linux one: neutral words and
 * Ctrl shortcuts.
 */
export function byPlatform<T>(choices: { mac: T; windows: T; linux: T }, platform: HostPlatform = hostPlatform): T {
  if (platform === "macos") return choices.mac;
  if (platform === "windows") return choices.windows;
  return choices.linux;
}

/**
 * Stamp `data-os` on `<html>` so CSS can scope platform-specific rules.
 *
 * Used by rules that must NOT reach macOS — e.g. the explicit `<option>`
 * colours WebView2 needs, which would otherwise override WKWebView's native
 * popup rendering. Call once, as early as possible.
 */
export function applyPlatformAttribute(): void {
  if (typeof document === "undefined") return;
  document.documentElement.dataset.os = hostPlatform;
}
