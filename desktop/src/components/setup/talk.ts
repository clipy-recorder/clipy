import { useCallback, useEffect, useState } from "react";
import {
  getTalkSettings,
  onTalkPractice,
  setTalkPractice,
  type TalkLesson,
  type TalkPracticeDto,
  type TalkSettingsDto,
} from "../../lib/bridge";

/** The Show and Talk keys' settings, or null until they are read. Read again
 *  on focus: back from System Settings, or from Clipy's own. */
export function useTalk(): [TalkSettingsDto | null, () => void] {
  const [talk, setTalk] = useState<TalkSettingsDto | null>(null);
  const read = useCallback(() => {
    getTalkSettings().then(setTalk).catch(() => {});
  }, []);
  useEffect(() => {
    read();
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, [read]);
  return [talk, read];
}

/**
 * The practice take of the step on screen: null until the key is first held.
 * While the step is up, a take with `lesson`'s key ends here instead of being
 * pasted (`talk_practice.rs`).
 */
export function useTalkPractice(lesson: TalkLesson): TalkPracticeDto | null {
  const [practice, setPractice] = useState<TalkPracticeDto | null>(null);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    // The step before may have been skipped with its take still transcribing.
    onTalkPractice((next) => active && next.lesson === lesson && setPractice(next))
      .then((off) => (active ? (unlisten = off) : off()))
      .catch(() => {});
    setTalkPractice(lesson).catch(() => {});
    return () => {
      active = false;
      unlisten?.();
      setTalkPractice(null).catch(() => {});
    };
  }, [lesson]);
  return practice;
}

/** Whether every one of `codes` is down in this window, so the drawn key
 *  answers the moment it is touched, before a take starts. */
export function useHeld(codes: string[]): boolean {
  const [down, setDown] = useState<readonly string[]>([]);
  useEffect(() => {
    const press = (event: KeyboardEvent) =>
      setDown((now) => (now.includes(event.code) ? now : [...now, event.code]));
    const release = (event: KeyboardEvent) => setDown((now) => now.filter((code) => code !== event.code));
    const clear = () => setDown([]);
    window.addEventListener("keydown", press);
    window.addEventListener("keyup", release);
    window.addEventListener("blur", clear);
    return () => {
      window.removeEventListener("keydown", press);
      window.removeEventListener("keyup", release);
      window.removeEventListener("blur", clear);
    };
  }, []);
  return codes.length > 0 && codes.every((code) => down.includes(code));
}

