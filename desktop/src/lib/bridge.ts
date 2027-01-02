import type { CameraKey, EditChange, EditMusic, EditSpan } from "./localEdit";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { LOCAL_EDITION } from "./edition";
import type { ReportFactsDto } from "./problemReport";
import { isLinux } from "./platform";

/**
 * Typed wrappers around Rust-side `#[tauri::command]` handlers.
 * Keep 1:1 with src-tauri/src/commands.rs and src-tauri/src/types.rs.
 */

/** What a wrapper for an official-app command answers in the local edition,
 *  whose binary does not register those commands (no Clipy account, upload,
 *  updater or Studio). Callers already treat a rejection as "unavailable". */
function cloudOnly(): Promise<never> {
  return Promise.reject(new Error("Not part of the local edition"));
}

function hasTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function listenIfAvailable<T>(
  event: string,
  handler: (event: { payload: T }) => void,
): Promise<UnlistenFn> {
  if (!hasTauriRuntime()) {
    return Promise.resolve(() => {});
  }
  return listen<T>(event, handler);
}

export interface DesktopUser {
  id: string;
  email: string;
  name: string | null;
  avatar_url: string | null;
}

export interface AuthStateDto {
  signed_in: boolean;
  user: DesktopUser | null;
}

export type RecordingPhase =
  | "idle"
  | "countdown"
  | "recording"
  | "paused"
  | "stopping"
  | "uploading";

export interface RecordingStateDto {
  phase: RecordingPhase;
  recording_id: string | null;
  elapsed_ms: number | null;
  bytes_written: number | null;
  mic_level: number | null;
  mic_muted: boolean;
  mic_active: boolean;
  mic_silence_warning: string | null;
}

export type UploadStatus =
  | "idle"
  /** Recording to disk while Clipy's server has not answered yet. */
  | "waiting"
  | "uploading"
  | "completing"
  | "completed"
  | "failed"
  | "aborted";

export interface UploadProgressDto {
  recording_id: string;
  parts_uploaded: number;
  bytes_uploaded: number;
  status: UploadStatus;
  error: string | null;
}

export interface ShareLinkDto {
  video_id: string;
  public_id: string;
  url: string;
}

export interface RecoverableRecordingDto {
  recording_id: string;
  bytes: number;
  updated_at_ms: number;
  expires_at_ms: number;
  /** How its upload stands. Null for a recording that never got to Stop (a
   *  crash): only those ask to be recovered, and expire. */
  pending: PendingUploadDto | null;
}

export interface PendingUploadDto {
  /** `held`: the user cancelled it. `refused`: Clipy would not take it. */
  state: "waiting" | "uploading" | "held" | "refused";
  uploaded_bytes: number;
  message: string | null;
}

export interface StudioRecordingDto {
  recording_id: string;
  public_id: string;
  remote_public_id: string | null;
  video_id: string | null;
  share_url: string | null;
  local_file_path: string;
  cursor_path: string | null;
  zoom_path: string | null;
  camera_path: string | null;
  project_path: string | null;
  screen_charm_path: string | null;
  cursor_json: unknown | null;
  zoom_json: unknown | null;
  project_json: unknown | null;
  screen_charm_json: unknown | null;
  webcam: WebcamCaptureDto | null;
  audio?: AudioOptionsDto | null;
  bytes: number;
  duration_ms: number;
}

export interface NativeStudioBackgroundsDto {
  dir: string;
}

export interface RecordingMetadata {
  recording_id: string;
  file_path: string;
  bytes: number;
  duration_ms: number;
}

export function getNativeStudioBackgroundsDir(): Promise<NativeStudioBackgroundsDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<NativeStudioBackgroundsDto>("get_native_studio_backgrounds_dir");
}

/** Tells the app the user chose (or left) "Use without an account", so the
 *  tray, the hotkey and Local takes work while signed out. */
/** Where this install came from (`"github"` for the GitHub package), or null. */
export function getDistribution(): Promise<string | null> {
  return invoke<string | null>("get_distribution");
}

export function setGuestMode(guest: boolean): Promise<void> {
  return invoke("set_guest_mode", { guest });
}

export function requestCameraPermission(): Promise<void> {
  return invoke<void>("request_camera_permission");
}

export function listWebcamDevices(): Promise<WebcamDeviceDto[]> {
  return invoke<WebcamDeviceDto[]>("list_webcam_devices");
}

export interface DisplayInfoDto {
  id: number;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface WindowInfoDto {
  id: number;
  app_name: string;
  title: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface CaptureSourcesDto {
  displays: DisplayInfoDto[];
  windows: WindowInfoDto[];
}

export type CaptureSourceDto =
  | { type: "camera"; device_id: string }
  | { type: "display"; id: number }
  | { type: "window"; id: number }
  | {
      type: "area";
      display_id: number;
      x: number;
      y: number;
      width: number;
      height: number;
    };

export type WebcamLayoutDto = "bubble" | "left" | "right" | "top" | "bottom";
export type WebcamShapeDto = "square" | "pill" | "circle";
export type WebcamSizeDto = "small" | "medium" | "large";

export interface WebcamCaptureDto {
  enabled: boolean;
  layout: WebcamLayoutDto;
  shape: WebcamShapeDto;
  size: WebcamSizeDto;
  deviceId: string | null;
}

export interface WebcamDeviceDto {
  id: string;
  name: string;
  source?: "webview" | "native";
}

export interface SourceHighlightRectDto {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface AudioDeviceDto {
  id: string;
  name: string;
  is_default: boolean;
}

export interface AudioOptionsDto {
  includeSystemAudio: boolean;
  includeMic: boolean;
  micDeviceId: string | null;
  /** Run the microphone through the recorder's background-noise filter.
   *  Opt-in: a settings file written before this existed reads as false, so an
   *  update never silently changes how somebody's microphone sounds. */
  reduceNoise: boolean;
}

export interface MicSignalCheckDto {
  device_name: string;
  level: number;
  has_input: boolean;
}

export interface VideoOptionsDto {
  /** null = native source resolution (no scaling). */
  maxHeight: number | null;
  /** How a "Specific window" source is recorded (macOS). */
  windowCapture: WindowCaptureModeDto;
  /** Screen capture frame rate. Windows records at 30 whatever this says. */
  frameRate: 30 | 60;
}

/**
 * `window`: only the selected window's own pixels, even under other windows,
 * following it when it moves. No camera bubble or Flare.
 * `area`: the screen rectangle under the window at Start, with camera and
 * Flare, and anything else that enters it. Windows always records `area`.
 */
export type WindowCaptureModeDto = "window" | "area";

export type RecordingSourceTabDto = "display" | "window" | "area";

/** Who can watch the finished recording. Same literals as the server's
 *  `videos.access_mode`. */
export type ShareScopeDto = "public" | "restricted" | "private";

export interface RecordingSettingsDto {
  sourceTab: RecordingSourceTabDto;
  source: CaptureSourceDto | null;
  windowAppName: string | null;
  windowTitle: string | null;
  /** The connected displays when `source` was saved (`displayLayoutKey`). */
  displayLayout?: string | null;
  audio: AudioOptionsDto;
  video: VideoOptionsDto;
  webcam: WebcamCaptureDto;
  recordingMode: RecordingModeDto;
  countdownSeconds: number;
  shareScope: ShareScopeDto;
  shareDomains: string[];
}

/** Per-recording intent captured in the panel before Start: the Notes
 *  sheet's title/description and the Public sheet's share scope. Title and
 *  description become the recording's name and description at `/complete`. */
export interface RecordingIntentDto {
  title: string | null;
  description: string | null;
  shareScope: ShareScopeDto;
  shareDomains: string[];
}

export interface CaptureSourceMetadataDto {
  sourceTab: RecordingSourceTabDto;
  source: CaptureSourceDto | null;
  windowAppName: string | null;
  windowTitle: string | null;
  controlledEvidence?: string | null;
  /** Filled in by the recorder for window sources; never sent by the picker. */
  windowCapture?: WindowCaptureModeDto | null;
}

export function ping(): Promise<string> {
  return invoke<string>("ping");
}

export function getAuthState(): Promise<AuthStateDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<AuthStateDto>("get_auth_state");
}

export function beginSignIn(): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("begin_sign_in");
}

/**
 * Signs in with a `clipy://auth?code=…&state=…` link the user copied from the
 * browser's "You're signed in" page, for when the browser could not open the
 * app. Rejects with `not_a_sign_in_link`, `stale_link`, or the exchange error.
 */
export function signInWithPastedLink(url: string): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("sign_in_with_pasted_link", { url });
}

/**
 * Dev-only escape hatch. The Rust command is gated on
 * `#[cfg(debug_assertions)]`, so this throws on release builds. The dev
 * Login UI exposes it as a "Paste sign-in URL" input because the dev
 * binary isn't registered with LaunchServices for the `clipy://` scheme.
 */
export function handleDeepLinkUrl(url: string): Promise<void> {
  return invoke<void>("handle_deep_link_url", { url });
}

/**
 * Dev-only: inject a fake desktop session so the app moves past the
 * Login screen. Lets us verify recording + cursor/zoom sidecar
 * generation without the OAuth flow. Uploads will 401 — that's expected.
 */
export function devInjectSession(): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("dev_inject_session");
}

export function signOut(): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("sign_out");
}

export function listCaptureSources(): Promise<CaptureSourcesDto> {
  return invoke<CaptureSourcesDto>("list_capture_sources");
}

/**
 * Capture a thumbnail for a single source. Returns a `data:image/png;base64,...`
 * URL or null if the source can't be captured. Called per-source so the picker
 * dialog renders text-first and thumbnails stream in as they finish.
 */
export function getSourceThumbnail(
  source: CaptureSourceDto,
): Promise<string | null> {
  return invoke<string | null>("get_source_thumbnail", { source });
}

export function listAudioInputDevices(): Promise<AudioDeviceDto[]> {
  return invoke<AudioDeviceDto[]>("list_audio_input_devices");
}

export function checkMicrophoneInput(
  deviceId?: string | null,
): Promise<MicSignalCheckDto> {
  return invoke<MicSignalCheckDto>("check_microphone_input", {
    deviceId: deviceId ?? null,
  });
}

export function onMicCheckLevel(
  handler: (level: number) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<number>("mic-check-level", (event) =>
    handler(Number(event.payload) || 0),
  );
}

/** Open the mic once for the popover's level meter and keep it open until
 *  `stopMicMonitor`. Resolves with the monitor generation; a stop for any
 *  other generation is ignored, so a superseded effect cannot stop the
 *  monitor that replaced it. */
export function startMicMonitor(deviceId?: string | null): Promise<number> {
  return invoke<number>("start_mic_monitor", { deviceId: deviceId ?? null });
}

export function stopMicMonitor(generation: number): Promise<void> {
  return invoke<void>("stop_mic_monitor", { generation });
}

export function onMicMonitorLevel(
  handler: (level: number) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<number>("mic-monitor-level", (event) =>
    handler(Number(event.payload) || 0),
  );
}

/** Recording mode — `instant` streams to the cloud + auto-shares;
 *  `studio` records/uploads, then opens the native Mac Studio editor on stop.
 *  Matches the Rust `RecordingMode` enum (camelCase serde). */
export type RecordingModeDto = "instant" | "studio" | "local";

export function startRecording(
  source?: CaptureSourceDto,
  audio?: AudioOptionsDto,
  video?: VideoOptionsDto,
  webcam?: WebcamCaptureDto,
  mode?: RecordingModeDto,
  countdownSeconds?: number,
  captureSourceMetadata?: CaptureSourceMetadataDto | null,
  intent?: RecordingIntentDto | null,
): Promise<string> {
  return invoke<string>("start_recording", {
    source: source ?? null,
    audio: audio ?? null,
    video: video ?? null,
    webcam: webcam ?? null,
    mode: mode ?? null,
    countdownSeconds: countdownSeconds ?? null,
    captureSourceMetadata: captureSourceMetadata ?? null,
    intent: intent ?? null,
  });
}

/** Open the native Studio editor for a recording in a dedicated WebView. */
export function openEditor(publicId: string): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("open_editor", { publicId });
}

export function getStudioRecording(
  publicId?: string,
): Promise<StudioRecordingDto | null> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<StudioRecordingDto | null>("get_studio_recording", {
    publicId: publicId ?? null,
  });
}

export function listNativeStudioRecordings(
  limit?: number,
): Promise<StudioRecordingDto[]> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<StudioRecordingDto[]>("list_native_studio_recordings", {
    limit: limit ?? null,
  });
}

export function listRecoverableRecordings(): Promise<RecoverableRecordingDto[]> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<RecoverableRecordingDto[]>("list_recoverable_recordings");
}

export function retryRecoverableRecording(
  recordingId: string,
): Promise<ShareLinkDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<ShareLinkDto>("retry_recoverable_recording", { recordingId });
}

export function discardRecoverableRecording(recordingId: string): Promise<boolean> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<boolean>("discard_recoverable_recording", { recordingId });
}

/** Uploads a saved recording whose upload was cancelled or refused. */
export function uploadPendingRecording(recordingId: string): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("upload_pending_recording", { recordingId });
}

/** Lets the recorder go while the upload after Stop carries on. */
export function finishUploadInBackground(): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("finish_upload_in_background");
}

/** The saved recordings still to upload, or how they stand, changed. */
export function onPendingUploadsChanged(handler: () => void): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<null>("pending-uploads-changed", () => handler());
}

/** A saved recording reached Clipy. */
export function onPendingUploadFinished(handler: (link: ShareLinkDto) => void): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<ShareLinkDto>("pending-upload-finished", (event) => handler(event.payload));
}

export function saveNativeStudioProject(
  publicId: string,
  project: unknown,
): Promise<string> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<string>("save_native_studio_project", { publicId, project });
}

export interface StudioRebakeDto {
  shareUrl: string;
  queued: boolean;
  ready: boolean;
}

export interface NativeStudioExportDto {
  outputPath: string;
}

export type NativeStudioExportFormat = "mp4" | "gif";

export interface NativeStudioCleanupSuggestionDto {
  kind: "speed";
  start_s: number;
  end_s: number;
  speed: number;
  reason: string;
  original_duration_s: number;
  saved_s: number;
}

export interface NativeStudioCleanupDto {
  duration_s: number | null;
  suggestions: NativeStudioCleanupSuggestionDto[];
}

export interface StudioShareStatusDto {
  shareUrl: string;
  videoUrl: string | null;
  processingStatus: string | null;
  processingError: string | null;
  ready: boolean;
}

export function shareNativeStudioProject(
  publicId: string,
  project: unknown,
  cursorJson?: unknown | null,
): Promise<StudioRebakeDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<StudioRebakeDto>("share_native_studio_project", {
    publicId,
    project,
    cursorJson: cursorJson ?? null,
  });
}

export function exportNativeStudioProject(
  publicId: string,
  project: unknown,
  outputPath?: string | null,
  format: NativeStudioExportFormat = "mp4",
  cursorJson?: unknown | null,
): Promise<NativeStudioExportDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<NativeStudioExportDto>("export_native_studio_project", {
    publicId,
    project,
    outputPath: outputPath ?? null,
    format,
    cursorJson: cursorJson ?? null,
  });
}

export function analyzeNativeStudioCleanup(
  publicId: string,
): Promise<NativeStudioCleanupDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<NativeStudioCleanupDto>("analyze_native_studio_cleanup", { publicId });
}

export function getNativeStudioShareStatus(
  publicId: string,
): Promise<StudioShareStatusDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<StudioShareStatusDto>("get_native_studio_share_status", { publicId });
}

export function onStudioRecordingUpdated(
  handler: (recording: StudioRecordingDto) => void,
): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<StudioRecordingDto>("studio-recording-updated", (event) =>
    handler(event.payload),
  );
}

export function stopRecording(): Promise<RecordingMetadata> {
  return invoke<RecordingMetadata>("stop_recording");
}

export function cancelRecording(): Promise<void> {
  return invoke<void>("cancel_recording");
}

export function pauseRecording(): Promise<void> {
  return invoke<void>("pause_recording");
}

export function resumeRecording(): Promise<void> {
  return invoke<void>("resume_recording");
}

export function setMicMuted(muted: boolean): Promise<void> {
  return invoke<void>("set_mic_muted", { muted });
}

export function getRecordingState(): Promise<RecordingStateDto> {
  return invoke<RecordingStateDto>("get_recording_state");
}

export function saveWebcamSidecar(
  recordingId: string,
  dataBase64: string,
  mimeType: string,
): Promise<string> {
  return invoke<string>("save_webcam_sidecar", {
    recordingId,
    dataBase64,
    mimeType,
  });
}

export function getLastShareLink(): Promise<ShareLinkDto | null> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<ShareLinkDto | null>("get_last_share_link");
}

export function onAuthStateChanged(
  handler: (state: AuthStateDto) => void
): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<AuthStateDto>("auth-state-changed", (event) => handler(event.payload));
}

/** Why a sign-in link that reached the app did not sign in (`auth::SignInFailure`). */
export type SignInFailureReason = "certificate" | "unreachable" | "refused" | "stale_link";

/** A sign-in link reached the app but signing in did not finish. */
export function onSignInFailed(handler: (reason: SignInFailureReason) => void): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<{ reason: SignInFailureReason }>("auth-sign-in-failed", (event) =>
    handler(event.payload.reason),
  );
}

export function onRecordingStateChanged(
  handler: (state: RecordingStateDto) => void
): Promise<UnlistenFn> {
  return listenIfAvailable<RecordingStateDto>("recording-state-changed", (event) =>
    handler(event.payload)
  );
}

export function onUploadProgress(
  handler: (progress: UploadProgressDto) => void
): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<UploadProgressDto>("upload-progress", (event) => handler(event.payload));
}

export function onShareLinkReady(
  handler: (link: ShareLinkDto) => void
): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<ShareLinkDto>("share-link-ready", (event) => handler(event.payload));
}

export function onRecordingAudioWarning(
  handler: (warning: { message: string }) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<{ message: string }>("recording-audio-warning", (event) =>
    handler(event.payload),
  );
}

export function onCountdownTick(
  handler: (n: number) => void
): Promise<UnlistenFn> {
  return listenIfAvailable<number>("countdown-tick", (event) => handler(event.payload));
}

// Mirrors `local::Status` in Rust — the same shape `status.json` holds on disk.
export interface LocalRecordingProgressDto {
  id: string;
  stage: string;
  message: string;
  directory: string;
  arec_path: string | null;
  updated_at_ms?: number;
  /** Set on `ready` when the AREC path actually reached the clipboard.
   * Optional so an absent value reads as "not copied" rather than claiming
   * a paste that is not there. */
  arec_copied?: boolean;
  title?: string | null;
  /** A ready take whose transcript can be made again once a setting is
   * fixed (the speech model was not downloaded yet): offer Retry. */
  transcript_retry?: boolean;
  /** What transcribes it right now, while the stage is "transcribing".
   * Absent when nothing does (no key, signed out, transcription off). */
  transcriber?:
    | { by: "cloud"; service: string; retrying?: boolean }
    /** `instead_of`: the service that could not do it, when one was asked first. */
    | { by: "device"; instead_of?: string | null }
    | { by: "download" }
    | null;
  /** Where this take lives on Clipy after Upload to Clipy. Official app only. */
  cloud?: LocalCloudCopyDto | null;
  /** This take is being uploaded to Clipy right now. Official app only. */
  uploading?: boolean;
}

export function onLocalRecordingProgress(
  handler: (status: LocalRecordingProgressDto) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<LocalRecordingProgressDto>("local-recording-progress", (event) =>
    handler(event.payload),
  );
}

/** `retention_days` is how long unkept recordings stay; 0 means they never
 * expire. */
export interface LocalRecordingListingDto {
  retention_days: number;
  recordings: LocalRecordingProgressDto[];
}

export function listLocalRecordings(): Promise<LocalRecordingListingDto> {
  return invoke<LocalRecordingListingDto>("list_local_recordings");
}

export function getLocalRetentionDays(): Promise<number> {
  return invoke<number>("get_local_retention_days");
}

/** Saves the retention period (7, 14 or 30 days, or 0 for never). A shorter
 * period moves older unkept recordings to the Trash at the next listing. */
export function setLocalRetentionDays(days: number): Promise<void> {
  return invoke<void>("set_local_retention_days", { days });
}

export function onWebcamStart(handler: (deviceId: string | null) => void): Promise<UnlistenFn> {
  return listenIfAvailable<string | null>("webcam-start", (event) => handler(event.payload ?? null));
}

export function onWebcamStop(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<void>("webcam-stop", () => handler());
}

/** macOS: URL of the local socket that carries raw camera frames to the
 *  bubble (see `lib/cameraPreviewSocket.ts`). `null` elsewhere. */
export function getCameraPreviewUrl(): Promise<string | null> {
  return invoke<string | null>("camera_preview_url");
}

/** A JPEG preview frame from the Windows camera recorder. macOS no longer
 *  sends these; its frames arrive over the preview socket. */
export interface NativeWebcamFrameDto {
  dataUrl: string;
  width: number;
  height: number;
}

export function onNativeWebcamStart(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<void>("native-webcam-start", () => handler());
}

export function onNativeWebcamStop(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<void>("native-webcam-stop", () => handler());
}

export function onNativeWebcamFrame(
  handler: (frame: NativeWebcamFrameDto) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<NativeWebcamFrameDto>("native-webcam-frame", (event) =>
    handler(event.payload),
  );
}

export function onRequestSourcePicker(
  handler: () => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<void>("request-source-picker", () => handler());
}

export interface EntitlementDto {
  is_pro: boolean;
  /** False when `is_pro` is only the free-tier fallback (offline, no cache). */
  known: boolean;
}

/** Pro flag for the resolution gate. Cached Rust-side (~5 min); resolves
 * to free tier on any failure so the picker always opens. `refresh` skips
 * the cache. */
export function getEntitlement(refresh = false): Promise<EntitlementDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<EntitlementDto>("get_entitlement", { refresh });
}

/** Gate levels the server can report. `quota` is the free tier's own limit
 *  (seven-day trial from signup, or 3 recordings / 120 minutes, whichever
 *  comes first); `soft`/`hard` are admin-set. */
export type RecordingGateLevel = "soft" | "hard" | "quota";

export interface QuotaDimension {
  used: number;
  limit: number;
}

/** Narrow mirror of the web app's FreeQuotaSummary — only what the Mac gate
 *  card draws. Structural on purpose: the desktop app ships on its own release
 *  cadence and must survive the server adding fields it has never seen. */
export interface RecordingQuota {
  trialExpired?: boolean;
  recordings: QuotaDimension;
  minutes: QuotaDimension;
}

/** An upgrade discount assigned to the account. Display fields only; the
 *  discount itself is applied server-side at checkout. */
export interface RecordingOffer {
  code: string;
  label: string;
  description: string | null;
  expiresAt: string | null;
}

export interface RecordingGateDto {
  gate: RecordingGateLevel | null;
  quota: RecordingQuota | null;
  offer: RecordingOffer | null;
  /** The gate is for cloud recordings only: the trial still runs, so Show and
   *  recording on this computer keep working. */
  localAllowed: boolean;
}

function isGateLevel(value: unknown): value is RecordingGateLevel {
  return value === "soft" || value === "hard" || value === "quota";
}

function coerceDimension(value: unknown): QuotaDimension | null {
  if (!value || typeof value !== "object") return null;
  const { used, limit } = value as { used?: unknown; limit?: unknown };
  if (typeof used !== "number" || typeof limit !== "number") return null;
  if (!Number.isFinite(used) || !Number.isFinite(limit) || limit <= 0) {
    return null;
  }
  return { used: Math.max(0, used), limit };
}

export function coerceQuota(value: unknown): RecordingQuota | null {
  if (!value || typeof value !== "object") return null;
  const { recordings, minutes, breach } = value as Record<string, unknown>;
  const r = coerceDimension(recordings);
  const m = coerceDimension(minutes);
  return r && m ? { recordings: r, minutes: m, ...(breach === "trial" ? { trialExpired: true } : {}) } : null;
}

export function coerceOffer(value: unknown): RecordingOffer | null {
  if (!value || typeof value !== "object") return null;
  const { code, label, description, expiresAt } = value as Record<
    string,
    unknown
  >;
  if (typeof code !== "string" || typeof label !== "string") return null;
  if (!code.trim() || !label.trim()) return null;
  return {
    code,
    label,
    description: typeof description === "string" ? description : null,
    expiresAt: typeof expiresAt === "string" ? expiresAt : null,
  };
}

/**
 * The server's upgrade text and running offer, unchecked: `lib/upgradeOffer.ts`
 * reads it. Null when the lookup failed.
 */
export async function getUpgradeOffer(locale: string): Promise<unknown> {
  if (LOCAL_EDITION) return null;
  return invoke<unknown>("get_upgrade_offer", { locale });
}

/**
 * The recording gate for the signed-in account, so a gated user sees the card
 * before picking a source instead of after the countdown.
 *
 * FAIL-OPEN: the Rust side swallows every lookup failure and answers "not
 * gated". `/raw-upload/initiate` is the real enforcement, and
 * its refusal carries the same numbers — so a failed lookup costs a nicer first
 * paint, never correctness.
 */
export async function getRecordingGate(): Promise<RecordingGateDto> {
  if (LOCAL_EDITION) return cloudOnly();
  const raw = await invoke<{
    gate?: unknown;
    quota?: unknown;
    offer?: unknown;
    localAllowed?: unknown;
  }>("get_recording_gate");
  return {
    gate: isGateLevel(raw?.gate) ? raw.gate : null,
    quota: coerceQuota(raw?.quota),
    offer: coerceOffer(raw?.offer),
    localAllowed: raw?.localAllowed === true,
  };
}

/**
 * A start failure, normalized.
 *
 * `start_recording` rejects with a `StartRecordingError` object (message +
 * code/level/quota). Older builds rejected with a bare
 * string that, for the free-quota 403, was the server's entire JSON body —
 * which is what ended up printed under the Start button. Both
 * shapes are handled here so a webview/binary version skew degrades to plain
 * text rather than "[object Object]".
 */
export interface StartRecordingFailure {
  message: string;
  code: string | null;
  level: RecordingGateLevel | null;
  quota: RecordingQuota | null;
}

export function describeStartError(err: unknown): StartRecordingFailure {
  if (err && typeof err === "object" && !(err instanceof Error)) {
    const { message, code, level, quota } = err as Record<string, unknown>;
    if (typeof message === "string" && message.trim()) {
      return {
        message,
        code: typeof code === "string" ? code : null,
        level: isGateLevel(level) ? level : null,
        quota: coerceQuota(quota),
      };
    }
  }
  return {
    message: err instanceof Error ? err.message : String(err),
    code: null,
    level: null,
    quota: null,
  };
}

export interface UpdateInfo {
  available: boolean;
  currentVersion: string;
  latestVersion: string | null;
  notes: string | null;
}

/** Fired by the Rust policy watch when this version is below the server's
 * minimum supported version — the UI must show a blocking update dialog. */
export interface UpdateRequiredDto {
  currentVersion: string;
  minSupportedVersion: string;
  latestVersion: string | null;
  message: string | null;
}

export function onUpdateRequired(
  handler: (info: UpdateRequiredDto) => void,
): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<UpdateRequiredDto>("update-required", (event) =>
    handler(event.payload),
  );
}

/** Mic supervisor changed the input state mid-recording.
 *
 * `paused: false` is a swap — the HUD shows the new device name transiently.
 * `paused: true` means the explicitly-selected device disconnected and capture
 * is muted until that exact device returns; it is never substituted. That state
 * persists, so the HUD must hold it rather than fading it out, and it clears on
 * the next `paused: false` event. */
export interface MicSwitchedDto {
  device: string;
  paused: boolean;
}

export function onMicSwitched(
  handler: (info: MicSwitchedDto) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<MicSwitchedDto>("mic-switched", (event) =>
    handler({ device: event.payload.device, paused: Boolean(event.payload.paused) }),
  );
}

export async function checkForUpdates(): Promise<UpdateInfo> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<UpdateInfo>("check_for_updates");
}

/** Version of an update already downloaded + staged on disk (background
 * watch), or null. A restart applies it. */
export function getReadyUpdate(): Promise<string | null> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<string | null>("get_ready_update");
}

/** Rust put the popover away (tray toggle, recording start). The window is
 * already hidden — the handler should only end the picker session. */
export function onPanelDismissed(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>("panel-dismissed", () => handler());
}

/** Rust brought the popover back on its own after a recording (stopping /
 * uploading tail). Not a user-opened picker: keep the source highlight down
 * until the user interacts with the picker again. */
export function onPanelRestored(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>("panel-restored", () => handler());
}

/** Nudge the background watch to check + download now instead of waiting
 * out its poll interval. Silent: no dialog, no error surface. */
export function stageUpdateInBackground(): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("stage_update_in_background");
}

/** Background update watch finished staging a new bundle on disk. */
export function onUpdateReady(
  handler: (version: string) => void,
): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<{ version: string }>("update-ready", (event) =>
    handler(event.payload.version),
  );
}

/** The first-launch update screen: a fresh install moving to the newest
 * release before sign-in. `phase` is `downloading` or `installing`; null
 * means there is nothing to show. */
export interface FirstLaunchUpdateDto {
  phase: "downloading" | "installing";
  version: string;
  percent: number | null;
}

/** Current first-launch update state, for a window that mounts after the
 * event fired. */
export async function getFirstLaunchUpdate(): Promise<FirstLaunchUpdateDto | null> {
  if (LOCAL_EDITION) return null;
  try {
    return await invoke<FirstLaunchUpdateDto | null>("get_first_launch_update");
  } catch {
    // An older binary without the command: nothing to show.
    return null;
  }
}

export function onFirstLaunchUpdate(
  handler: (info: FirstLaunchUpdateDto | null) => void,
): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<FirstLaunchUpdateDto | null>("first-launch-update", (event) =>
    handler(event.payload ?? null),
  );
}

/** Install the staged update and restart. Rejects (with a human-readable
 * reason) if a recording or upload is still running — the gate is
 * authoritative in Rust, the UI only mirrors it. */
export function restartToApplyUpdate(): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("restart_to_apply_update");
}

/** "Later" on the update card: hide it for a day. Resolves to until when
 * (unix ms). An older binary without the command hides it for this session
 * only (null). */
export async function snoozeUpdatePrompt(): Promise<number | null> {
  if (LOCAL_EDITION) return null;
  try {
    return await invoke<number>("snooze_update_prompt");
  } catch {
    return null;
  }
}

/** Until when (unix ms) "Later" still hides the update card, or null. */
export async function getUpdatePromptSnoozedUntil(): Promise<number | null> {
  if (LOCAL_EDITION) return null;
  try {
    return (await invoke<number | null>("get_update_prompt_snoozed_until")) ?? null;
  } catch {
    return null;
  }
}

/** Download + install pending update, then relaunch the app. The promise
 * resolves only on failure; on success the process terminates before
 * resolution. */
export async function installUpdateAndRelaunch(): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("install_update_and_relaunch");
}

export type PermissionStatus =
  | "granted"
  | "denied"
  | "notDetermined"
  | "notNeeded";

export type DesktopPermission =
  | "screen"
  | "accessibility"
  | "microphone"
  | "camera";

export interface DesktopPermissionsDto {
  screenRecording: PermissionStatus;
  accessibility: PermissionStatus;
  microphone: PermissionStatus;
  camera: PermissionStatus;
  ready: boolean;
}

/** Linux has nothing to grant: X11 lets any app read the screen and the
 *  input devices are plain ALSA/PipeWire and V4L2, and on Wayland the desktop
 *  asks in its own "share your screen" dialog on every take. */
export const LINUX_PERMISSIONS: DesktopPermissionsDto = {
  screenRecording: "notNeeded",
  accessibility: "notNeeded",
  microphone: "notNeeded",
  camera: "notNeeded",
  ready: true,
};

export function checkDesktopPermissions(): Promise<DesktopPermissionsDto> {
  const check = invoke<DesktopPermissionsDto>("check_desktop_permissions");
  // A Linux build whose Rust side does not answer this yet must not keep the
  // recorder behind a setup screen that has nothing to set up.
  return isLinux ? check.catch(() => LINUX_PERMISSIONS) : check;
}

/** The desktop session the app runs in, for the Linux setup step. */
export type DesktopSessionKind = "x11" | "wayland" | "unknown";

export function getDesktopSession(): Promise<DesktopSessionKind> {
  return invoke<DesktopSessionKind>("get_desktop_session").catch(() => "unknown" as const);
}

/** Which of Clipy's shortcuts work while another app is in front: on Wayland
 *  only start/stop can, and only where the desktop has a portal for it. */
export type ShortcutReach = "all" | "record" | "none";

export function getShortcutReach(): Promise<ShortcutReach> {
  return invoke<ShortcutReach>("get_shortcut_reach").catch(() => "all" as const);
}

/** Deep probe: whether ScreenCaptureKit will actually serve content. Can be
 * false while the preflight says granted (stale TCC grant — the -3801 case).
 * Fails open so an IPC hiccup never locks the user out of the recorder. */
export function probeScreenCapture(): Promise<boolean> {
  return invoke<boolean>("probe_screen_capture").catch(() => true);
}

/** The same probe without the fail-open: a non-permission ScreenCaptureKit
 * failure or an IPC error rejects. Setup uses it because it treats "no
 * answer" as "not confirmed", never as fine. */
export function probeScreenCaptureStrict(): Promise<boolean> {
  return invoke<boolean>("probe_screen_capture", { strict: true });
}

export function requestDesktopPermission(
  permission: DesktopPermission,
): Promise<boolean> {
  return invoke<boolean>("request_desktop_permission", { permission });
}

export function openPrivacySettings(
  /** "keyboard" is macOS only: what the Fn key does by itself. */
  pane: DesktopPermission | "keyboard",
): Promise<void> {
  return invoke<void>("open_privacy_settings", { pane });
}

export function relaunchApp(): Promise<void> {
  return invoke<void>("relaunch_app");
}

export function showWebcamBubble(deviceId?: string | null): Promise<void> {
  return invoke<void>("show_webcam_bubble", { deviceId: deviceId ?? null });
}

export interface WebcamBubbleStateDto {
  active: boolean;
  deviceId: string | null;
  native: boolean;
  cameraOnly: boolean;
  /** False during a window-only recording, which cannot contain the bubble. */
  recordable: boolean;
  layout: WebcamLayoutDto;
  shape: WebcamShapeDto;
  size: WebcamSizeDto;
  mirrored: boolean;
}

export function updateWebcamAppearance(
  shape: WebcamShapeDto,
  size: WebcamSizeDto,
  mirrored: boolean,
): Promise<void> {
  return invoke<void>("update_webcam_appearance", { shape, size, mirrored });
}

export function getWebcamBubbleState(): Promise<WebcamBubbleStateDto> {
  return invoke<WebcamBubbleStateDto>("get_webcam_bubble_state");
}

export function hideWebcamBubble(): Promise<void> {
  return invoke<void>("hide_webcam_bubble");
}

export function setWebcamLayout(
  layout: WebcamLayoutDto,
  shape: WebcamShapeDto,
  size: WebcamSizeDto,
  rect?: SourceHighlightRectDto | null,
): Promise<void> {
  return invoke<void>("set_webcam_layout", { layout, shape, size, rect: rect ?? null });
}

export function setRecordingControlsLayout(
  rect?: SourceHighlightRectDto | null,
  webcam?: WebcamCaptureDto | null,
): Promise<void> {
  return invoke<void>("set_recording_controls_layout", {
    rect: rect ?? null,
    webcam: webcam ?? null,
  });
}

export function onWebcamLayoutChanged(
  handler: (appearance: Pick<WebcamBubbleStateDto, "layout" | "shape" | "size" | "mirrored">) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<Pick<WebcamBubbleStateDto, "layout" | "shape" | "size" | "mirrored">>("webcam-layout-changed", (event) =>
    handler(event.payload),
  );
}

/** Resize the menu-bar popover and clamp it back inside the work area. Rust
 * bounds the height by the sheet's designed floor and the room the screen has,
 * and answers with the height it actually applied. */
export function setPopoverHeight(height: number): Promise<number> {
  return invoke<number>("set_popover_height", { height });
}

export function showSourceHighlight(rect: SourceHighlightRectDto): Promise<void> {
  return invoke<void>("show_source_highlight", { rect });
}

export function hideSourceHighlight(): Promise<void> {
  return invoke<void>("hide_source_highlight");
}

export function pickWindowAtClick(): Promise<number | null> {
  return invoke<number | null>("pick_window_at_click");
}

/** Rect the user drew in the area-select overlay, in display-local logical
 *  pixels (the overlay window covers the target display exactly, so
 *  window-local pointer coordinates ARE display-local coordinates). */
export interface AreaSelectResultDto {
  x: number;
  y: number;
  width: number;
  height: number;
}

export const EVENT_AREA_SELECT_DONE = "area-select-done";
export const EVENT_AREA_SELECT_CANCELLED = "area-select-cancelled";

/** Cover `displayRect` (global logical coords) with the interactive
 *  drag-to-select overlay. The result arrives via onAreaSelectDone. */
/** Why the area-select overlay is open: it serves recording AND screenshots. */
export type AreaSelectPurpose = "video" | "screenshot";

export function showAreaSelect(
  displayRect: SourceHighlightRectDto,
  purpose: AreaSelectPurpose = "video"
): Promise<void> {
  return invoke<void>("show_area_select", { rect: displayRect, purpose });
}

/** Fires on every show; the overlay's webview mounts once, so this is the only
 * way it learns the current mode. */
export function onAreaSelectPurpose(
  handler: (purpose: AreaSelectPurpose) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<AreaSelectPurpose>("area-select-purpose", (event) =>
    handler(event.payload),
  );
}

export function hideAreaSelect(): Promise<void> {
  return invoke<void>("hide_area_select");
}

export function completeAreaSelect(rect: AreaSelectResultDto): Promise<void> {
  return invoke<void>("complete_area_select", { rect });
}

export function cancelAreaSelect(): Promise<void> {
  return invoke<void>("cancel_area_select");
}

export function onAreaSelectDone(
  handler: (rect: AreaSelectResultDto) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<AreaSelectResultDto>(EVENT_AREA_SELECT_DONE, (event) =>
    handler(event.payload),
  );
}

export function onAreaSelectCancelled(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>(EVENT_AREA_SELECT_CANCELLED, () => handler());
}

export interface CursorPositionDto {
  x: number;
  y: number;
}

/** Global cursor position in the capture-source coordinate space, or null
 *  when the OS will not say (no screen-recording permission yet, headless). */
export function getCursorPosition(): Promise<CursorPositionDto | null> {
  return invoke<CursorPositionDto | null>("cursor_position");
}

export type SourceHighlightStyle = "preview" | "recording";
export const EVENT_SOURCE_HIGHLIGHT_STYLE = "source-highlight-style";

/** Rust switches the source-highlight window between the pulsing picker
 *  preview and the quiet frame it draws for the whole of a Custom size take. */
export function onSourceHighlightStyle(
  handler: (style: SourceHighlightStyle) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<SourceHighlightStyle>(EVENT_SOURCE_HIGHLIGHT_STYLE, (event) =>
    handler(event.payload),
  );
}

let webviewErrorReports = 0;
let lastWebviewErrorMessage = "";

/** Forward an unhandled webview error to Rust (→ Sentry when the DSN is
 *  configured, tracing always). Bounded per session and deduped against
 *  the immediately preceding message so an error loop can't flood.
 *  `level: "warning"` is for expected environment conditions (no camera,
 *  permission denied): traced and kept as a breadcrumb, never a Sentry
 *  issue of its own. */
export function reportWebviewError(
  message: string,
  stack?: string | null,
  source?: string | null,
  level: "error" | "warning" = "error",
): void {
  if (!hasTauriRuntime()) return;
  if (webviewErrorReports >= 50 || message === lastWebviewErrorMessage) return;
  webviewErrorReports += 1;
  lastWebviewErrorMessage = message;
  invoke<void>("report_webview_error", {
    windowLabel: window.location.hash || "main",
    message,
    stack: stack ?? null,
    source: source ?? null,
    level,
  }).catch(() => {});
}

/** Install window-level error + unhandledrejection forwarding. Call once
 *  per webview (App.tsx does). */
export function installWebviewErrorReporting(): () => void {
  const onError = (event: ErrorEvent) => {
    reportWebviewError(
      event.message || "unknown error",
      event.error instanceof Error ? event.error.stack : null,
      event.filename ? `${event.filename}:${event.lineno}:${event.colno}` : null,
    );
  };
  const onRejection = (event: PromiseRejectionEvent) => {
    const reason = event.reason;
    const message =
      reason instanceof Error
        ? `unhandled rejection: ${reason.message}`
        : `unhandled rejection: ${String(reason)}`;
    reportWebviewError(message, reason instanceof Error ? reason.stack : null, null);
  };
  window.addEventListener("error", onError);
  window.addEventListener("unhandledrejection", onRejection);
  return () => {
    window.removeEventListener("error", onError);
    window.removeEventListener("unhandledrejection", onRejection);
  };
}

function errorText(err: unknown): string {
  // Commands that reject with a structured error (start_recording) would
  // stringify to "[object Object]" and never match — read `.message` first.
  return typeof err === "string"
    ? err
    : err instanceof Error
      ? err.message
      : err && typeof err === "object" && typeof (err as { message?: unknown }).message === "string"
        ? ((err as { message: string }).message)
        : String(err);
}

/** Detects the typed permission_denied prefix returned from Rust. */
export function isPermissionDeniedError(err: unknown): boolean {
  return errorText(err).toLowerCase().includes("permission_denied");
}

/**
 * The permission named by a `permission_denied: <name>` error: the capture
 * path uses `screen_recording`, the camera/mic preflight uses `camera` and
 * `microphone`. Null when the error is not a permission refusal.
 */
export function deniedPermission(err: unknown): "screen_recording" | "camera" | "microphone" | "other" | null {
  const match = /permission_denied:?\s*([a-z_]+)?/.exec(errorText(err).toLowerCase());
  if (!match) return null;
  const name = match[1];
  return name === "screen_recording" || name === "camera" || name === "microphone" ? name : "other";
}

export interface AppSettings {
  /** Whether the app appears in the macOS Dock. Off = menu-bar only. */
  showInDock: boolean;
  hotkey: string;
  /** Floating recording pill on/off. Off = record invisibly (screen-share
   * in a meeting); stop via hotkey, tray, or the main window. */
  showRecordingControls: boolean;
  /** Whether a finished local AREC opens itself in the viewer. Off = no
   * window; the path is copied to the clipboard either way. */
  openLocalArec: boolean;
  /** Camera look (flattened from Rust's `CameraLookDto`). */
  touchUpEnabled: boolean;
  touchUpStrength: number;
  autoLighting: boolean;
  /** Keep the camera bubble where it was last dragged, across launches. */
  persistWebcamPosition: boolean;
  /** Open a screenshot in the annotation window before copying it. */
  screenshotEditor: boolean;
}

/** What the bubble draws with. `touchUpStrength` is 0..1 and only counts
 * while `touchUpEnabled`. Both effects are off by default. */
export interface CameraLookDto {
  touchUpEnabled: boolean;
  touchUpStrength: number;
  autoLighting: boolean;
}

export function updateCameraLook(look: CameraLookDto): Promise<void> {
  return invoke<void>("update_camera_look", { look });
}

/** The bubble redraws with the new look on its next frame. */
export function onCameraLookChanged(handler: (look: CameraLookDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<CameraLookDto>("camera-look-changed", (event) => handler(event.payload));
}

/** Turning this off also forgets every remembered bubble position. */
export function updatePersistWebcamPosition(enabled: boolean): Promise<void> {
  return invoke<void>("update_persist_webcam_position", { enabled });
}

export type LoginItemStatus = "disabled" | "enabled" | "requiresApproval" | "unavailable";

export function getLoginItemStatus(): Promise<LoginItemStatus> {
  return invoke<LoginItemStatus>("get_login_item_status");
}

export function setLaunchAtLogin(enabled: boolean): Promise<LoginItemStatus> {
  return invoke<LoginItemStatus>("set_launch_at_login", { enabled });
}

export function updateShowRecordingControls(enabled: boolean): Promise<void> {
  return invoke<void>("update_show_recording_controls", { enabled });
}

/** HUD camera toggle — show/hide the webcam bubble mid-recording (instant
 * mode composites it into the captured pixels). Resolves to the new state. */
export function toggleRecordingWebcam(): Promise<boolean> {
  return invoke<boolean>("toggle_recording_webcam");
}

export function getRecordingWebcamVisible(): Promise<boolean> {
  return invoke<boolean>("get_recording_webcam_visible");
}

export function setCursorTrailEnabled(enabled: boolean): Promise<boolean> {
  return invoke<boolean>("set_cursor_trail_enabled", { enabled });
}

export function getCursorTrailEnabled(): Promise<boolean> {
  return invoke<boolean>("get_cursor_trail_enabled");
}

export function getCursorTrailAvailable(): Promise<boolean> {
  return invoke<boolean>("get_cursor_trail_available");
}

/** False only on macOS below 13, where the Mac app does not record the
 * screen; true everywhere else. Read it through `useMacAppRecordsScreen`. */
export function macAppRecordsScreen(): Promise<boolean> {
  return invoke<boolean>("mac_app_records_screen");
}

export function getAppSettings(): Promise<AppSettings> {
  return invoke<AppSettings>("get_app_settings");
}

/** Resolves to the screen edge the collapsed dock is notched against. */
export function setRecordingControlsSize(
  height: number,
  width?: number,
  collapsed = false,
): Promise<"left" | "right" | null> {
  return invoke<"left" | "right" | null>("set_recording_controls_size", { height, width, collapsed });
}

export interface RecordingControlsHint {
  text: string;
  y: number;
}

export function setRecordingControlsHint(hint: RecordingControlsHint | null): Promise<void> {
  return invoke<void>("set_recording_controls_hint", { hint });
}

export function getRecordingControlsHint(): Promise<RecordingControlsHint | null> {
  return invoke<RecordingControlsHint | null>("get_recording_controls_hint");
}

/** The hint bubble's box in its window, in CSS pixels. */
export function setRecordingHintBounds(bounds: { x: number; y: number; width: number; height: number }): Promise<void> {
  return invoke<void>("set_recording_hint_bounds", { bounds });
}

export function getRecordingSettings(): Promise<RecordingSettingsDto> {
  return invoke<RecordingSettingsDto>("get_recording_settings");
}

export function updateRecordingSettings(
  settings: RecordingSettingsDto,
): Promise<void> {
  return invoke<void>("update_recording_settings", { settings });
}

export function updateHotkey(hotkey: string): Promise<void> {
  return invoke<void>("update_hotkey", { hotkey });
}

/** Persists the "show in Dock" preference and applies it immediately (macOS). */
export function updateShowInDock(enabled: boolean): Promise<void> {
  return invoke<void>("update_show_in_dock", { enabled });
}

/** Persists whether a finished local AREC opens itself. Applies to the next
 * recording that finishes. */
export function updateOpenLocalArec(enabled: boolean): Promise<void> {
  return invoke<void>("update_open_local_arec", { enabled });
}

// ─── Recorder shortcuts (Preferences → Shortcuts) ─────────────────────────────

export type RecorderShortcutAction =
  | "pause"
  | "mic"
  | "camera"
  | "annotation"
  | "screenshot_area"
  | "screenshot_display"
  | "clipboard_history";

export interface RecorderShortcutDto {
  action: RecorderShortcutAction;
  /** Empty when the action is switched off. */
  hotkey: string;
  registered: boolean;
}

export function getRecorderShortcuts(): Promise<RecorderShortcutDto[]> {
  return invoke<RecorderShortcutDto[]>("get_recorder_shortcuts");
}

/** Rebind one recording-time action; an empty hotkey switches it off. */
export function setRecorderShortcut(action: RecorderShortcutAction, hotkey: string): Promise<void> {
  return invoke<void>("set_recorder_shortcut", { action, hotkey });
}

/** Puts every shortcut and talk key back to its default. Returns the start/stop key. */
export function resetShortcuts(): Promise<string> {
  return invoke<string>("reset_shortcuts");
}

// ─── Talk to your agent ─────────────────────────────────────────────────────

/** `off`, a modifier, a pair of them on Windows (`ctrl_win`), a function key `f1`..`f20`, or a combination ("Ctrl+KeyD"). Set from Settings → Shortcuts. */
export type TalkKey =
  | "off"
  | "option"
  | "right_option"
  | "control"
  | "right_control"
  | "ctrl_win"
  | "alt_win"
  | "fn"
  | "right_shift"
  | "right_command"
  | `f${number}`
  | `${string}+${string}`;
/** Show pastes words and the recording; dictate pastes words only. */
export type TalkKind = "show" | "dictate" | "do";
/** What macOS does on a Fn press; anything but "nothing" opens over a Fn take. */
export type FnUsage = "nothing" | "input_source" | "emoji" | "dictation";

/** `app`: `app` opens with the key too. `taken`: some app holds it. `filter_keys`: held long, it turns Windows' Filter Keys on or off. */
export interface TalkKeyClash {
  kind: TalkKind;
  reason: "app" | "taken" | "filter_keys";
  app: string | null;
}

export interface TalkSettingsDto {
  /** False where talk is not built (or not usable: Wayland on Linux). */
  supported: boolean;
  /** Show (words and a recording) is built here: macOS only for now. */
  showSupported: boolean;
  /** Pausing media during a take is built here: macOS only for now. */
  pauseMediaSupported: boolean;
  /** Which keys Settings offers and how it names them. */
  platform: "mac" | "windows" | "linux";
  /** The show key: words and recording. */
  key: TalkKey;
  /** The dictate key: words only. */
  dictateKey: TalkKey;
  /** The Do key: say a task and Clipy does it. A default in the beta only. */
  doKey: TalkKey;
  /** Do is turned on (Settings, Do), so its key can be set. */
  doOn: boolean;
  /** Pause Apple Music, Spotify or the TV app while a take runs. Off by default. */
  pauseMedia: boolean;
  /** Play a sound when a take starts, ends or is thrown away. On by default. */
  sounds: boolean;
  fnUsage: FnUsage | null;
  /** What else answers to these keys while other apps are in front, at most one per key. */
  clashes: TalkKeyClash[];
  /** A Show take has been pasted at least once. */
  showUsed: boolean;
}

export function getTalkSettings(): Promise<TalkSettingsDto> {
  return invoke<TalkSettingsDto>("get_talk_settings");
}

export function setTalkSettings(change: {
  key?: TalkKey;
  dictateKey?: TalkKey;
  doKey?: TalkKey;
  pauseMedia?: boolean;
  sounds?: boolean;
}): Promise<void> {
  return invoke<void>("set_talk_settings", {
    key: change.key ?? null,
    dictateKey: change.dictateKey ?? null,
    pauseMedia: change.pauseMedia ?? null,
    sounds: change.sounds ?? null,
    doKey: change.doKey ?? null,
  });
}

/** Waits for one key pressed on its own and saves it for that kind of take. `null`: cancelled. */
export function captureTalkKey(kind: TalkKind): Promise<TalkKey | null> {
  return invoke<TalkKey | null>("capture_talk_key", { kind });
}

export function cancelTalkKeyCapture(): Promise<void> {
  return invoke<void>("cancel_talk_key_capture");
}

// ─── Dictation history and the paste pop-up (Mac) ───────────────────────────

/** One talk take's text, kept on this Mac only (Transcribe tab). */
export interface DictationDto {
  id: number;
  /** Exactly what was pasted; for Show, the words and the recording line. */
  text: string;
  kind: TalkKind;
  /** Unix milliseconds. */
  at: number;
}

/** Newest first. */
export function getDictationHistory(): Promise<DictationDto[]> {
  return invoke<DictationDto[]>("get_dictation_history");
}

export function copyDictation(id: number): Promise<void> {
  return invoke<void>("copy_dictation", { id });
}

export function deleteDictation(id: number): Promise<void> {
  return invoke<void>("delete_dictation", { id });
}

export function clearDictationHistory(): Promise<void> {
  return invoke<void>("clear_dictation_history");
}

export function onDictationHistoryChanged(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>("dictation-history-changed", () => handler());
}

/** Why the pop-up thinks a paste may not have landed. */
export type PasteFallbackReason =
  | "clipboardFailed"
  | "noAccessibility"
  | "notPasted"
  | "intoClipy"
  | "appChanged"
  | "noTextField";

export interface PasteFallbackDto {
  text: string;
  reason: PasteFallbackReason;
  kind: TalkKind;
}

/** What the pop-up shows; null once it has closed. */
export function getPasteFallback(): Promise<PasteFallbackDto | null> {
  return invoke<PasteFallbackDto | null>("get_paste_fallback");
}

/** Copies the text again and closes the pop-up. */
export function copyPasteFallback(): Promise<void> {
  return invoke<void>("copy_paste_fallback");
}

export function closePasteFallback(): Promise<void> {
  return invoke<void>("close_paste_fallback");
}

export function onPasteFallbackShow(handler: (fallback: PasteFallbackDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<PasteFallbackDto>("paste-fallback-show", (event) => handler(event.payload));
}

// ─── "Added to your dictionary" pop-up (learned_toast.rs) ─────────────────

export interface LearnedWordDto {
  word: string;
  /** The misheard spelling it replaces; null for a capital-letter fix. */
  soundsLike: string | null;
}

export interface LearnedToastDto {
  /** Ties Undo to this showing. */
  id: number;
  /** Up to three words, newest paste only. */
  words: LearnedWordDto[];
  /** How many more were added beyond `words`. */
  more: number;
}

export function getLearnedToast(): Promise<LearnedToastDto | null> {
  return invoke<LearnedToastDto | null>("get_learned_toast");
}

/** Undo: removes the words this pop-up announced, then Rust closes it. */
export function undoLearnedWords(id: number): Promise<void> {
  return invoke<void>("undo_learned_words", { id });
}

export function closeLearnedToast(): Promise<void> {
  return invoke<void>("close_learned_toast");
}

export function onLearnedToastShow(handler: (toast: LearnedToastDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<LearnedToastDto>("dictionary-toast-show", (event) => handler(event.payload));
}


// ─── Transcription engine (Mac) ─────────────────────────────────────────────

/** `apple` (built in) or the id of a downloaded model. */
export type TranscriptionEngine = string;

export interface TranscriptionModelDto {
  id: string;
  label: string;
  /** The whole download (Parakeet English: the model plus its dictionary helper). */
  sizeBytes: number;
  installed: boolean;
  downloading: boolean;
  /**
   * Marked Recommended: the default model for this Mac (by hardware), or on
   * Windows the model for the PC's language.
   */
  recommended: boolean;
  /**
   * Marked "Recommended for multiple languages": the model to pick for
   * speech in more than one language (Nemotron, else Whisper turbo). Absent
   * from older builds.
   */
  multilingual?: boolean;
  /** Hears the dictionary while it transcribes (vocabulary boosting or hotwords). */
  hearsDictionary: boolean;
  /** Installed, but the dictionary helper is missing: its size, offered as a second download. */
  extraBytes?: number;
  /** What it transcribes, for its one-line description. Absent from older builds. */
  scope?: "english" | "languages25" | "languages40" | "languages99";
  /** Space its files take on this Mac, when installed. */
  diskBytes?: number;
  /** Installed and this build can delete it (Remove model). */
  removable?: boolean;
}

export interface TranscriptionSettingsDto {
  /** False where only the built-in engine exists (everything but macOS and Windows). */
  supported: boolean;
  /**
   * `apple` (the built-in engine: Apple Speech on macOS, Clipy's transcript
   * on Windows), or the downloaded model transcripts are written with now.
   */
  engine: TranscriptionEngine;
  /**
   * The default model (marked Recommended), then the other models this Mac
   * can run, then the model in use when it is none of those (an earlier
   * choice, still listed so it can be switched away from). Windows lists
   * only its recommended model and the model in use.
   */
  models: TranscriptionModelDto[];
}

export interface TranscriptionModelProgressDto {
  model: string;
  state: "downloading" | "installed" | "failed";
  fraction: number;
  error?: string;
}

export function getTranscriptionSettings(): Promise<TranscriptionSettingsDto> {
  return invoke<TranscriptionSettingsDto>("get_transcription_settings");
}

export function setTranscriptionEngine(engine: TranscriptionEngine): Promise<TranscriptionSettingsDto> {
  return invoke<TranscriptionSettingsDto>("set_transcription_engine", { engine });
}

/** One dictionary word and the spellings that should become it. */
export interface DictionaryEntryDto {
  word: string;
  soundsLike: string[];
}

export interface TranscriptionDictionaryDto {
  /** False where no local engine reads it (everything but macOS). */
  supported: boolean;
  entries: DictionaryEntryDto[];
  maxEntries: number;
  /** How many words Apple Speech is given; the rest still get the spelling fix. */
  appleLimit: number;
  /** Words and spellings that start or end with punctuation: saved, but they never fix a transcript. */
  unusable: string[];
  /** Names from your screen: new local takes add names read from the frontmost window. */
  screenNames: boolean;
  /** "Learn from my edits" is on (on unless turned off; off in Clipy Local). */
  learnFromEdits: boolean;
  /** Waiting suggestions, newest first; empty while learning is off. */
  suggestions: DictionarySuggestionDto[];
}

/**
 * A word learned from a correction after a Talk paste: add `word`, with
 * `soundsLike` as the spelling it replaces when there is one. Only
 * suggestions saved before words were added at once still wait here for Add
 * or Dismiss.
 */
export interface DictionarySuggestionDto {
  word: string;
  soundsLike: string | null;
  /** How many takes produced it. */
  seen: number;
}

export function getTranscriptionDictionary(): Promise<TranscriptionDictionaryDto> {
  return invoke<TranscriptionDictionaryDto>("get_transcription_dictionary");
}

/** Saves the whole list; rejects with a readable message when it is not valid. */
export function setTranscriptionDictionary(entries: DictionaryEntryDto[]): Promise<TranscriptionDictionaryDto> {
  return invoke<TranscriptionDictionaryDto>("set_transcription_dictionary", { entries });
}

/** Turns names from your screen on or off for new local takes. */
export function setTranscriptionScreenNames(enabled: boolean): Promise<TranscriptionDictionaryDto> {
  return invoke<TranscriptionDictionaryDto>("set_transcription_screen_names", { enabled });
}

/** Turns "Learn from my edits" on or off. Off forgets every suggestion. */
export function setTranscriptionDictionaryLearning(enabled: boolean): Promise<TranscriptionDictionaryDto> {
  return invoke<TranscriptionDictionaryDto>("set_transcription_dictionary_learning", { enabled });
}

/** Add: puts a suggestion in the dictionary through the usual validation. */
export function acceptTranscriptionSuggestion(
  suggestion: DictionarySuggestionDto,
): Promise<TranscriptionDictionaryDto> {
  return invoke<TranscriptionDictionaryDto>("accept_transcription_suggestion", {
    word: suggestion.word,
    soundsLike: suggestion.soundsLike,
  });
}

/** Dismiss: drops a suggestion and never offers that pair again. */
export function dismissTranscriptionSuggestion(
  suggestion: DictionarySuggestionDto,
): Promise<TranscriptionDictionaryDto> {
  return invoke<TranscriptionDictionaryDto>("dismiss_transcription_suggestion", {
    word: suggestion.word,
    soundsLike: suggestion.soundsLike,
  });
}

/** Fires when a Talk paste leaves new suggestions waiting. */
export function onTranscriptionDictionaryChanged(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>("transcription-dictionary-changed", () => handler());
}

export interface TranscriptCleanupDto {
  /** False where Settings has no Transcription section (everything but macOS). */
  supported: boolean;
  /** Remove "um", "uh" and similar from local transcripts. Off by default. */
  removeFillers: boolean;
}

export function getTranscriptCleanup(): Promise<TranscriptCleanupDto> {
  return invoke<TranscriptCleanupDto>("get_transcript_cleanup");
}

export function setTranscriptCleanup(removeFillers: boolean): Promise<TranscriptCleanupDto> {
  return invoke<TranscriptCleanupDto>("set_transcript_cleanup", { removeFillers });
}

/** Dictation styles, ids shared with the server (`lib/stt/style.ts`). */
export type DictationStyleId = "default" | "formal" | "casual" | "very_casual" | "excited";
export const DICTATION_STYLE_IDS: DictationStyleId[] = ["default", "formal", "casual", "very_casual", "excited"];

export interface DictationStyleDto {
  /** False in Clipy Local, which has no Clipy cloud to restyle with. */
  supported: boolean;
  /** Signed in to Clipy, so a style other than Default applies. */
  available: boolean;
  style: DictationStyleId;
}

export function getDictationStyle(): Promise<DictationStyleDto> {
  return invoke<DictationStyleDto>("get_dictation_style");
}

export function setDictationStyle(style: DictationStyleId): Promise<DictationStyleDto> {
  return invoke<DictationStyleDto>("set_dictation_style", { style });
}

/** Dictation languages, the ids `dictation_language.rs` stores. */
export const DICTATION_LANGUAGE_IDS = [
  "en",
  "hi",
  "ar",
  "es",
  "fr",
  "de",
  "pt",
  "it",
  "nl",
  "ru",
  "uk",
  "pl",
  "tr",
  "ja",
  "ko",
  "zh",
] as const;
export type DictationLanguageId = (typeof DICTATION_LANGUAGE_IDS)[number];

export interface DictationLanguageDto {
  /** False in Clipy Local, which has no Clipy cloud to dictate with. */
  supported: boolean;
  /** None is Automatic. */
  languages: DictationLanguageId[];
  /** This computer's language tag (`en-IN`), or null when unreadable. */
  device: string | null;
}

export function getDictationLanguages(): Promise<DictationLanguageDto> {
  return invoke<DictationLanguageDto>("get_dictation_languages");
}

export function setDictationLanguages(languages: DictationLanguageId[]): Promise<DictationLanguageDto> {
  return invoke<DictationLanguageDto>("set_dictation_languages", { languages });
}

export interface ClipyTranscriptionDto {
  /** Official app on Mac, Windows and Linux. */
  supported: boolean;
  /** Recordings saved on this computer are transcribed by Clipy (beta). */
  on: boolean;
  /**
   * Windows and Linux: why Clipy cloud is recommended on this PC. `lowEnd`
   * is the hardware rule in `transcription_choice.rs` (under 7 GiB of memory
   * or under 4 logical processors), where a local speech model is slow.
   * Absent on the Mac and from older builds.
   */
  recommended?: ClipyRecommendationDto | null;
  /**
   * While the automatic choice decides (nothing chosen in "Transcribe
   * with"): where the speech model on this computer stands. Clipy cloud
   * transcribes until it is `ready` (downloaded, warmed up and fast enough
   * here); `slow` keeps Clipy cloud with the model as its fallback. Absent
   * once the user chose, and from older builds.
   */
  modelState?: "none" | "checking" | "ready" | "slow" | null;
  /**
   * Clipy cloud is on by default and stays: a speech model on this computer
   * is only its fallback. False once the user chose, on an install from
   * before that rule, and absent from older builds.
   */
  stays?: boolean;
}

export interface ClipyRecommendationDto {
  lowEnd: boolean;
  /** Memory in whole GB, when the system reported it. */
  memoryGb: number | null;
  /** Logical processors, when the system reported them. */
  logicalCpus: number | null;
}

export function getClipyTranscription(): Promise<ClipyTranscriptionDto> {
  return invoke<ClipyTranscriptionDto>("get_clipy_transcription");
}

export function setClipyTranscription(on: boolean): Promise<ClipyTranscriptionDto> {
  return invoke<ClipyTranscriptionDto>("set_clipy_transcription", { on });
}

/** Recordings made on this computer stay on it, although someone is signed in. Official app only. */
export function getRecordingsOnDevice(): Promise<boolean> {
  return invoke<boolean>("get_recordings_on_device");
}

export function setRecordingsOnDevice(on: boolean): Promise<boolean> {
  return invoke<boolean>("set_recordings_on_device", { on });
}

export function downloadTranscriptionModel(model: string): Promise<void> {
  return invoke<void>("download_transcription_model", { model });
}

export function cancelTranscriptionModelDownload(model: string): Promise<void> {
  return invoke<void>("cancel_transcription_model_download", { model });
}

/** Remove model: deletes its files; back to Apple when it was the engine. */
export function removeTranscriptionModel(model: string): Promise<TranscriptionSettingsDto> {
  return invoke<TranscriptionSettingsDto>("remove_transcription_model", { model });
}

/**
 * The default model's automatic download: it downloads by
 * itself in the background, with a notice that can cancel it, and becomes the
 * engine when it finishes.
 */
export interface ModelAutoDownloadDto {
  /** False on Windows and in Clipy Local. */
  supported: boolean;
  /** The default model; absent when only Apple Speech runs here. */
  model?: { id: string; label: string; sizeBytes: number };
  /**
   * `downloading`: the automatic download runs. `waiting`: see `reason`.
   * `finished`: it finished and became the engine, and the one-time notice
   * is still to show. `idle`: none of those.
   */
  state: "idle" | "waiting" | "downloading" | "finished";
  reason?: "busy" | "network" | "disk" | "retry";
  /** An automatic download started during this launch. */
  started: boolean;
  /** It failed too often and no longer starts by itself. */
  gaveUp: boolean;
  /** Any download of the default model is running (also one from Settings). */
  downloading: boolean;
  fraction: number;
  installed: boolean;
  /** Cancelled, turned down or removed: it never starts by itself again. */
  declined: boolean;
  /** An engine the user picked themselves before (Apple included): it does not start by itself. */
  engineChosen: boolean;
  /** `apple` or the model transcripts are written with now. */
  engine: string;
  /** The progress notice was hidden for this launch. */
  hidden: boolean;
}

export function getModelAutoDownload(): Promise<ModelAutoDownloadDto> {
  return invoke<ModelAutoDownloadDto>("get_model_auto_download");
}

/** Setup's Transcription step: start it now, under the same guards. */
export function startModelAutoDownload(): Promise<ModelAutoDownloadDto> {
  return invoke<ModelAutoDownloadDto>("start_model_auto_download");
}

/** Cancel, remembered for good; `useApple` also makes Apple the engine. */
export function declineModelAutoDownload(useApple: boolean): Promise<ModelAutoDownloadDto> {
  return invoke<ModelAutoDownloadDto>("decline_model_auto_download", { useApple });
}

/** ✕ on the recorder's notice. */
export function dismissModelAutoDownloadNotice(): Promise<ModelAutoDownloadDto> {
  return invoke<ModelAutoDownloadDto>("dismiss_model_auto_download_notice");
}

export function onModelAutoDownload(handler: (status: ModelAutoDownloadDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<ModelAutoDownloadDto>("transcription-model-auto", (event) => handler(event.payload));
}

/**
 * Windows Settings' Delete: deletes a downloaded model's files; the built-in
 * engine takes over if it was in use. Same as Remove model on the Mac.
 */
export function deleteTranscriptionModel(model: string): Promise<TranscriptionSettingsDto> {
  return invoke<TranscriptionSettingsDto>("delete_transcription_model", { model });
}

export function onTranscriptionModelProgress(
  handler: (progress: TranscriptionModelProgressDto) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<TranscriptionModelProgressDto>("transcription-model-progress", (event) =>
    handler(event.payload),
  );
}

// ─── Clipboard history ───────────────────────────────────────────────────────

export interface ClipImageDto {
  /** Identifies the picture: the same image copied twice has the same hash. */
  hash: string;
  /** Pixels. */
  width: number;
  height: number;
  /** Size of the stored PNG. */
  bytes: number;
}

export interface ClipEntryDto {
  id: number;
  /** For an image item, the text copied with it (often empty). */
  text: string;
  image?: ClipImageDto;
  /** Kept at the top, past the history's cap and Clear all. */
  favorite?: boolean;
  /** Unix milliseconds. */
  copiedAt: number;
}

export function getClipboardHistory(): Promise<ClipEntryDto[]> {
  return invoke<ClipEntryDto[]>("get_clipboard_history");
}

/** The row preview for an image item, as PNG bytes. */
export function readClipboardImageThumbnail(id: number): Promise<ArrayBuffer> {
  return invoke<ArrayBuffer>("clipboard_image_thumbnail", { id });
}

/** The full stored PNG of an image item, for the picker's preview pane. */
export function readClipboardImage(id: number): Promise<ArrayBuffer> {
  return invoke<ArrayBuffer>("clipboard_image", { id });
}

/** Copies the item and pastes it into the app that was frontmost before the
 *  picker opened. `pasted` is false when it could only be copied. */
export function pasteClipboardEntry(id: number): Promise<{ pasted: boolean }> {
  return invoke<{ pasted: boolean }>("paste_clipboard_entry", { id });
}

/** Puts the item on the clipboard without pasting it, then hands focus back
 *  to the app the picker opened over. */
export function copyClipboardEntry(id: number): Promise<void> {
  return invoke<void>("copy_clipboard_entry", { id });
}

export function setClipboardEntryFavorite(id: number, favorite: boolean): Promise<void> {
  return invoke<void>("set_clipboard_entry_favorite", { id, favorite });
}

/** Replaces a text item's text. Image items cannot be edited. */
export function editClipboardEntry(id: number, text: string): Promise<void> {
  return invoke<void>("edit_clipboard_entry", { id, text });
}

export function deleteClipboardEntry(id: number): Promise<void> {
  return invoke<void>("delete_clipboard_entry", { id });
}

export function clearClipboardHistory(): Promise<void> {
  return invoke<void>("clear_clipboard_history");
}

export function hideClipboardHistory(): Promise<void> {
  return invoke<void>("hide_clipboard_history");
}

/** Settings → Advanced: which of Clipy's own windows recordings show. */
export interface AdvancedSettingsDto {
  enabled: boolean;
  recordControls: boolean;
  recordClipboard: boolean;
  /** Live recorder numbers drawn into each take (`debug_overlay.rs`). */
  debugOverlay: boolean;
}

export function getAdvancedSettings(): Promise<AdvancedSettingsDto> {
  return invoke<AdvancedSettingsDto>("get_advanced_settings");
}

/** Refused while a recording is under way; applies from the next one. */
export function setAdvancedSettings(settings: AdvancedSettingsDto): Promise<AdvancedSettingsDto> {
  return invoke<AdvancedSettingsDto>("set_advanced_settings", { settings });
}

export function onAdvancedSettingsChanged(handler: (settings: AdvancedSettingsDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<AdvancedSettingsDto>("advanced-settings-changed", (event) => handler(event.payload));
}

/** Problems the debug overlay flags, as `debug_overlay::warnings` names them. */
export type DebugOverlayWarning =
  | "noFrames"
  | "rejectedFrames"
  | "micNotOpen"
  | "micStalled"
  | "uploadBackedUp"
  | "uploadFailed";

/** One update of the debug overlay (`debug_overlay::OverlayStats`), once a second. */
export interface DebugOverlayStats {
  version: string;
  os: string;
  recordingId: string;
  elapsedMs: number;
  paused: boolean;
  mode: "instant" | "local";
  source: "display" | "window" | "area" | "camera";
  width: number;
  height: number;
  targetFps: number;
  framesPerSec: number | null;
  sourceFrames: number;
  rejectedFrames: number;
  lastFrameAgoMs: number | null;
  mic: boolean;
  micOpen: boolean;
  micMuted: boolean;
  micChunksPerSec: number | null;
  systemAudio: boolean;
  systemAudioChunksPerSec: number | null;
  recordedBytes: number | null;
  uploadedBytes: number | null;
  backlogBytes: number | null;
  upload: "none" | "ok" | "backpressure" | "failed";
  memoryMb: number | null;
  cpuPercent: number | null;
  warnings: DebugOverlayWarning[];
}

export function onDebugOverlayStats(handler: (stats: DebugOverlayStats) => void): Promise<UnlistenFn> {
  return listenIfAvailable<DebugOverlayStats>("debug-overlay:stats", (event) => handler(event.payload));
}

export function getClipboardHistoryEnabled(): Promise<boolean> {
  return invoke<boolean>("get_clipboard_history_enabled");
}

/** The running app that also opens on the clipboard key (macOS), or null. */
export function getClipboardKeyClash(): Promise<string | null> {
  return invoke<string | null>("get_clipboard_key_clash");
}

/** Off also clears the saved history and releases the shortcut. */
export function setClipboardHistoryEnabled(enabled: boolean): Promise<void> {
  return invoke<void>("set_clipboard_history_enabled", { enabled });
}

export function onClipboardHistoryChanged(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>("clipboard-history-changed", () => handler());
}

export function onClipboardHistoryOpened(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>("clipboard-history-opened", () => handler());
}

// ─── Screenshots ─────────────────────────────────────────────────────────────

export type ScreenshotModeDto = "display" | "area";

export interface ScreenshotDto {
  path: string;
  shareUrl: string | null;
  clipboard: "image" | "link" | "none";
  uploadError: string | null;
  /** The upload replaced the image behind this screenshot's existing link. */
  shareUpdated: boolean;
  /** The capture opened in the annotation window instead: nothing was copied
   * yet, and `onScreenshotFinished` reports what Done or Delete did. */
  editing: boolean;
}

/** Rejects with "cancelled" when the user presses Esc during an area selection.
 * `displayId` picks the display on Windows; without one, Rust takes the
 * display under the cursor. macOS ignores it. */
export function captureScreenshot(
  mode: ScreenshotModeDto,
  upload: boolean,
  displayId: number | null = null,
): Promise<ScreenshotDto> {
  return invoke<ScreenshotDto>("capture_screenshot", { mode, upload, displayId });
}

export function revealScreenshot(path: string): Promise<void> {
  return invoke<void>("reveal_screenshot", { path });
}

/** A screenshot shortcut (⌘⇧2 by default) was pressed while idle. */
export function onScreenshotShortcut(
  handler: (mode: ScreenshotModeDto) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<ScreenshotModeDto>("screenshot-shortcut", (event) => handler(event.payload));
}

/** Shows the popover after a screenshot shortcut that could not capture. */
export function showScreenshotPanel(): Promise<void> {
  return invoke<void>("show_screenshot_panel");
}

/** Persists whether a screenshot opens in the annotation window first. */
export function updateScreenshotEditor(enabled: boolean): Promise<void> {
  return invoke<void>("update_screenshot_editor", { enabled });
}

/** An edited screenshot was copied or shared (the result), or deleted (null). */
export function onScreenshotFinished(
  handler: (shot: ScreenshotDto | null) => void
): Promise<UnlistenFn> {
  return listenIfAvailable<ScreenshotDto | null>("screenshot-finished", (event) => handler(event.payload));
}

// ─── Screenshot annotation window ────────────────────────────────────────────

export interface PendingScreenshotDto {
  id: number;
  /** ⌘↵ uploads (signed in, cloud mode) rather than copying the image. */
  uploadByDefault: boolean;
  /** Whether Upload is offered at all: false when signed out. */
  canUpload: boolean;
  /** Already copied or shared, so closing just closes. */
  delivered: boolean;
  /** Has a link; Upload updates it. */
  linked: boolean;
  /** An edit was written over the file, so an empty scene still exports. */
  editWritten: boolean;
  /** The annotations last staged, to reopen with after a reload. */
  scene: string | null;
}

/** Copy image never creates a share link; Upload shares and copies the link. */
export type ScreenshotFinishAction = "copy" | "upload";

/** What the annotation window should show; null when nothing is waiting. */
export function getPendingScreenshot(): Promise<PendingScreenshotDto | null> {
  return invoke<PendingScreenshotDto | null>("screenshot_editor_pending");
}

/** The pending capture's PNG as taken, as raw bytes. */
export function readPendingScreenshot(id: number): Promise<ArrayBuffer> {
  return invoke<ArrayBuffer>("screenshot_editor_source", { id });
}

/**
 * Copy image or Upload: saves `png` over the capture (or keeps the capture as
 * it is when `png` is null), then copies or shares it. The window stays open.
 * The first upload creates the link and opens it in the browser; later ones
 * update the image behind that same link.
 * The bytes travel as a raw body, so the id and action go in headers.
 */
export function finishScreenshot(
  id: number,
  png: Uint8Array | null,
  action: ScreenshotFinishAction,
): Promise<ScreenshotDto> {
  return invoke<ScreenshotDto>("finish_screenshot", png ?? new Uint8Array(0), {
    headers: { "x-clipy-screenshot-id": String(id), "x-clipy-screenshot-action": action },
  });
}

/** The annotations behind the next Copy or Upload: sent with an upload so the
 * share stays editable on the web, and kept so a reloaded window reopens with
 * them. Separate from `finishScreenshot`, whose body is the PNG. */
export function stageScreenshotScene(id: number, scene: string): Promise<void> {
  return invoke<void>("stage_screenshot_scene", { id, scene });
}

/** Delete: removes the capture from Pictures without copying or sharing it. */
export function discardScreenshot(id: number): Promise<void> {
  return invoke<void>("discard_screenshot", { id });
}

/** Closes the annotation window when there is no drawing to hand back. Rust
 * copies a capture that was never copied or shared as it was captured first,
 * since closing counts as Copy image. */
export function closeScreenshotEditor(): Promise<void> {
  return invoke<void>("close_screenshot_editor");
}

/** `captureScreenshot`'s rejection while the annotation window is open. */
export const SCREENSHOT_EDITOR_BUSY = "screenshot-editor-open";

// ─── First-run setup window ──────────────────────────────────────────────────

export function showOnboardingWindow(): Promise<void> {
  return invoke<void>("show_onboarding_window");
}

/** Home's automatic prompt: opens setup unless the user just closed it
 * unfinished. Resolves to whether it opened. */
export function offerOnboardingWindow(): Promise<boolean> {
  return invoke<boolean>("offer_onboarding_window");
}

/** Setup's last step: remember it is done (so launch stops reopening it),
 * tell the recorder, then close setup and open the recorder popover. */
export function finishOnboarding(): Promise<void> {
  return invoke<void>("finish_onboarding");
}

/** Setup's restart buttons: restart so macOS applies a Screen Recording
 * change, and reopen setup afterwards. */
export function relaunchIntoSetup(): Promise<void> {
  return invoke<void>("relaunch_into_setup");
}

/** Windows only: opens Settings > Personalization > Taskbar, where "Other
 * system tray icons" keeps Clipy out of the `^` overflow. */
export function openTraySettings(): Promise<void> {
  return invoke<void>("open_tray_settings");
}

// ─── Sticky-note teleprompter window ─────────────────────────────────────────

export function showNotesWindow(options: { focus?: boolean } = {}): Promise<void> {
  return invoke<void>("show_notes_window", { focus: options.focus ?? true });
}

export function hideNotesWindow(): Promise<void> {
  return invoke<void>("hide_notes_window");
}

export function toggleNotesWindow(): Promise<boolean> {
  return invoke<boolean>("toggle_notes_window");
}

export function notesWindowVisible(): Promise<boolean> {
  return invoke<boolean>("notes_window_visible");
}

// ─── Local recording viewer ──────────────────────────────────────────────────

export interface LocalTranscriptSegmentDto {
  startMs: number;
  endMs: number;
  text: string;
}

export interface LocalFrameDto {
  timestampMs: number;
  frameTimeMs: number;
  reason: string;
  path: string;
}

export interface LocalRecordingDto {
  id: string;
  /** The title an agent gave at start, or the name the user gave it. */
  title?: string | null;
  directory: string;
  /** Null until the video is written, and once it was moved or deleted. */
  videoPath: string | null;
  arecPath: string;
  durationMs: number;
  recordedAtMs: number;
  stage: string;
  message: string;
  segments: LocalTranscriptSegmentDto[];
  transcriptGaps: string[];
  frames: LocalFrameDto[];
  clickCount: number;
  /** Stop sealed the video; until then it cannot be uploaded or saved. */
  sealed?: boolean;
  /** Size of the MP4, for upload progress. */
  videoBytes?: number;
  /** The Clipy link after Upload to Clipy (official app only). */
  cloud?: LocalCloudCopyDto | null;
  /** Being uploaded to Clipy right now, from any window. */
  uploading?: boolean;
}

export function readLocalRecording(id: string): Promise<LocalRecordingDto> {
  return invoke<LocalRecordingDto>("read_local_recording", { id });
}

export interface LocalRecordingRenamedDto {
  id: string;
  title: string | null;
}

export function renameLocalRecording(id: string, title: string): Promise<string | null> {
  return invoke<string | null>("rename_local_recording", { id, title });
}

export function onLocalRecordingRenamed(
  handler: (payload: LocalRecordingRenamedDto) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<LocalRecordingRenamedDto>("local-recording-renamed", (event) =>
    handler(event.payload),
  );
}

/** Opens a recording's own window; with `edit`, on its edit screen. */
export function showLocalViewer(id: string, edit = false): Promise<void> {
  return invoke<void>("show_local_viewer", { id, edit });
}

/** This window's recording was asked for again, to be edited. */
export function onLocalViewerEdit(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>("local-viewer:edit", () => handler());
}

export interface LocalEditDto {
  durationMs: number;
  /** How loud each part of the recording is, 0 to 100. Empty without sound. */
  peaks: number[];
  silences: EditSpan[];
  /** A downloaded speech model can find the "um"s. */
  findsFillers: boolean;
  /** Why it cannot be added: there is nothing to show, or it is drawn already. */
  noCaptions: "nothing" | "drawn" | null;
  noZoom: "nothing" | "drawn" | null;
  /** Whose model can be told what to cut. `null`: there is none here. */
  ai: { name: string; onThisComputer: boolean } | null;
  /** It has music from an earlier edit. */
  hasMusic: boolean;
  /** The number of the next change. Goes on when the screen is opened again. */
  nextChange: number;
}

/** What the model answered (`ask_local_edit`), on the original's clock. */
export interface LocalEditAnswerDto {
  cut: EditSpan[];
  keep: EditSpan[];
  silences: boolean | null;
  fillers: boolean | null;
  captions: boolean | null;
  zoom: boolean | null;
  say: string | null;
  /** Absent: as it is. `null`: take it off. */
  music?: EditMusic | null;
  /** Take the last change back, and nothing else. */
  undo: boolean;
}

/** Tells the person's own model what to cut. It gets the transcript only. */
export function askLocalEdit(id: string, wish: string, cuts: EditSpan[]): Promise<LocalEditAnswerDto> {
  return invoke<LocalEditAnswerDto>("ask_local_edit", { id, wish, cuts });
}

export function readLocalEdit(id: string): Promise<LocalEditDto> {
  return invoke<LocalEditDto>("read_local_edit", { id });
}

/** Listens for "um" with the speech model on this computer: some seconds. */
export function findLocalEditFillers(id: string): Promise<EditSpan[]> {
  return invoke<EditSpan[]>("find_local_edit_fillers", { id });
}

export interface EditExtras {
  captions: boolean;
  zoom: boolean;
  music: EditMusic | null;
}

/** What gets drawn into the picture, on the edited video's clock. */
export interface LocalEditLookDto {
  captions: { startMs: number; endMs: number; text: string }[];
  /** The captions' letters, as a part of the picture's width. */
  letters: number;
  camera: CameraKey[];
  /** The music starts again after `lengthMs`. `volume`: a time and a factor. */
  music: { lengthMs: number; volume: [number, number][] } | null;
}

export function lookLocalEdit(id: string, cuts: EditSpan[], extras: EditExtras): Promise<LocalEditLookDto> {
  return invoke<LocalEditLookDto>("look_local_edit", { id, cuts, extras });
}

/** Asks for a music file and prepares it. `null`: none was chosen. */
export function chooseLocalEditMusic(id: string): Promise<EditMusic | null> {
  return invoke<EditMusic | null>("choose_local_edit_music", { id });
}

/** The edit as its screen shows it, for an agent that takes part in it. */
export interface LocalEditShownDto extends Omit<EditExtras, "music"> {
  /** The name of the music. */
  music: string | null;
  cuts: EditSpan[];
  /** Every change that Undo can take back, oldest first. */
  changes: ({ id: number; byAgent: boolean } & EditChange)[];
  /** Being saved, or another change is on its way. */
  busy: boolean;
  /** The last change of an agent that is in it. */
  turn: number;
}

/** `null` when the edit screen closes. */
export function showLocalEdit(id: string, shown: LocalEditShownDto | null): Promise<void> {
  return invoke<void>("show_local_edit", { id, shown });
}

/** A change by the person's own agent. With no `answer` it takes the changes in `undo` back. */
export interface LocalEditAgentChange {
  id: string;
  turn: number;
  answer: LocalEditAnswerDto | null;
  undo: number[];
}

export function onLocalEditAgent(handler: (change: LocalEditAgentChange) => void): Promise<UnlistenFn> {
  return listenIfAvailable<LocalEditAgentChange>("local-edit-agent", (event) => handler(event.payload));
}

export type LocalEditAgent = "claudeCode" | "claudeApp" | "codex";

/** The agents on this computer that open with a recording. */
export function localEditAgents(): Promise<LocalEditAgent[]> {
  return invoke<LocalEditAgent[]>("local_edit_agents");
}

/**
 * Opens the recording in an agent, with the first message written. `null`:
 * resolves with that message, to be pasted into any other agent.
 */
export function handOverLocalEdit(id: string, agent: LocalEditAgent | null, wish: string): Promise<string | null> {
  return invoke<string | null>("hand_over_local_edit", { id, agent, wish });
}

/** Saves what the cuts leave as a new recording, and resolves with its id. */
export function saveLocalEdit(id: string, cuts: EditSpan[], extras: EditExtras, title: string): Promise<string> {
  return invoke<string>("save_local_edit", { id, cuts, extras, title });
}

/** Stops whatever is being worked out or saved for this recording. */
export function cancelLocalEdit(id: string): Promise<void> {
  return invoke<void>("cancel_local_edit", { id });
}

export function onLocalEditProgress(
  handler: (payload: { id: string; progress: number }) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<{ id: string; progress: number }>("local-edit-progress", (event) => handler(event.payload));
}

export function revealLocalRecordingFile(path: string): Promise<void> {
  return invoke<void>("reveal_local_recording_file", { path });
}

/** One row of the Local library window (`list_local_library`). */
export interface LocalLibraryRowDto {
  id: string;
  stage: string;
  message: string;
  /** Moves with every processing stage; show `recordedAtMs` instead. */
  updatedAtMs: number;
  /** When the recording was made, as the viewer shows it. */
  recordedAtMs: number;
  bytes: number;
  kept: boolean;
  expiresAtMs: number | null;
  arecPath: string | null;
  videoPath: string | null;
  durationMs: number;
  title: string | null;
  preview: string | null;
  thumbnailPath: string | null;
  momentCount: number;
  /** Stop sealed the video; until then it is still growing. */
  sealed: boolean;
  origin: "agent" | "talk" | "user";
  /** A ready take whose transcript can be made again (see
   * `LocalRecordingProgressDto.transcript_retry`): offer Retry. */
  transcriptRetry?: boolean;
  /** Size of the MP4, for upload progress. */
  videoBytes?: number;
  /** The Clipy link after Upload to Clipy (official app only). */
  cloud?: LocalCloudCopyDto | null;
  /** Being uploaded to Clipy right now, from any window. */
  uploading?: boolean;
}

/** Where a Local recording lives on Clipy after Upload to Clipy (`cloud.json`). */
export interface LocalCloudCopyDto {
  publicId: string;
  url: string;
  uploadedAtMs: number;
}

/** Sent to every window when an Upload to Clipy ends. */
export interface LocalRecordingUploadedDto {
  id: string;
  cloud: LocalCloudCopyDto | null;
  error: string | null;
}

/**
 * Sends a finished Local recording to the user's Clipy library and resolves
 * with its link. The local copy stays as it is. A take uploaded before
 * resolves at once with the link it already has.
 */
export function uploadLocalRecording(id: string): Promise<LocalCloudCopyDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<LocalCloudCopyDto>("upload_local_recording", { id });
}

export function cancelLocalRecordingUpload(id: string): Promise<void> {
  if (LOCAL_EDITION) return Promise.resolve();
  return invoke<void>("cancel_local_recording_upload", { id });
}

export function onLocalRecordingUploaded(
  handler: (payload: LocalRecordingUploadedDto) => void,
): Promise<UnlistenFn> {
  if (LOCAL_EDITION) return Promise.resolve(() => {});
  return listenIfAvailable<LocalRecordingUploadedDto>("local-recording-uploaded", (event) =>
    handler(event.payload),
  );
}

export interface SavedFileDto {
  path: string;
  bytes: number;
}

export function listLocalLibrary(): Promise<LocalLibraryRowDto[]> {
  return invoke<LocalLibraryRowDto[]>("list_local_library");
}

/** A local recording whose title, whole transcript or key moments hold
 * some words of the search: `words` are their positions in the query. */
export interface LocalLibrarySearchHitDto {
  id: string;
  words: number[];
}

/** Searches every local recording's title, whole transcript and key moments
 * for the words of `query` (`search_local_library`). */
export function searchLocalLibrary(query: string): Promise<LocalLibrarySearchHitDto[]> {
  return invoke<LocalLibrarySearchHitDto[]>("search_local_library", { query });
}

/** Opens (or focuses) the Local library window, on `id` when given. */
export function showLocalLibrary(id?: string): Promise<void> {
  return invoke<void>("show_local_library", { id: id ?? null });
}

/** Save video…: `null` when the save dialog was cancelled. */
export function saveLocalRecordingVideo(id: string, name: string): Promise<SavedFileDto | null> {
  return invoke<SavedFileDto | null>("save_local_recording_video", { id, name });
}

/** Export as ZIP…: `null` when the save dialog was cancelled. */
export function exportLocalRecordingZip(id: string, name: string): Promise<SavedFileDto | null> {
  return invoke<SavedFileDto | null>("export_local_recording_zip", { id, name });
}

/** Document types Generate offers for a local recording (no Slack or email: both need a watch link). */
export const LOCAL_DOC_TYPES = ["sop", "how_to_guide", "bug_report", "qa_steps", "pr_description", "code_doc"] as const;
export type LocalDocType = (typeof LOCAL_DOC_TYPES)[number];

export interface LocalDocumentDto {
  docType: LocalDocType;
  markdown: string;
  /** Sanitized HTML; images keep their `frames/<name>.jpg` path, relative to the recording. */
  html: string;
  generatedAtMs: number;
}

/** Sends the transcript, moment captions and click labels to Clipy and saves the result beside the recording. */
export function generateLocalDocument(id: string, docType: LocalDocType): Promise<LocalDocumentDto> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<LocalDocumentDto>("generate_local_document", { id, docType });
}

export function readLocalDocuments(id: string): Promise<LocalDocumentDto[]> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<LocalDocumentDto[]>("read_local_documents", { id });
}

/** Save as Word…: `null` when the save dialog was cancelled. */
export function saveLocalDocumentDocx(id: string, docType: LocalDocType, name: string): Promise<SavedFileDto | null> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<SavedFileDto | null>("save_local_document_docx", { id, docType, name });
}

/** Opens the print dialog for this window; the page's print styles show only the document. */
export function printLocalDocument(): Promise<void> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke<void>("print_local_document");
}

/** The library window was asked to show a recording while already open. */
export function onLocalLibrarySelect(handler: (id: string) => void): Promise<UnlistenFn> {
  return listenIfAvailable<string>("local-library:select", (event) => handler(String(event.payload)));
}

/** The dictation pill (Dictate key): listening while the key is held,
 *  working between the release and the paste, `null` when hidden. */
export type DictationPillState = "listening" | "working";

export function getDictationPillState(): Promise<DictationPillState | null> {
  if (!hasTauriRuntime()) return Promise.resolve(null);
  return invoke<DictationPillState | null>("dictation_pill_state");
}

export function onDictationPillState(
  handler: (state: DictationPillState | null) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<DictationPillState | null>("dictation-pill-state", (event) =>
    handler(event.payload ?? null),
  );
}

/** Microphone level from 0 to 1, about 30 times a second while listening.
 *  Levels only: the pill never receives audio or words. */
export function onDictationPillLevel(handler: (level: number) => void): Promise<UnlistenFn> {
  return listenIfAvailable<number>("dictation-pill-level", (event) =>
    handler(Number(event.payload) || 0),
  );
}

// ─── Do and Guide ───────────────────────────────────────────────────────────
//
// Clipy carries out a task in the person's apps, or shows where to click
// (`act.rs`). The windows only show state and send answers: whether an answer
// counts is decided in Rust.

export type ActMode = "preview" | "background" | "drive" | "guide";
/** "deepSeek" is on and off by its own switch, `deepseek` in a change. */
export type ActBrain = "claude" | "codex" | "provider" | "local" | "deepSeek";
export type ActLocalApp = "ollama" | "lmStudio";

export interface ActDestination {
  kind: "claudePlan" | "codexPlan" | "provider" | "thisComputer";
  name: string;
  host: string;
  pictures: boolean;
}

export interface ActSettingsDto {
  supported: boolean;
  enabled: boolean;
  mode: ActMode;
  driveAllowed: boolean;
  brain: ActBrain;
  /** Goes on when `brain` has reached its limit; null for none. */
  backup: Exclude<ActBrain, "deepSeek"> | null;
  pictures: boolean;
  record: boolean;
  /** Asks only before paying, deleting for good and what reaches others. */
  auto: boolean;
  /** Sends every test script's result to its page on Clipy. Null in Clipy
   *  Local, which has no such page. */
  sendResults: boolean | null;
  localApp: ActLocalApp;
  localModel: string;
  /** Null: the quick one that Clipy picks. */
  claudeModel: string | null;
  codexModel: string | null;
  /** The speed Codex's own app uses, for more of the plan. */
  codexFast: boolean;
  /** A key for DeepSeek is kept. It never comes here. */
  deepseekKey: boolean;
  driver: { ready: boolean; version: string; supported: boolean };
  /** Where a task's data would go; null while the choice is not complete. */
  destination: ActDestination | null;
  problem: string | null;
  agreed: boolean;
  /** The same three for the backup. */
  backupDestination: ActDestination | null;
  backupProblem: string | null;
  backupAgreed: boolean;
  /** What the person taught it; null where it cannot be taught. */
  taught: ActTaught[] | null;
  /** The model that picks controls on this Mac. Null in a build without it. */
  controlModel: ActControlModel | null;
}

/** `said` empty: it counts for every task. */
export interface ActTaught {
  said: string;
  means: string;
}

export interface ActControlModel {
  /** False on a Mac that cannot run it: the page says what it needs. */
  runs: boolean;
  on: boolean;
  installed: boolean;
  downloading: boolean;
  /** What a stopped download left, to go on from. */
  keptBytes: number;
  sizeBytes: number;
}

export type ActSettingsChange = Partial<
  Pick<
    ActSettingsDto,
    "enabled" | "mode" | "driveAllowed" | "brain" | "backup" | "pictures" | "record" | "auto" | "localApp" | "localModel" | "claudeModel" | "codexModel" | "codexFast"
  > & { controlModel: boolean; deepseek: boolean; sendResults: boolean }
>;

export type ActInstallProgress =
  | { stage: "downloading"; received: number; total: number | null }
  | { stage: "checking" }
  | { stage: "unpacking" }
  | { stage: "done" };

export function getActSettings(): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("get_act_settings");
}

export function setActSettings(change: ActSettingsChange): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("set_act_settings", { change });
}

/** Keeps an OpenRouter key in the system's own store and turns DeepSeek on. */
export function saveDoDeepseekKey(key: string): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("save_do_deepseek_key", { key });
}

export function deleteDoDeepseekKey(): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("delete_do_deepseek_key");
}

/** Agrees to exactly the destination that was shown. */
export function agreeAct(destination: ActDestination): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("agree_act", { destination });
}

export function actTeach(taught: ActTaught): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("act_teach", { taught });
}

export function actForget(taught: ActTaught): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("act_forget", { taught });
}

export function installActDriver(): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("install_act_driver");
}

/** Downloads the model that picks controls (3.2 GB) and turns it on. */
export function downloadActControlModel(): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("download_act_control_model");
}

export function cancelActControlModelDownload(): Promise<void> {
  return invoke("cancel_act_control_model_download");
}

export function removeActControlModel(): Promise<ActSettingsDto> {
  return invoke<ActSettingsDto>("remove_act_control_model");
}

export function onActControlModelProgress(
  handler: (progress: { received: number; total: number }) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<{ received: number; total: number }>("act-control-model-progress", (event) => handler(event.payload));
}

export function onActSettingsChanged(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable("act-settings-changed", () => handler());
}

export function onActInstallProgress(handler: (progress: ActInstallProgress) => void): Promise<UnlistenFn> {
  return listenIfAvailable<ActInstallProgress>("act-driver-progress", (event) => handler(event.payload));
}

export type ActStepStatus = "running" | "done" | "failed" | "refused" | "declined" | "planned" | "waiting";

export type ActCard =
  | {
      kind: "confirm";
      id: string;
      risk: string;
      what: string;
      why: string;
      place: string | null;
      expiresAtMs: number;
      totalMs: number;
    }
  | { kind: "paused"; byPerson: boolean }
  /** `at` of `of`: the step of a tutorial. */
  | { kind: "step"; n: number; text: string; at: number | null; of: number | null }
  | {
      kind: "ended";
      how: "done" | "question" | "limit" | "stopped" | "failed" | "lost" | "someFailed" | "taught" | "notTaught";
      summary: string;
      steps: Array<{ n: number; label: string; status: ActStepStatus }>;
      recording: boolean;
      guide: boolean;
      /** That the backup went on, when it did. */
      note: string | null;
      /** It failed at a usage limit that is over then. */
      againAtMs: number | null;
      /** Whether it can be saved to repeat, or why not. */
      saving: "no" | "offer" | { cannot: ActUnsaveable };
      /** A saved task that did not fit any more: an AI can do the rest. */
      finish: boolean;
      /** A test script: what came of each step. Empty for a task. */
      script: Array<{ n: number; step: string; outcome: ActStepOutcome; note: string | null }>;
      /** Whether its result can go to its page on Clipy, or goes there by
       *  itself. */
      sending: "no" | "offer" | "always";
    };

export type ActStepOutcome = "passed" | "failed" | "needs_person" | "not_run";

export type ActUnsaveable = "place" | "drag" | "text" | "address" | "dial" | "long" | "nothing" | "unfinished" | "other";

/** What the window of a saved task asks for: its name, or the texts it needs. */
export type ActTaskForm =
  | { kind: "save"; name: string; texts: Array<{ field: string; text: string; secret: boolean }> }
  | { kind: "fill"; id: string; name: string; fields: string[] };

export interface SavedTasksDto {
  tasks: Array<{ id: string; name: string; steps: number; asks: string[] }>;
  /** The last task, while it can still be saved. */
  last: string | null;
}

export interface ActUi {
  phase: "listening" | "hearing" | "thinking" | "working" | "paused" | "done" | "failed" | "stopped";
  mode: ActMode | null;
  task: string;
  line: string;
  /** Do mode: no key is held, and a pause starts the task. */
  handsFree: boolean;
  recording: "window" | "display" | null;
  card: ActCard | null;
}

export interface ActBounds {
  x: number;
  y: number;
  w: number;
  h: number;
}

export type ActShape =
  | { kind: "point"; x: number; y: number; bounds?: ActBounds | null; label?: string | null }
  | { kind: "circle"; x: number; y: number; r: number; label?: string | null }
  | { kind: "arrow"; x1: number; y1: number; x2: number; y2: number; label?: string | null }
  | { kind: "highlight"; x: number; y: number; w: number; h: number; label?: string | null }
  | { kind: "clear" };

/** In the marks window's own pixels. */
export interface ActMarks {
  target: ActBounds | null;
  shapes: ActShape[];
}

export function getActUi(): Promise<ActUi | null> {
  return invoke<ActUi | null>("act_ui_state");
}

export function onActUi(handler: (ui: ActUi | null) => void): Promise<UnlistenFn> {
  return listenIfAvailable<ActUi | null>("act-ui", (event) => handler(event.payload));
}

export function onActLevel(handler: (level: number) => void): Promise<UnlistenFn> {
  return listenIfAvailable<number>("act-level", (event) => handler(Number(event.payload) || 0));
}

export function getActMarks(): Promise<ActMarks> {
  return invoke<ActMarks>("act_marks_state");
}

export function onActMarks(handler: (marks: ActMarks) => void): Promise<UnlistenFn> {
  return listenIfAvailable<ActMarks>("act-marks", (event) => handler(event.payload));
}

export function actCardHeight(height: number): Promise<void> {
  return invoke<void>("act_card_height", { height });
}

export function actAnswer(id: string, allow: boolean): Promise<void> {
  return invoke<void>("act_answer", { id, allow });
}

export function actContinue(): Promise<void> {
  return invoke<void>("act_continue");
}

export function actStop(): Promise<void> {
  return invoke<void>("act_stop");
}

export function actDismiss(): Promise<void> {
  return invoke<void>("act_dismiss");
}

/** Opens the finished task in the Local viewer, or in the library, where
 *  Generate writes a how-to guide from it. */
export function actOpenRun(guide: boolean): Promise<void> {
  return invoke<void>("act_open_run", { guide });
}

/** Sends the result of the test script that ended last to its page on Clipy.
 *  `open`: and shows that page. */
export function actSendResult(open: boolean): Promise<void> {
  return invoke<void>("act_send_result", { open });
}

/** What to put in the box as it opens: the name of a saved script. */
export function actBoxWords(): Promise<string | null> {
  return invoke<string | null>("act_box_words");
}

export function actCloseBox(): Promise<void> {
  return invoke<void>("act_close_box");
}

/** What a pasted text is as a test script, or null when it is one task. */
export interface ActScriptRead {
  steps: number;
  /** How many say what has to be so after them. */
  checks: number;
  /** More steps than can be run. */
  tooLong: boolean;
  /** A made-up password stands in it. */
  hasPassword: boolean;
  /** It signs in as somebody that no login is saved for. */
  unknownLogin: string | null;
}

export function actReadScript(text: string): Promise<ActScriptRead | null> {
  return invoke<ActScriptRead | null>("act_read_script", { text });
}

export function actBoxHeight(height: number): Promise<void> {
  return invoke<void>("act_box_height", { height });
}

export function actRunTyped(task: string): Promise<void> {
  return invoke<void>("act_run_typed", { task });
}

export function actOpenSettings(): Promise<void> {
  return invoke<void>("act_open_settings");
}

// Saved tasks (`act/saved.rs`): files on this computer, done again without AI.

/** A login for test scripts. Its password never comes back to a window. */
export interface DoLogin {
  id: string;
  name: string;
  place: string;
  username: string;
}

export function getDoLogins(): Promise<DoLogin[]> {
  return invoke<DoLogin[]>("get_do_logins");
}

export function saveDoLogin(login: Omit<DoLogin, "id"> & { password: string }): Promise<DoLogin[]> {
  return invoke<DoLogin[]>("save_do_login", login);
}

export function deleteDoLogin(id: string): Promise<DoLogin[]> {
  return invoke<DoLogin[]>("delete_do_login", { id });
}

export function getSavedTasks(): Promise<SavedTasksDto> {
  return invoke<SavedTasksDto>("get_saved_tasks");
}

export function runSavedTask(id: string): Promise<void> {
  return invoke<void>("run_saved_task", { id });
}

export function renameSavedTask(id: string, name: string): Promise<SavedTasksDto> {
  return invoke<SavedTasksDto>("rename_saved_task", { id, name });
}

export function deleteSavedTask(id: string): Promise<SavedTasksDto> {
  return invoke<SavedTasksDto>("delete_saved_task", { id });
}

/** Opens the window that names the last task. */
export function actTaskName(): Promise<void> {
  return invoke<void>("act_task_name");
}

/** `texts`: the text to keep, or null to ask for it each time. */
export function actTaskSave(name: string, texts: Array<string | null>): Promise<void> {
  return invoke<void>("act_task_save", { name, texts });
}

export function actTaskFill(texts: string[]): Promise<void> {
  return invoke<void>("act_task_fill", { texts });
}

export function actTaskClose(): Promise<void> {
  return invoke<void>("act_task_close");
}

export function actFinishWithAi(): Promise<void> {
  return invoke<void>("act_finish_with_ai");
}

export function getActTaskForm(): Promise<ActTaskForm | null> {
  return invoke<ActTaskForm | null>("act_task_form");
}

export function onActTaskForm(handler: (form: ActTaskForm) => void): Promise<UnlistenFn> {
  return listenIfAvailable<ActTaskForm>("act-task-form", (event) => handler(event.payload));
}

/** A tutorial or a recording to be guided through (`act/guide.rs`). */
export interface ActGuideOffer {
  kind: "recording" | "youtube" | "clipy";
  title: string | null;
  link: string | null;
  destination: ActDestination | null;
  /** Gets the words too when the first is at its limit. */
  backup: ActDestination | null;
  /** yt-dlp has to be downloaded first. */
  download: boolean;
}

/** `text`: what is in the field. Null: what the box was opened with. */
export function actGuideOffer(text: string | null): Promise<ActGuideOffer | null> {
  return invoke<ActGuideOffer | null>("act_guide_offer", { text });
}

/** Opens the box for a recording on this computer. */
export function actGuideRecording(id: string): Promise<void> {
  return invoke<void>("act_guide_recording", { id });
}

export function actStartGuide(text: string | null): Promise<void> {
  return invoke<void>("act_start_guide", { text });
}

export function actBack(): Promise<void> {
  return invoke<void>("act_back");
}

export function onActBoxOpened(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable("act-box-opened", () => handler());
}

// ─── Full Settings window ────────────────────────────────────────────────────
//
// The Settings window (`#settings`, `routes/SettingsWindow.tsx`) shows the
// same `SettingsSheet` as the popover. The popover's Home keeps owning the
// settings: it sends the window what the sheet shows, and the window sends
// back each change as a call to one of the sheet's handlers, which Home runs
// exactly as if the sheet in the popover had been used. Events, not shared
// state, so neither side reimplements the other's settings logic.

/** Opens the Settings window, or brings it forward on `tab`. Refused while a
 *  recording is in progress, like every window that comes forward. */
export function showSettingsWindow(tab?: string | null): Promise<void> {
  return invoke<void>("show_settings_window", { tab: tab ?? null });
}

/** What "Report a problem" can say about the app, its log already cleaned. */
export function getProblemReportFacts(): Promise<ReportFactsDto> {
  return invoke<ReportFactsDto>("problem_report_facts");
}

/** Sends `body` as it is. Rejects with a code (`send_problem_report` in Rust). */
export function sendProblemReport(body: string, withAccount: boolean): Promise<{ acknowledgedTo: string | null }> {
  if (LOCAL_EDITION) return cloudOnly();
  return invoke("send_problem_report", { body, withAccount });
}

/** One handler call from the window: `name` is a sheet handler prop. */
export interface SettingsWindowCallDto {
  id: string;
  name: string;
  args: unknown[];
}

export interface SettingsWindowReplyDto {
  id: string;
  error: string | null;
}

/** What the window shows; `data` is null while Home has nothing to show. */
export interface SettingsWindowStateDto {
  data: Record<string, unknown> | null;
}

/** Sent through the event plugin directly, so test setups that mock only
 *  `listen` keep working. */
function emitEvent(event: string, payload: unknown): Promise<void> {
  if (!hasTauriRuntime()) return Promise.resolve();
  return invoke<void>("plugin:event|emit", { event, payload });
}

/** Home: the window opened (or asks again) and wants the current state. */
export function onSettingsWindowHello(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>("settings-window:hello", () => handler());
}

/** Home: the window used a control. */
export function onSettingsWindowCall(handler: (call: SettingsWindowCallDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<SettingsWindowCallDto>("settings-window:call", (event) => handler(event.payload));
}

/** Home: what the window should show now. */
export function publishSettingsWindowState(state: SettingsWindowStateDto): Promise<void> {
  return emitEvent("settings-window:state", state);
}

/** Home: how a call from the window ended. */
export function replySettingsWindowCall(reply: SettingsWindowReplyDto): Promise<void> {
  return emitEvent("settings-window:reply", reply);
}

/** Window: ask Home for the current state. */
export function helloSettingsHost(): Promise<void> {
  return emitEvent("settings-window:hello", null);
}

/** Window: it is closing, so Home should save what it holds. */
export function byeSettingsHost(): Promise<void> {
  return emitEvent("settings-window:bye", null);
}

/** Home: the window is closing. */
export function onSettingsWindowBye(handler: () => void): Promise<UnlistenFn> {
  return listenIfAvailable<null>("settings-window:bye", () => handler());
}

/** Window: run one of the sheet's handlers in Home. */
export function callSettingsHost(call: SettingsWindowCallDto): Promise<void> {
  return emitEvent("settings-window:call", call);
}

export function onSettingsWindowState(handler: (state: SettingsWindowStateDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<SettingsWindowStateDto>("settings-window:state", (event) => handler(event.payload));
}

export function onSettingsWindowReply(handler: (reply: SettingsWindowReplyDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<SettingsWindowReplyDto>("settings-window:reply", (event) => handler(event.payload));
}

/** Window: Rust asks it to show a tab (the window was already open). */
export function onSettingsWindowTab(handler: (tab: string) => void): Promise<UnlistenFn> {
  return listenIfAvailable<string>("settings-window:tab", (event) => handler(String(event.payload)));
}

// ---------------------------------------------------------------------------
// Meeting notes (src-tauri/src/meetings). A local recording that captured the
// call (system audio) with meeting notes on gets a transcript of who said
// what and notes written by the user's own model provider.
// ---------------------------------------------------------------------------

export interface MeetingSpeakerDto {
  id: string;
  name?: string;
  suggestedName?: string;
  isSelf: boolean;
}

export interface MeetingUtteranceDto {
  startMs: number;
  endMs: number;
  speaker: string;
  text: string;
}

export interface MeetingActionItemDto {
  owner?: string;
  task: string;
  due?: string;
  done: boolean;
}

export interface MeetingSourceDto {
  line: number;
  startMs: number;
  endMs: number;
  first: number;
  last: number;
}

export interface MeetingNotesDto {
  markdown: string;
  title?: string;
  decisions: string[];
  actionItems: MeetingActionItemDto[];
  sources: MeetingSourceDto[];
  writtenBy: string;
  writtenAtMs: number;
}

export type MeetingNotesState =
  | { state: "none" }
  | { state: "writing" }
  | { state: "ready" }
  | { state: "failed"; message: string };

export interface MeetingDocDto {
  version: number;
  title?: string;
  app?: string;
  durationMs: number;
  speakers: MeetingSpeakerDto[];
  utterances: MeetingUtteranceDto[];
  echoDropped: number;
  voicesSplit: boolean;
  notes?: MeetingNotesDto;
  notesState: MeetingNotesState;
}

export interface MeetingStatusDto {
  /** `transcribing`, `voices`, `writing`, `ready` or `failed`. */
  stage: string;
  message: string;
}

export interface MeetingNoteLineDto {
  text: string;
  action: number | null;
  done: boolean;
}

export interface MeetingDto {
  meeting: MeetingDocDto | null;
  status: MeetingStatusDto | null;
  /** The notes' lines in order; `meeting.notes.sources[].line` indexes this.
   * `action` is the line's index among the action items (what
   * `setMeetingActionDone` takes), decided on the Rust side only. */
  noteLines: MeetingNoteLineDto[];
  /** True while the meeting is being worked on or waits its turn. */
  running: boolean;
  notesPath: string | null;
}

export interface MeetingSettingsDto {
  supported: boolean;
  enabled: boolean;
  offerOnCall: boolean;
  voices: { installed: boolean; downloading: boolean; sizeBytes: number; error: string | null } | null;
  transcriptionModel: string | null;
  notesWriter: string | null;
  notesWriterProblem: string | null;
}

export interface MeetingOfferDto {
  appKey: string;
  appName: string;
  browser: boolean;
}

export function getMeetingSettings(): Promise<MeetingSettingsDto> {
  return invoke<MeetingSettingsDto>("get_meeting_settings");
}

export function setMeetingSettings(enabled: boolean, offerOnCall: boolean): Promise<MeetingSettingsDto> {
  return invoke<MeetingSettingsDto>("set_meeting_settings", { enabled, offerOnCall });
}

export function getMeeting(id: string): Promise<MeetingDto | null> {
  return invoke<MeetingDto | null>("get_meeting", { id });
}

export function renameMeetingSpeaker(id: string, speaker: string, name: string): Promise<MeetingDto | null> {
  return invoke<MeetingDto | null>("rename_meeting_speaker", { id, speaker, name });
}

export function setMeetingActionDone(id: string, index: number, done: boolean): Promise<MeetingDto | null> {
  return invoke<MeetingDto | null>("set_meeting_action_done", { id, index, done });
}

/** Writes the notes again; `transcript` also redoes the transcript. */
export function redoMeeting(id: string, transcript: boolean): Promise<void> {
  return invoke<void>("redo_meeting", { id, transcript });
}

export function meetingMarkdown(id: string): Promise<string> {
  return invoke<string>("meeting_markdown", { id });
}

export function getMeetingOffer(): Promise<MeetingOfferDto | null> {
  return invoke<MeetingOfferDto | null>("get_meeting_offer");
}

export function answerMeetingOffer(record: boolean): Promise<void> {
  return invoke<void>("answer_meeting_offer", { record });
}

/** The payload is the recording id whose meeting changed. */
export function onMeetingUpdated(handler: (id: string) => void): Promise<UnlistenFn> {
  return listenIfAvailable<string>("meeting-updated", (event) => handler(event.payload));
}

export function onMeetingOffer(handler: (offer: MeetingOfferDto | null) => void): Promise<UnlistenFn> {
  return listenIfAvailable<MeetingOfferDto | null>("meeting-offer", (event) => handler(event.payload));
}

export function onMeetingVoicesProgress(
  handler: (progress: { fraction: number; state: "downloading" | "installed" | "failed" }) => void,
): Promise<UnlistenFn> {
  return listenIfAvailable<{ fraction: number; state: "downloading" | "installed" | "failed" }>(
    "meeting-voices-progress",
    (event) => handler(event.payload),
  );
}

// --- Where recordings are saved (`recordings_location.rs`) ---------------

/** A drive offered for recordings. */
export interface RecordingsVolumeDto {
  /** "Local Disk (C:)", "Data (D:)", "Macintosh HD". */
  name: string;
  /** The drive or mount point. */
  mount: string;
  /** The folder picking this drive saves to; null for the drive that holds
   *  Clipy's own folder (picking it goes back to the default). */
  folder: string | null;
  freeBytes: number;
  totalBytes: number;
  /** New recordings go to this drive now. */
  current: boolean;
  /** Holds Clipy's own folder. */
  holdsDefault: boolean;
}

export interface RecordingsLocationDto {
  /** The folder new recordings go to. */
  path: string;
  /** Clipy's own folder, not one the user chose. */
  isDefault: boolean;
  freeBytes: number | null;
  /** What a recording needs free to start. */
  needsBytes: number;
  volumes: RecordingsVolumeDto[];
}

export function getRecordingsLocation(): Promise<RecordingsLocationDto> {
  return invoke<RecordingsLocationDto>("get_recordings_location");
}

/** `null` goes back to Clipy's own folder. */
export function setRecordingsLocation(path: string | null): Promise<RecordingsLocationDto> {
  return invoke<RecordingsLocationDto>("set_recordings_location", { path });
}

export function openRecordingsLocation(): Promise<void> {
  return invoke<void>("open_recordings_location");
}

// ── In-app tips (`src-tauri/src/tips.rs`) ────────────────────────────────

/** One tip card. Keys are `TalkKey` store names ("option", "right_shift", "off"). */
export interface TipDto {
  seq: number;
  id: string;
  platform: "mac" | "windows" | "linux";
  showKey: string;
  dictateKey: string;
  doKey: string;
  /** The key a talk tip names: the key of the take that raised a hands-free tip, else the show key. */
  talkKey: string;
  /** Whether key + Space starts hands-free for `talkKey`. */
  spaceHandsFree: boolean;
  index: number;
  total: number;
  preview: boolean;
  /** The card's extra button: "openShortcuts", "openDictionary", "openClipboard", "getLanguages" or "openLibrary". */
  action: string | null;
  /** doLanguages: the language ("hi") and the size of the model that knows it. */
  language: string | null;
  sizeMb: number | null;
}

export interface TipsSettingsDto {
  enabled: boolean;
  seen: string[];
  all: string[];
}

export function getTip(): Promise<TipDto | null> {
  return invoke<TipDto | null>("get_tip");
}

export function onTipShow(handler: (tip: TipDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<TipDto>("tip-show", (event) => handler(event.payload));
}

export function dismissTip(seq: number): Promise<void> {
  return invoke<void>("dismiss_tip", { seq });
}

export function runTipAction(seq: number): Promise<void> {
  return invoke<void>("tip_action", { seq });
}

export function setTipHeight(seq: number, height: number): Promise<void> {
  return invoke<void>("set_tip_height", { seq, height });
}

export function getTipsSettings(): Promise<TipsSettingsDto> {
  return invoke<TipsSettingsDto>("get_tips_settings");
}

export function setTipsEnabled(enabled: boolean): Promise<TipsSettingsDto> {
  return invoke<TipsSettingsDto>("set_tips_enabled", { enabled });
}

export function resetTips(): Promise<TipsSettingsDto> {
  return invoke<TipsSettingsDto>("reset_tips");
}

/** Opens the clipboard history picker (leaves it open if it already is). */
export function openClipboardHistory(): Promise<void> {
  return invoke<void>("open_clipboard_history");
}

export function previewTip(id: string): Promise<void> {
  return invoke<void>("preview_tip", { id });
}

export function onTipsSettingsChanged(handler: (settings: TipsSettingsDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<TipsSettingsDto>("tips-settings-changed", (event) => handler(event.payload));
}

// ── Start over as a new user (`src-tauri/src/fresh_reset.rs`) ─────────────

export interface FreshResetInfoDto {
  recordingsFolder: string | null;
  blocked: boolean;
}

export function getFreshResetInfo(): Promise<FreshResetInfoDto> {
  return invoke<FreshResetInfoDto>("get_fresh_reset_info");
}

export function resetToFreshInstall(): Promise<void> {
  return invoke<void>("reset_to_fresh_install");
}

// ── Setup's permission guide (`src-tauri/src/permission_guide.rs`) ───────

/** What the helper over the system's settings asks for. */
export interface PermissionGuideDto {
  permission: DesktopPermission;
  /** Drag the app into the list, rather than flip its switch. */
  draggable: boolean;
  /** The app as the settings list names it ("Clipy", "Clipy Beta"). */
  app: string;
}

/**
 * Opens the permission's settings page with the helper docked to it, flying
 * out of `from` (the pressed row, in this page's pixels). False where there is
 * no helper (Linux, a bare dev build): ask the ordinary way instead.
 */
export function openPermissionGuide(permission: DesktopPermission, from: DOMRect | null): Promise<boolean> {
  const row = from && { x: from.x, y: from.y, width: from.width, height: from.height };
  return invoke<boolean>("open_permission_guide", { permission, from: row });
}

export function getPermissionGuide(): Promise<PermissionGuideDto | null> {
  return invoke<PermissionGuideDto | null>("get_permission_guide");
}

export function closePermissionGuide(): Promise<void> {
  return invoke<void>("close_permission_guide");
}

/** macOS: starts dragging Clipy itself out of the helper, while the button is down. */
export function dragAppToSettings(): Promise<boolean> {
  return invoke<boolean>("drag_app_to_settings");
}

export function onPermissionGuideShow(handler: (guide: PermissionGuideDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<PermissionGuideDto>("permission-guide-show", (event) => handler(event.payload));
}

/** The drag out of the helper ended; true when the settings took it. */
export function onAppDropped(handler: (accepted: boolean) => void): Promise<UnlistenFn> {
  return listenIfAvailable<boolean>("permission-guide-dropped", (event) => handler(event.payload));
}

/** Setup: which permission the helper is out for, or null once it is away. */
export function onPermissionGuideState(handler: (permission: DesktopPermission | null) => void): Promise<UnlistenFn> {
  return listenIfAvailable<DesktopPermission | null>("permission-guide-state", (event) => handler(event.payload));
}

// ── Setup's hands-on lesson (`src-tauri/src/talk_practice.rs`) ───────────

export type TalkLesson = "show" | "dictate";

export interface TalkPracticeDto {
  /** The step the take was made in, which may be gone by the time it ends. */
  lesson: TalkLesson;
  /** "idle": the take ended with nothing (let go at once, or Esc). */
  state: "listening" | "working" | "done" | "failed" | "idle";
  /** What was heard; null when nothing was. */
  words: string | null;
  pointed: boolean;
  reason: string | null;
}

/** While a lesson is set, a take with its key ends here instead of being pasted. */
export function setTalkPractice(kind: TalkLesson | null): Promise<void> {
  return invoke<void>("set_talk_practice", { kind });
}

export function onTalkPractice(handler: (practice: TalkPracticeDto) => void): Promise<UnlistenFn> {
  return listenIfAvailable<TalkPracticeDto>("talk-practice", (event) => handler(event.payload));
}
