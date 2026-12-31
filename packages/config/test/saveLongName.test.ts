import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { saveConfig } from "../src/index.js";

// ext4, APFS and NTFS cap one name at 255 bytes. A name of 239 bytes is valid
// on its own, but the temporary file used for the atomic replace added a dot,
// 12 hex characters and ".tmp" to it, which is 256 bytes.
describe("saveConfig with a long file name", () => {
  let dir: string;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "clipy-config-long-"));
  });
  afterEach(() => rmSync(dir, { recursive: true, force: true }));

  it("saves a name that leaves no room for a longer temporary name", () => {
    const name = `${"c".repeat(239 - ".json".length)}.json`;
    const file = join(dir, name);

    saveConfig({ transcription: { kind: "none" } }, { CLIPY_LOCAL_CONFIG: file });

    expect(JSON.parse(readFileSync(file, "utf8")).transcription).toEqual({ kind: "none" });
    expect(readdirSync(dir)).toEqual([name]);
  });
});
