# Windows desktop testing report — Issue #86

- **Date:** 2026-11-30
- **Scope:** Clipy Local desktop app on Windows x64
- **Desktop package version:** 1.1.85
- **Tested source revision:** unavailable; the supplied source snapshot had no Git metadata.
- **Contribution type:** exploratory testing documentation; no application code changes.

## Summary

Frozen dependency installs, lockfile checks, root and desktop typechecks/builds, and a Windows release executable build completed. The Tauri dev app launched and rendered its main UI. The full installer build stopped at NSIS packaging because the environment could not resolve GitHub's NSIS download host. A safe capture target could not be isolated, so recording, playback, export, transcription, and persistence workflows remain untested. No new reproducible desktop application bug was confirmed.

## Environment and prerequisites

The repository's [desktop build guide](../desktop/README.md) requires Rust 1.88+, Node.js 20.19+, pnpm, Visual Studio Build Tools 2022 with the Desktop development with C++ workload, a Windows 10/11 SDK, LLVM 18, and FFmpeg 7 shared libraries. The Windows environment had:

| Component | Observed version/state | Status |
|---|---|---|
| Windows | Windows 11-family, x64, build 10.0.26300.0 | PASS |
| Node.js / npm | Node 24.14.0 / npm 11.15.0 | PASS |
| pnpm | Root 10.18.0; desktop 10.34.5 | PASS |
| Rust / Cargo | rustc and Cargo 1.100.1, stable MSVC toolchain | PASS |
| Visual Studio C++ / Windows SDK | Build Tools 2022, MSVC 19.44, SDK 10.0.26100 | PASS |
| LLVM / FFmpeg | LLVM 18.1.8; FFmpeg 7.1.1 shared build | PASS |
| WebView2 | Tauri window loaded the local UI; runtime version not recorded | PASS |
| NSIS 3.11 | Not available locally; Tauri's download attempt could not resolve GitHub | BLOCKED |

The npm registry was reachable during recovery (`npm ping` returned `PONG`); no npm or pnpm registry setting was changed. The separate NSIS download failed with Windows DNS error 11001 (“No such host is known”). This is an environment/network limitation, not an application failure.

## Installation, builds, and automated tests

| Check | Result | Notes |
|---|---|---|
| Root `pnpm install --frozen-lockfile` | PASS | 52 packages installed. |
| Desktop `pnpm install --frozen-lockfile` | PASS | 168 packages installed with the desktop-pinned pnpm 10.34.5. |
| Lockfile integrity | PASS | Root pnpm, desktop pnpm, and desktop Cargo lockfile hashes matched the supplied source snapshot. |
| Root typecheck and build | PASS | All four package workspaces typechecked and built. |
| Desktop typecheck and frontend build | PASS | `tsc --noEmit` passed; Vite built 158 modules with non-fatal chunk/import warnings. |
| Desktop documented Node tests | PASS | 15 passed, 2 skipped. |
| Full root `pnpm test` under temporary Node 22.17.1 | PASS | Reported in the prior environment-recovery session; not rerun during this desktop follow-up. |
| Root `pnpm test` under Node 24.14.0 | FAIL | Stopped at two Windows path-override failures in `packages/capture/test/proc.test.ts`. The test-only path issue is discussed in [Issue #229](https://github.com/clipy-recorder/clipy/issues/229#issuecomment-7256907402); it is not evidence of a desktop recording failure. |
| Transcription provider tests under Node 24.14.0 | FAIL | Four synthetic HTTP 401 cases fail; 205 passed and 36 skipped. This behavior is already tracked by [Issue #382](https://github.com/clipy-recorder/clipy/issues/382) and open [PR #383](https://github.com/clipy-recorder/clipy/pull/383) / [PR #386](https://github.com/clipy-recorder/clipy/pull/386). |
| Transcription provider tests under Node 22.17.1 | PASS | 209 passed, 36 skipped; local synthetic server only, no real provider or credential. |
| Lint | NOT TESTED | No lint command is documented in the repository guidance. |
| Windows release executable | PASS | Optimized native release compilation produced the desktop executable. |
| Full `pnpm tauri:build` installer | BLOCKED | Executable compilation passed; bundling stopped when Tauri could not download NSIS. No installer was produced. |

The provider failure is a package/runtime behavior, not a newly discovered desktop-app bug. The capture failures concern Windows fixture path separators; a comment on Issue #229 reports the same failures and a test-only workaround. No duplicate issue was opened.

## Desktop UI smoke test

| Test case | Status | Result |
|---|---|---|
| First Tauri dev launch and main UI render | PASS | The app window loaded the local UI; the Vite endpoint returned HTTP 200. |
| Main controls and source-mode menu | PASS | Main capture controls rendered. The source menu listed Full screen, Specific window, Custom size, and Camera only. |
| Window picker open/cancel | PASS | The picker opened and Escape returned to the main panel. No source was selected. |
| Safe target selection and screen capture | BLOCKED | The picker exposed the active desktop rather than a guaranteed isolated QA surface. It was cancelled without recording. |
| Start/pause/resume/stop recording | BLOCKED | No test take was created. |
| Microphone, system audio, camera, and A/V synchronization | BLOCKED | UI toggle states were visible, but no media capture was exercised. |
| Local playback, export, and transcription workflow | BLOCKED | No recording was created; no external provider credentials were used. |
| Settings persistence and controlled quit/restart | NOT TESTED | No setting was changed and no deliberate restart cycle was completed. |
| Permission denial/recovery, device reconnect, storage pressure | NOT TESTED | These scenarios were not exercised. |

One dev-process exit followed a Windows Graphics Capture `ItemConvertFailed` message and `STATUS_INVALID_HANDLE`. It occurred once, was not reproduced, and has no confirmed application cause; it is recorded as an inconclusive test anomaly, not a confirmed bug.

## Evidence and reproducibility limits

- No screenshot or recording was retained. The transparent picker view included unrelated desktop content, so it was cancelled to avoid capturing it.
- Build and test outcomes above summarize the session logs. Raw logs are not included because they contain machine-specific paths; no credentials or private pages were used.
- The source snapshot lacked Git metadata, so the tested application source commit cannot be identified.
- The app was launched and its UI was exercised, but no recording or playback claim is made.

## Contribution context and next steps

[Issue #86](https://github.com/clipy-recorder/clipy/issues/86) invites general testing impressions and asks that each app bug be filed separately. The repository's [contribution guide](../CONTRIBUTING.md) welcomes documentation changes. Since no new reproducible application bug was found, this report does not recommend a new bug issue.

For additional verification, retry installer packaging once the GitHub NSIS asset is reachable. Then use a clean test profile and a safe synthetic window to follow the desktop README's 30-second smoke test: record, wait for processing, open the local take, and verify video and spoken audio. Exercise pause/resume/stop, playback/export, local transcription, settings persistence, and a controlled restart before reporting those workflows as tested.

