import { describe, expect, it } from "vitest";
import {
  betterVolume,
  formatSpace,
  hasRoom,
  isChosen,
  recommendedVolume,
  targetOf,
} from "../src/components/RecordingsLocation";
import type { RecordingsLocationDto, RecordingsVolumeDto } from "../src/lib/bridge";

const GB = 1024 ** 3;

const c: RecordingsVolumeDto = {
  name: "Windows (C:)",
  mount: "C:\\",
  folder: null,
  freeBytes: 3.7 * GB,
  totalBytes: 237 * GB,
  current: true,
  holdsDefault: true,
};
const d: RecordingsVolumeDto = {
  name: "Data (D:)",
  mount: "D:\\",
  folder: "D:\\Clipy",
  freeBytes: 412 * GB,
  totalBytes: 931 * GB,
  current: false,
  holdsDefault: false,
};
const e: RecordingsVolumeDto = { ...d, name: "Backup (E:)", mount: "E:\\", folder: "E:\\Clipy", freeBytes: 60 * GB };

function location(over: Partial<RecordingsLocationDto> = {}): RecordingsLocationDto {
  return {
    path: "C:\\Users\\user\\AppData\\Roaming\\online.clipy.desktop",
    isDefault: true,
    freeBytes: 3.7 * GB,
    needsBytes: 5 * GB,
    volumes: [c, d, e],
    ...over,
  };
}

describe("where recordings are saved", () => {
  it("prints space the way a drive list does", () => {
    expect(formatSpace(3.7 * GB)).toBe("3.7 GB");
    expect(formatSpace(412 * GB)).toBe("412 GB");
    expect(formatSpace(1.6 * 1024 * GB)).toBe("1.6 TB");
    expect(formatSpace(512 * 1024 ** 2)).toBe("512 MB");
    // Values just below a unit boundary promote instead of showing "1024 MB", "100.0 GB", or "1024 GB".
    expect(formatSpace(GB - 1)).toBe("1.0 GB");
    expect(formatSpace(100 * GB - 1)).toBe("100 GB");
    expect(formatSpace(1024 * GB - 1)).toBe("1.0 TB");
  });

  it("picking the drive that holds Clipy's folder goes back to the default", () => {
    expect(targetOf(c)).toBeNull();
    expect(targetOf(d)).toBe("D:\\Clipy");
  });

  it("knows which drive is in use, by folder not by drive", () => {
    expect(isChosen(location(), c)).toBe(true);
    expect(isChosen(location(), d)).toBe(false);
    const onD = location({ path: "D:\\Clipy\\", isDefault: false, volumes: [{ ...c, current: false }, { ...d, current: true }, e] });
    expect(isChosen(onD, d)).toBe(true);
    expect(isChosen(onD, c)).toBe(false);
    // Another folder on D: is not the drive's own Clipy folder.
    const elsewhere = location({ path: "D:\\Videos", isDefault: false });
    expect(isChosen(elsewhere, d)).toBe(false);
  });

  it("recommends the roomiest drive and offers it when the current one is full", () => {
    const here = location();
    expect(hasRoom(here, c)).toBe(false);
    expect(recommendedVolume(here)).toBe(d);
    expect(betterVolume(here)).toBe(d);
  });

  it("offers nothing when no other drive has room", () => {
    const tight = location({ volumes: [c, { ...d, freeBytes: 2 * GB }] });
    expect(betterVolume(tight)).toBeNull();
    expect(recommendedVolume(tight)).toBeNull();
  });
});
