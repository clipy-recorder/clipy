import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dayLabel } from "../src/routes/Library";

const t = ((key: string) => key) as Parameters<typeof dayLabel>[0];
const format = { dateTime: () => "calendar date" } as unknown as Parameters<typeof dayLabel>[1];

describe("recording library calendar labels", () => {
  beforeEach(() => {
    vi.stubEnv("TZ", "America/New_York");
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllEnvs();
  });

  it("does not include late Saturday in yesterday after the spring clock change", () => {
    vi.setSystemTime(new Date(2026, 2, 9, 12));
    expect(new Date(2026, 2, 7, 23, 30).getTimezoneOffset()).toBe(300);
    expect(new Date(2026, 2, 9).getTimezoneOffset()).toBe(240);
    expect(dayLabel(t, format, new Date(2026, 2, 7, 23, 30).getTime())).toBe("calendar date");
    expect(dayLabel(t, format, new Date(2026, 2, 8).getTime())).toBe("yesterday");
    expect(dayLabel(t, format, new Date(2026, 2, 9).getTime())).toBe("today");
  });

  it("includes early Sunday in yesterday after the autumn clock change", () => {
    vi.setSystemTime(new Date(2026, 10, 2, 12));
    expect(new Date(2026, 10, 1, 0, 30).getTimezoneOffset()).toBe(240);
    expect(new Date(2026, 10, 2).getTimezoneOffset()).toBe(300);
    expect(dayLabel(t, format, new Date(2026, 10, 1, 0, 30).getTime())).toBe("yesterday");
  });
});
