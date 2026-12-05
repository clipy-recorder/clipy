/**
 * Pins the webview platform the tests see by default.
 *
 * Vitest runs in Node, whose `navigator.platform` follows the CI machine
 * ("Linux x86_64", "MacIntel", "Win32"), and `src/lib/platform.ts` reads it
 * at module load: a test leaning on the default platform could pass on one
 * OS and fail on another. Every test file starts as an unknown webview
 * ("other": neutral words, Ctrl shortcuts) whatever machine runs it. Tests
 * that need a platform stub `navigator` themselves (`vi.stubGlobal`), and
 * `vi.unstubAllGlobals()` brings them back to this pinned one, not Node's.
 */
const nodeNavigator = globalThis.navigator;
const neutralNavigator = Object.create(nodeNavigator ?? null, {
  userAgent: { value: "Node.js", enumerable: true },
  platform: { value: "", enumerable: true },
});
Object.defineProperty(globalThis, "navigator", {
  value: neutralNavigator,
  configurable: true,
  writable: true,
});
