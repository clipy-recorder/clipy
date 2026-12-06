import assert from "node:assert/strict";
import { test } from "node:test";
import { countGraphemes } from "../src/lib/graphemeCount.ts";
import { formatBytes as formatLocalizedBytes } from "../src/vendor/i18n/format.ts";
import {
  formatClipboardImageBytes,
  formatLocalRecordingBytes,
  formatRecordingBytes,
} from "../src/lib/byteSize.ts";

test("clipboard counts visible grapheme clusters", () => {
  for (const text of ["👍🏽", "👨‍👩‍👧", "कि"]) {
    assert.equal(countGraphemes(text), 1, text);
  }
  assert.equal(countGraphemes("café"), 4);
  assert.equal(countGraphemes("नमस्ते"), 3);
  assert.equal(countGraphemes("hello"), 5);
});

test("recorder sizes change units when the displayed number rolls over", () => {
  assert.equal(formatRecordingBytes(null), "0 B");
  assert.equal(formatRecordingBytes(1_048_575), "1.0 MB");
  assert.equal(formatRecordingBytes(1_048_000), "1023.4 KB");
  assert.equal(formatRecordingBytes(1024 ** 3 - 1), "1.0 GB");
});

test("clipboard image sizes change units when rounded KB or MB rolls over", () => {
  assert.equal(formatClipboardImageBytes(1023), "1023 B");
  assert.equal(formatClipboardImageBytes(1_048_575), "1.0 MB");
  assert.equal(formatClipboardImageBytes(1024 ** 3 - 1), "1.0 GB");
});

test("Local recording sizes use decimal unit boundaries", () => {
  assert.equal(formatLocalRecordingBytes(0), "1 KB");
  assert.equal(formatLocalRecordingBytes(999_600), "1 MB");
  assert.equal(formatLocalRecordingBytes(999_600_000), "1.0 GB");
  assert.equal(formatLocalRecordingBytes(999_400_000), "999 MB");
});

test("localized model sizes change units when rounded values roll over", () => {
  assert.equal(formatLocalizedBytes("en", 1024 ** 2 - 1), "1 MB");
  assert.equal(formatLocalizedBytes("en", 1024 ** 3 - 1), "1 GB");
  assert.equal(formatLocalizedBytes("en", 1024 ** 4 - 1), "1 TB");
});
