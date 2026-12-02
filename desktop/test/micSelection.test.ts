import { describe, expect, it } from "vitest";
import type { AudioOptionsDto } from "../src/lib/bridge";
import englishDesktop from "../src/vendor/i18n/messages/en/desktop.json";
import {
  audioSetupSignature,
  decidePreStartMic,
  disconnectedMicDeviceId,
  micDeviceIdForCheck,
  resolveAudioOptions,
} from "../src/lib/micSelection";

const usb = { id: "usb", name: "Desk mic", is_default: false };
const builtin = { id: "built-in", name: "Built-in mic", is_default: true };
const preferred: AudioOptionsDto = Object.freeze({
  includeSystemAudio: true, includeMic: true, micDeviceId: usb.id, reduceNoise: true,
});

describe("microphone selection", () => {
  it("falls back for one take and restores the saved device when reconnected", () => {
    // Even a device with the same name has to match the saved id.
    const unplugged = [{ ...usb, id: "other" }, builtin];
    expect(resolveAudioOptions(preferred, unplugged)).toEqual({ ...preferred, micDeviceId: null });
    expect(disconnectedMicDeviceId(preferred, unplugged)).toBe("usb");
    expect(micDeviceIdForCheck(preferred, unplugged)).toBe("built-in");

    const reconnected = [builtin, usb];
    expect(resolveAudioOptions(preferred, reconnected)).toEqual(preferred);
    expect(disconnectedMicDeviceId(preferred, reconnected)).toBeNull();
    expect(micDeviceIdForCheck(preferred, reconnected)).toBe("usb");
  });

  it("records with the system default and names the device for a signal check", () => {
    const automatic = { ...preferred, micDeviceId: null };
    expect(resolveAudioOptions(automatic, [usb, builtin])).toEqual(automatic);
    expect(disconnectedMicDeviceId(automatic, [usb, builtin])).toBeNull();
    expect(micDeviceIdForCheck(automatic, [usb, builtin])).toBe("built-in");
    expect(micDeviceIdForCheck(automatic, [usb])).toBe("usb");
    expect(micDeviceIdForCheck(automatic, [])).toBeNull();
  });

  it("muting the mic clears the recording and signal check device", () => {
    const muted = { ...preferred, includeMic: false };
    expect(resolveAudioOptions(muted, [usb])).toEqual({ ...muted, micDeviceId: null });
    expect(micDeviceIdForCheck(muted, [usb])).toBeNull();
    expect(disconnectedMicDeviceId(muted, [])).toBeNull();
  });
});

describe("pre-start microphone confirmation", () => {
  const automatic: AudioOptionsDto = Object.freeze({
    includeSystemAudio: true,
    includeMic: true,
    micDeviceId: null,
    reduceNoise: false,
  });

  it("starts immediately when a working microphone is available", () => {
    expect(
      decidePreStartMic({
        options: preferred,
        devices: [builtin, usb],
        micPermission: "granted",
        rememberedSignature: null,
      }),
    ).toMatchObject({ kind: "start", audioOptions: preferred });

    expect(
      decidePreStartMic({
        options: automatic,
        devices: [builtin],
        micPermission: "notNeeded",
        rememberedSignature: null,
      }),
    ).toMatchObject({ kind: "start", audioOptions: automatic });
  });

  it("prompts with distinct reasons for off, permissionDenied, noDevice, and deviceUnavailable", () => {
    const off = decidePreStartMic({
      options: { ...automatic, includeMic: false },
      devices: [builtin],
      micPermission: "denied",
      rememberedSignature: null,
    });
    expect(off).toMatchObject({ kind: "prompt", reason: "off", unavailableDeviceId: null });

    const denied = decidePreStartMic({
      options: automatic,
      devices: [builtin],
      micPermission: "denied",
      rememberedSignature: null,
    });
    expect(denied).toMatchObject({ kind: "prompt", reason: "permissionDenied", unavailableDeviceId: null });

    const noDevice = decidePreStartMic({
      options: automatic,
      devices: [],
      micPermission: "granted",
      rememberedSignature: null,
    });
    expect(noDevice).toMatchObject({ kind: "prompt", reason: "noDevice", unavailableDeviceId: null });

    const unavailable = decidePreStartMic({
      options: preferred,
      devices: [builtin],
      micPermission: "granted",
      rememberedSignature: null,
    });
    expect(unavailable).toMatchObject({
      kind: "prompt",
      reason: "deviceUnavailable",
      unavailableDeviceId: "usb",
    });
  });

  it("remembers 'Start without microphone' until the audio setup changes", () => {
    const muted = { ...automatic, includeMic: false };
    const first = decidePreStartMic({
      options: muted,
      devices: [builtin],
      micPermission: "granted",
      rememberedSignature: null,
    });
    expect(first.kind).toBe("prompt");

    // Same audio setup: starts without prompting again.
    const second = decidePreStartMic({
      options: muted,
      devices: [builtin],
      micPermission: "granted",
      rememberedSignature: first.signature,
    });
    expect(second).toMatchObject({
      kind: "start",
      audioOptions: { ...muted, includeMic: false, micDeviceId: null },
    });

    // Selected-but-missing device remembered: starts without mic while setup is unchanged.
    const missingFirst = decidePreStartMic({
      options: preferred,
      devices: [builtin],
      micPermission: "granted",
      rememberedSignature: null,
    });
    expect(missingFirst.kind).toBe("prompt");
    const missingSecond = decidePreStartMic({
      options: preferred,
      devices: [builtin],
      micPermission: "granted",
      rememberedSignature: missingFirst.signature,
    });
    expect(missingSecond).toMatchObject({
      kind: "start",
      audioOptions: { ...preferred, includeMic: false, micDeviceId: null },
    });

    // Reset cases: device list, mic toggle, preferred device, or permission changes.
    const baseSig = audioSetupSignature(muted, [builtin], "granted");
    expect(audioSetupSignature(muted, [builtin, usb], "granted")).not.toBe(baseSig);
    expect(audioSetupSignature({ ...muted, includeMic: true }, [builtin], "granted")).not.toBe(baseSig);
    expect(audioSetupSignature(muted, [builtin], "denied")).not.toBe(baseSig);
    expect(audioSetupSignature(preferred, [builtin], "granted")).not.toBe(
      audioSetupSignature({ ...preferred, micDeviceId: "other" }, [builtin], "granted"),
    );

    // If a different device is plugged in while remembered, it prompts again.
    const afterDeviceChange = decidePreStartMic({
      options: preferred,
      devices: [builtin, { id: "other", name: "Other", is_default: false }],
      micPermission: "granted",
      rememberedSignature: missingFirst.signature,
    });
    expect(afterDeviceChange).toMatchObject({ kind: "prompt", reason: "deviceUnavailable" });
  });

  it("exposes prompt button and reason translations in desktop.json", () => {
    const prompt = englishDesktop.home.micPrompt;
    expect(prompt.startWithoutMic).toBeTruthy();
    expect(prompt.chooseMic).toBeTruthy();
    expect(prompt.cancel).toBeTruthy();
    expect(prompt.reasons.off).toBeTruthy();
    expect(prompt.reasons.permissionDenied).toBeTruthy();
    expect(prompt.reasons.noDevice).toBeTruthy();
    expect(prompt.reasons.deviceUnavailable).toContain("{name}");
  });
});
