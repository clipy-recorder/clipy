// Labels for saved hotkeys (src/lib/hotkey.ts), on macOS and on Windows.
// Run: node --test scripts/hotkey.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const entry = fileURLToPath(new URL("../src/lib/hotkey.ts", import.meta.url));

/** Load hotkey.ts as the webview on `userAgent` would see it. */
async function load(userAgent) {
  const { outputFiles } = await build({ entryPoints: [entry], bundle: true, format: "esm", write: false, logLevel: "silent" });
  const saved = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", { value: { userAgent }, configurable: true });
  try {
    const source = `${outputFiles[0].text}\n// ${userAgent}`;
    return await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);
  } finally {
    if (saved) Object.defineProperty(globalThis, "navigator", saved);
    else delete globalThis.navigator;
  }
}

const mac = await load("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0) AppleWebKit/605.1.15");
const windows = await load("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Edg/131.0");

test("letters, digits and function keys keep their short labels", () => {
  assert.equal(mac.formatHotkey("Meta+Shift+Digit2"), "⌘⇧2");
  assert.deepEqual(mac.hotkeyKeycaps("Meta+Alt+KeyR"), ["⌘", "⌥", "R"]);
  assert.equal(windows.formatHotkey("Control+Shift+KeyV"), "Ctrl+Shift+V");
  assert.equal(windows.formatHotkey("Ctrl+F5"), "Ctrl+F5");
  assert.equal(mac.formatHotkey("Meta+Space"), "⌘Space");
});

test("punctuation keys show the character on the key, not its code name", () => {
  const keys = {
    Minus: "-",
    Equal: "=",
    BracketLeft: "[",
    BracketRight: "]",
    Backslash: "\\",
    Semicolon: ";",
    Quote: "'",
    Backquote: "`",
    Comma: ",",
    Period: ".",
    Slash: "/",
  };
  for (const [code, label] of Object.entries(keys)) {
    assert.equal(mac.formatHotkey(`Meta+Shift+${code}`), `⌘⇧${label}`, code);
    assert.equal(windows.formatHotkey(`Ctrl+Shift+${code}`), `Ctrl+Shift+${label}`, code);
    assert.deepEqual(mac.hotkeyKeycaps(`Meta+${code}`), ["⌘", label], code);
  }
});

test("an empty hotkey has no keycaps", () => {
  assert.deepEqual(mac.hotkeyKeycaps(""), []);
  assert.equal(windows.formatHotkey(""), "");
});
