import { describe, expect, it } from "vitest";
import { LOCAL_TITLE_MAX_CHARS, limitLocalTitle } from "../src/lib/localTitle";

describe("limitLocalTitle", () => {
  it("leaves a title within the limit as typed", () => {
    expect(limitLocalTitle("  Checkout bug  ")).toBe("  Checkout bug  ");
    const exact = "a".repeat(LOCAL_TITLE_MAX_CHARS);
    expect(limitLocalTitle(exact)).toBe(exact);
  });

  it("cuts a longer title at the limit, counting characters not UTF-16 units", () => {
    const long = "😀".repeat(LOCAL_TITLE_MAX_CHARS + 5);
    const limited = limitLocalTitle(long);
    expect(Array.from(limited)).toHaveLength(LOCAL_TITLE_MAX_CHARS);
    expect(limited).toBe("😀".repeat(LOCAL_TITLE_MAX_CHARS));
  });
});
