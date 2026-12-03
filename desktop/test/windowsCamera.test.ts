import { describe, expect, it } from "vitest";
import { nativeCameraId, type CameraDevice } from "../src/lib/windowsCamera";

// Media Foundation symbolic links, as MFEnumDeviceSources reports them.
const integratedMf: CameraDevice = {
  id: "\\\\?\\usb#vid_04f2&pid_b6dd&mi_00#6&1a2b3c&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\\global",
  name: "Integrated Camera",
};
const logitechMf: CameraDevice = {
  id: "\\\\?\\usb#vid_046d&pid_085e&mi_00#7&2b3c4d&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\\global",
  name: "Logitech BRIO",
};

// What the webview lists: opaque ids, labels with Chromium's USB ids.
const integrated: CameraDevice = { id: "browser-integrated", name: "Integrated Camera (04f2:b6dd)" };
const logitech: CameraDevice = { id: "browser-logitech", name: "Logitech BRIO (046d:085e)" };
// Chromium also lists DirectShow-only cameras, which Media Foundation does not.
const obs: CameraDevice = { id: "browser-obs", name: "OBS Virtual Camera" };

describe("nativeCameraId", () => {
  it("maps the only camera on both sides to its Media Foundation id, whatever each side calls it", () => {
    expect(nativeCameraId("browser-x", [{ id: "browser-x", name: "USB Video Device" }], [integratedMf])).toBe(integratedMf.id);
    expect(nativeCameraId("browser-x", [], [integratedMf])).toBe(integratedMf.id);
  });

  it("does not map a camera Media Foundation cannot open to the only camera it can", () => {
    // The webview lists a DirectShow-only virtual camera next to the built-in
    // one; Media Foundation lists only the built-in one. Picking the virtual
    // camera must not record from the built-in camera.
    expect(nativeCameraId(obs.id, [integrated, obs], [integratedMf])).toBeNull();
  });

  it("still finds the Media Foundation camera when a DirectShow-only camera is listed beside it", () => {
    expect(nativeCameraId(integrated.id, [integrated, obs], [integratedMf])).toBe(integratedMf.id);
    // By its label when Chromium shows no USB ids.
    const unlabelled = { id: "browser-integrated", name: "Integrated Camera" };
    expect(nativeCameraId(unlabelled.id, [unlabelled, obs], [integratedMf])).toBe(integratedMf.id);
  });

  it("returns null for a camera the webview no longer lists when it lists several", () => {
    expect(nativeCameraId("browser-unplugged", [integrated, obs], [integratedMf])).toBeNull();
  });

  it("matches by USB vendor and product ids when Media Foundation lists several cameras", () => {
    const browser = [integrated, logitech];
    const native = [logitechMf, integratedMf];
    expect(nativeCameraId(integrated.id, browser, native)).toBe(integratedMf.id);
    expect(nativeCameraId(logitech.id, browser, native)).toBe(logitechMf.id);
  });

  it("returns null when two Media Foundation cameras carry the same label and no USB ids tell them apart", () => {
    const browser = [{ id: "browser-a", name: "USB Camera" }, { id: "browser-b", name: "USB Camera" }];
    const native = [
      { id: "mf-a", name: "USB Camera" },
      { id: "mf-b", name: "USB Camera" },
    ];
    expect(nativeCameraId("browser-a", browser, native)).toBeNull();
  });
});
