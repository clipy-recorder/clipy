import { expect, it } from "vitest";
import { resolveAudioOptions } from "./micSelection";

it("falls back while the preferred mic is unplugged and restores it on reconnect", () => {
  const saved = { includeSystemAudio: true, includeMic: true, micDeviceId: "usb", reduceNoise: true };
  const builtin = { id: "builtin", name: "Built-in mic", is_default: true };
  const usb = { id: "usb", name: "USB mic", is_default: false };

  expect(resolveAudioOptions(saved, [builtin])).toEqual({ ...saved, micDeviceId: null });
  expect(saved.micDeviceId).toBe("usb");
  expect(resolveAudioOptions(saved, [builtin, usb]).micDeviceId).toBe("usb");
});
