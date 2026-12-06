import type { HostPlatform } from "./platform";

export type StepId =
  | "welcome"
  | "signin"
  | "screen"
  | "accessibility"
  | "media"
  | "session"
  | "transcription"
  | "dictation"
  | "find"
  | "done";

/**
 * Which setup steps a platform shows, in order. Pure, so the tests can check
 * every platform from one place.
 *
 * The local edition has no account, so no sign-in step. Dictation is the
 * cloud edition only, where Talk and the dictionary are; on Windows it also
 * offers the recommended model's Download, to start it before the automatic
 * download that follows setup. The Transcription step is the cloud edition
 * on macOS only. It comes after the permission steps on purpose: granting
 * Screen Recording can make macOS ask for a quit and reopen, which would
 * stop a download started earlier.
 *
 * Linux has no permissions to grant (no TCC: any X11 app can read the
 * screen, and the mic and camera are plain ALSA/PipeWire and V4L2 devices),
 * so it skips Screen Recording, Accessibility and Camera and mic. Its one
 * step of its own, "session", explains X11 against Wayland: on Wayland the
 * desktop shows its own "share your screen" dialog when a take starts. Talk
 * is opt in on Linux (Settings), so there is no Dictation step either.
 *
 * A webview we do not ship on gets the Windows steps: nothing there asks for
 * macOS grants it could never give.
 */
export function onboardingSteps(platform: HostPlatform, localEdition: boolean): StepId[] {
  const signIn: StepId[] = localEdition ? [] : ["signin"];
  switch (platform) {
    case "macos":
      return localEdition
        ? ["welcome", "screen", "accessibility", "media", "find", "done"]
        : ["welcome", "signin", "screen", "accessibility", "media", "transcription", "dictation", "find", "done"];
    case "linux":
      return ["welcome", ...signIn, "session", "find", "done"];
    default:
      return localEdition
        ? ["welcome", "media", "find", "done"]
        : ["welcome", "signin", "media", "dictation", "find", "done"];
  }
}
