import { describe, expect, it } from "vitest";
import { describeStartError, isLocalStorageError } from "../src/lib/bridge";

describe("start recording storage errors", () => {
  it("parses structured local storage refusal details", () => {
    for (const [code, storageIsCustom] of [
      ["local_storage_missing", true],
      ["local_storage_not_writable", true],
      ["local_storage_low_space", false],
      ["local_storage_invalid", true],
      ["local_storage_config_corrupt", true],
      ["local_storage_too_broad", true],
    ] as const) {
      const failure = describeStartError({
        message: "Recordings folder unavailable",
        code,
        level: null,
        quota: null,
        storageIsCustom,
      });
      expect(failure).toEqual({
        message: "Recordings folder unavailable",
        code,
        level: null,
        quota: null,
        storageIsCustom,
      });
      expect(isLocalStorageError(failure)).toBe(true);
    }
  });

  it("does not treat non-storage start failures as storage errors", () => {
    const pro = describeStartError({
      message: "Pro required",
      code: "pro_required",
      level: "hard",
      quota: null,
    });
    expect(pro.storageIsCustom).toBeNull();
    expect(isLocalStorageError(pro)).toBe(false);

    const generic = describeStartError(new Error("Capture failed"));
    expect(generic).toEqual({
      message: "Capture failed",
      code: null,
      level: null,
      quota: null,
      storageIsCustom: null,
    });
    expect(isLocalStorageError(generic)).toBe(false);
  });
});
