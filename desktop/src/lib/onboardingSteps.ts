import type { HostPlatform } from "./platform";

export type StepId =
  | "welcome"
  | "signin"
  | "permissions"
  | "media"
  | "session"
  | "recordings"
  | "transcription"
  | "show"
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
 * stop a download started earlier. "permissions" is the Mac's two grants,
 * Screen Recording and Accessibility, on one page.
 *
 * Linux has no permissions to grant (no TCC: any X11 app can read the
 * screen, and the mic and camera are plain ALSA/PipeWire and V4L2 devices),
 * so it skips Permissions and Camera and mic. Its one
 * step of its own, "session", explains X11 against Wayland: on Wayland the
 * desktop shows its own "share your screen" dialog when a take starts. Talk
 * is opt in on Linux, so there is no Dictation step.
 *
 * "show" introduces the Show key (hold it, talk, point: the AI agent gets the
 * words and the screen). The official app leads with it, so it comes before
 * Dictation, and Linux gets it too, with a button that turns the key on.
 *
 * Every platform and edition gets "recordings" after the device steps:
 * which drive recordings are saved to (a full system drive used to stop
 * every take with no way out). With one drive it still shows, with
 * "Choose another folder".
 *
 * A webview we do not ship on gets the Windows steps: nothing there asks for
 * macOS grants it could never give.
 */
export function onboardingSteps(platform: HostPlatform, localEdition: boolean): StepId[] {
  switch (platform) {
    case "macos":
      return localEdition
        ? ["welcome", "permissions", "media", "recordings", "find", "done"]
        : ["welcome", "signin", "permissions", "media", "recordings", "transcription", "show", "dictation", "find", "done"];
    case "linux":
      return localEdition
        ? ["welcome", "session", "recordings", "find", "done"]
        : ["welcome", "signin", "session", "recordings", "show", "find", "done"];
    default:
      return localEdition
        ? ["welcome", "media", "recordings", "find", "done"]
        : ["welcome", "signin", "media", "recordings", "show", "dictation", "find", "done"];
  }
}
