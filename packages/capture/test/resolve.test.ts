import { describe, expect, it } from "vitest";
import { resolveLinux, resolveMac, resolveWindows } from "../src/capture.js";
import { SCREEN_RECORDING_HINT } from "../src/check.js";
import type { Runner, RunResult } from "../src/proc.js";
import type { PointerSampler } from "../src/sidecar.js";
import type { ScreenInfo } from "../src/sources.js";
import { FAKE_FFMPEG } from "./fakeTools.js";

/**
 * The per-OS source resolvers turn `options.source` and `options.microphone`
 * into an ffmpeg plan. They take the command runner, so these tests answer
 * what ffmpeg, xrandr and PowerShell would print and run on any OS.
 */

const base = { fps: 30, encoder: "libx264" as const, output: "/tmp/out.mp4" };

function sampler(screens: ScreenInfo[] = []): PointerSampler {
  return { screens: () => screens, ready: Promise.resolve(), stop: async () => ({ samples: [], warnings: [] }) };
}

/** Answers by command name or by text in the command line; anything else "is not installed" (status null). */
function fakeRunner(answers: Record<string, Partial<RunResult>>, calls: string[] = []): Runner {
  return async (cmd, args) => {
    const line = `${cmd} ${args.join(" ")}`;
    calls.push(line);
    const key = Object.keys(answers).find((k) => cmd.endsWith(k) || line.includes(k));
    if (!key) return { status: null, stdout: "", stderr: "" };
    return { status: 0, stdout: "", stderr: "", ...answers[key] };
  };
}

describe("resolveMac", () => {
  const env = { ...process.env, CLIPY_FFMPEG: FAKE_FFMPEG, PATH: process.env.PATH };
  const AVFOUNDATION = [
    "[AVFoundation indev @ 0x1] AVFoundation video devices:",
    "[AVFoundation indev @ 0x1] [0] FaceTime HD Camera",
    "[AVFoundation indev @ 0x1] [1] Capture screen 0",
    "[AVFoundation indev @ 0x1] [2] Capture screen 1",
    "[AVFoundation indev @ 0x1] AVFoundation audio devices:",
    "[AVFoundation indev @ 0x1] [0] MacBook Pro Microphone",
    "[AVFoundation indev @ 0x1] [1] ZoomAudioDevice",
    ": Input/output error",
  ].join("\n");
  const screens: ScreenInfo[] = [
    { name: "Built-in", x: 0, y: 0, width: 1440, height: 900, primary: true },
    { name: "External", x: 1440, y: 0, width: 2560, height: 1440 },
  ];
  const run = fakeRunner({ ffmpeg: { status: 1, stderr: AVFOUNDATION } });

  it("records the avfoundation device of the display asked for, and reports that display's geometry", async () => {
    const r = await resolveMac({ source: "display:1", outPath: "x.mp4" }, base, sampler(screens), env, run);
    expect(r.plans).toEqual([{ plan: { ...base, video: { backend: "avfoundation", device: "2" } }, label: "avfoundation" }]);
    expect(r.geometry).toEqual({ x: 1440, y: 0, width: 2560, height: 1440 });
    expect(r.warnings).toEqual([]);
    expect(r.windowCapture).toBe(false);
  });

  it("records the first display when no source is given", async () => {
    const r = await resolveMac({ outPath: "x.mp4" }, base, sampler(screens), env, run);
    expect(r.plans[0].plan.video).toEqual({ backend: "avfoundation", device: "1" });
  });

  it("says how many screens there are when the display does not exist", async () => {
    await expect(resolveMac({ source: "display:5", outPath: "x.mp4" }, base, sampler(screens), env, run)).rejects.toThrow(
      "display:5 does not exist (2 screens)",
    );
  });

  it("refuses a window source, which macOS capture cannot record", async () => {
    await expect(resolveMac({ source: "window:0x2a", outPath: "x.mp4" }, base, sampler(screens), env, run)).rejects.toThrow(
      "macOS capture records whole displays only; pick a display:N source",
    );
  });

  it.each([
    ["lists no screens (Screen Recording not granted)", { ffmpeg: { status: 1, stderr: "[AVFoundation indev @ 0x1] AVFoundation video devices:\n[AVFoundation indev @ 0x1] [0] FaceTime HD Camera" } }],
    ["cannot be run", {}],
  ])("tries the screen by name, with the permission hint, when ffmpeg %s", async (_name, answers) => {
    const r = await resolveMac({ source: "display:1", outPath: "x.mp4" }, base, sampler(), env, fakeRunner(answers));
    expect(r.plans[0].plan.video).toEqual({ backend: "avfoundation", device: "Capture screen 1" });
    expect(r.warnings).toEqual([`ffmpeg listed no screens; trying the screen by name. ${SCREEN_RECORDING_HINT}`]);
    expect(r.geometry).toBeNull();
  });

  it("records without audio unless a microphone is asked for", async () => {
    const r = await resolveMac({ outPath: "x.mp4" }, base, sampler(screens), env, run);
    expect(r.plans[0].plan.audio).toBeUndefined();
  });

  it("uses the default microphone for microphone: true", async () => {
    const r = await resolveMac({ microphone: true, outPath: "x.mp4" }, base, sampler(screens), env, run);
    expect(r.plans[0].plan.audio).toEqual({ backend: "avfoundation", device: "default" });
  });

  it("finds a named microphone by part of its name", async () => {
    const r = await resolveMac({ microphone: "zoom", outPath: "x.mp4" }, base, sampler(screens), env, run);
    expect(r.plans[0].plan.audio).toEqual({ backend: "avfoundation", device: "1" });
  });

  it("lists the available microphones when the name matches none", async () => {
    await expect(resolveMac({ microphone: "Studio", outPath: "x.mp4" }, base, sampler(screens), env, run)).rejects.toThrow(
      'no microphone named "Studio" (available: "MacBook Pro Microphone", "ZoomAudioDevice")',
    );
  });
});

describe("resolveWindows", () => {
  const env = { ...process.env, CLIPY_FFMPEG: FAKE_FFMPEG, PATH: process.env.PATH };
  const DSHOW_DEVICES = " D  dshow           DirectShow capture\n D  gdigrab         GDI API Windows frame grabber";
  /** In the order Windows enumerated them: the main display is the second one. */
  const osOrder: ScreenInfo[] = [
    { name: "DISPLAY2", x: 1920, y: 0, width: 1280, height: 1024, deviceIndex: 0 },
    { name: "DISPLAY1", x: 0, y: 0, width: 1920, height: 1080, primary: true, deviceIndex: 1 },
  ];
  const mics = (...names: string[]) =>
    names
      .map((n) => `[dshow @ 0000020b8f6f5a40] "${n}" (audio)`)
      .concat("dummy: Immediate exit requested")
      .join("\n");
  const micRunner = (...names: string[]) => fakeRunner({ ffmpeg: { status: 1, stderr: mics(...names) } });

  it("puts the main display first and gives ddagrab the number Windows gave that screen", async () => {
    const r = await resolveWindows({ source: "display:0", outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, fakeRunner({}));
    expect(r.plans.map((p) => p.label)).toEqual(["ddagrab", "gdigrab"]);
    expect(r.plans[0].plan.video).toEqual({ backend: "ddagrab", outputIndex: 1 });
    expect(r.plans[1].plan.video).toEqual({ backend: "gdigrab", rect: osOrder[1] });
    expect(r.geometry).toEqual({ x: 0, y: 0, width: 1920, height: 1080 });
    expect(r.windowCapture).toBe(false);
  });

  it("records the other display as display:1", async () => {
    const r = await resolveWindows({ source: "display:1", outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, fakeRunner({}));
    expect(r.plans[0].plan.video).toEqual({ backend: "ddagrab", outputIndex: 0 });
    expect(r.plans[1].plan.video).toEqual({ backend: "gdigrab", rect: osOrder[0] });
    expect(r.geometry).toEqual({ x: 1920, y: 0, width: 1280, height: 1024 });
  });

  it("says how many displays there are when the display does not exist", async () => {
    await expect(
      resolveWindows({ source: "display:2", outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, fakeRunner({})),
    ).rejects.toThrow("display:2 does not exist (2 displays)");
  });

  it("refuses a window source, which Windows capture cannot record", async () => {
    await expect(
      resolveWindows({ source: "window:0x2a", outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, fakeRunner({})),
    ).rejects.toThrow("Windows capture records whole displays only; pick a display:N source");
  });

  it("asks PowerShell for the screens when the pointer helper reported none", async () => {
    const run = fakeRunner({
      "powershell.exe": {
        stdout: 'S [{"name":"DISPLAY2","x":1920,"y":0,"width":1280,"height":1024},{"name":"DISPLAY1","x":0,"y":0,"width":1920,"height":1080,"primary":true}]',
      },
    });
    const r = await resolveWindows({ source: "display:0", outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(), env, run);
    expect(r.geometry).toEqual({ x: 0, y: 0, width: 1920, height: 1080 });
    expect(r.plans[1].plan.video).toMatchObject({ backend: "gdigrab", rect: { name: "DISPLAY1" } });
  });

  it("still records the main display, without geometry, when no screens can be listed", async () => {
    const r = await resolveWindows({ outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(), env, fakeRunner({}));
    expect(r.plans[0].plan.video).toEqual({ backend: "ddagrab", outputIndex: 0 });
    expect(r.plans[1].plan.video).toEqual({ backend: "gdigrab", rect: undefined });
    expect(r.geometry).toBeNull();
  });

  it("records without audio unless a microphone is asked for", async () => {
    const calls: string[] = [];
    const r = await resolveWindows({ outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, fakeRunner({}, calls));
    expect(r.plans.every((p) => p.plan.audio === undefined)).toBe(true);
    expect(calls.some((c) => c.includes("dshow"))).toBe(false);
  });

  it("uses the first listed microphone for microphone: true, in both plans", async () => {
    const run = micRunner("Microphone Array (Realtek(R) Audio)", "Headset (Jabra Evolve2 65)");
    const r = await resolveWindows({ microphone: true, outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, run);
    for (const { plan } of r.plans) expect(plan.audio).toEqual({ backend: "dshow", device: "Microphone Array (Realtek(R) Audio)" });
    expect(r.warnings).toEqual([]);
  });

  it("finds a named microphone by part of its name, ignoring case", async () => {
    const run = micRunner("Microphone Array (Realtek(R) Audio)", "Headset (Jabra Evolve2 65)");
    const r = await resolveWindows({ microphone: "jabra", outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, run);
    expect(r.plans[0].plan.audio).toEqual({ backend: "dshow", device: "Headset (Jabra Evolve2 65)" });
  });

  it("prefers an exact name over an earlier partial match", async () => {
    const run = micRunner("USB Microphone Pro", "USB Microphone");
    const r = await resolveWindows({ microphone: "usb microphone", outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, run);
    expect(r.plans[0].plan.audio).toEqual({ backend: "dshow", device: "USB Microphone" });
  });

  it("lists the available microphones when the name matches none", async () => {
    const run = micRunner("Microphone Array (Realtek(R) Audio)", "Headset (Jabra Evolve2 65)");
    await expect(resolveWindows({ microphone: "Studio", outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, run)).rejects.toThrow(
      'no microphone named "Studio" (available: "Microphone Array (Realtek(R) Audio)", "Headset (Jabra Evolve2 65)")',
    );
  });

  it("says none are listed when a named microphone is asked for and there are no microphones", async () => {
    await expect(resolveWindows({ microphone: "Studio", outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, micRunner())).rejects.toThrow(
      'no microphone named "Studio" (available: none listed)',
    );
  });

  it("records without a microphone, and says so, when none is found for microphone: true", async () => {
    const r = await resolveWindows({ microphone: true, outPath: "x.mp4" }, base, DSHOW_DEVICES, sampler(osOrder), env, micRunner());
    expect(r.plans.every((p) => p.plan.audio === undefined)).toBe(true);
    expect(r.warnings).toEqual(["no microphone was found; recording without it"]);
  });

  it("records without a microphone, and says so, when this ffmpeg has no dshow input", async () => {
    const calls: string[] = [];
    const r = await resolveWindows({ microphone: "Headset", outPath: "x.mp4" }, base, " D  gdigrab  GDI API Windows frame grabber", sampler(osOrder), env, fakeRunner({}, calls));
    expect(r.plans.every((p) => p.plan.audio === undefined)).toBe(true);
    expect(r.warnings).toEqual(["this ffmpeg has no dshow input; recording without the microphone"]);
    expect(calls.some((c) => c.includes("-f dshow"))).toBe(false);
  });
});

describe("resolveLinux", () => {
  const env = { CLIPY_FFMPEG: FAKE_FFMPEG, PATH: process.env.PATH, DISPLAY: ":99" };
  const DEVICES = " D  x11grab  X11 screen capture using xcb";
  const TWO_MONITORS = [
    "Monitors: 2",
    " 0: +eDP-1 1920/344x1080/194+0+0  eDP-1",
    " 1: +*HDMI-1 2560/597x1440/336+1920+0  HDMI-1",
    "",
  ].join("\n");
  const ONE_MONITOR = ["Monitors: 1", " 0: +*eDP-1 1920/344x1080/194+0+0  eDP-1", ""].join("\n");
  const XWININFO = 'xwininfo: Window id: 0x2a "Term"\n  Absolute upper-left X:  10\n  Absolute upper-left Y:  20\n  Width: 800\n  Height: 600\n  Map State: IsViewable\n';

  it("explains a missing X display", async () => {
    const { DISPLAY: _display, ...noDisplay } = env;
    await expect(resolveLinux({ outPath: "x.mp4" }, base, DEVICES, sampler(), noDisplay, fakeRunner({}))).rejects.toThrow(
      "no X display to record: DISPLAY is unset. Name one with --x-display :N, or record a private virtual display with --virtual-display.",
    );
  });

  it("explains a Wayland session without XWayland", async () => {
    const { DISPLAY: _display, ...noDisplay } = env;
    await expect(
      resolveLinux({ outPath: "x.mp4" }, base, DEVICES, sampler(), { ...noDisplay, XDG_SESSION_TYPE: "wayland" }, fakeRunner({})),
    ).rejects.toThrow(/Wayland session without XWayland \(DISPLAY is unset\)/);
  });

  it("warns that native Wayland windows record as black, unless a display was passed on purpose", async () => {
    const wayland = { ...env, XDG_SESSION_TYPE: "wayland" };
    const run = fakeRunner({ xrandr: { stdout: ONE_MONITOR } });
    const warned = await resolveLinux({ outPath: "x.mp4" }, base, DEVICES, sampler(), wayland, run);
    expect(warned.warnings).toEqual(["Wayland session: native Wayland windows record as black; only XWayland apps appear."]);
    const explicit = await resolveLinux({ outPath: "x.mp4", xDisplay: ":98" }, base, DEVICES, sampler(), wayland, run);
    expect(explicit.warnings).toEqual([]);
    expect(explicit.plans[0].plan.video).toMatchObject({ backend: "x11grab", xDisplay: ":98" });
  });

  it("crops to the display asked for, with the main display first", async () => {
    const run = fakeRunner({ xrandr: { stdout: TWO_MONITORS } });
    const main = await resolveLinux({ source: "display:0", outPath: "x.mp4" }, base, DEVICES, sampler(), env, run);
    expect(main.plans[0].plan.video).toMatchObject({ backend: "x11grab", xDisplay: ":99", rect: { x: 1920, y: 0, width: 2560, height: 1440 } });
    expect(main.geometry).toEqual({ x: 1920, y: 0, width: 2560, height: 1440 });
    const other = await resolveLinux({ source: "display:1", outPath: "x.mp4" }, base, DEVICES, sampler(), env, run);
    expect(other.plans[0].plan.video).toMatchObject({ rect: { x: 0, y: 0, width: 1920, height: 1080 } });
    expect(other.windowCapture).toBe(false);
  });

  it("records the whole X screen, uncropped, when there is one display", async () => {
    const r = await resolveLinux({ outPath: "x.mp4" }, base, DEVICES, sampler(), env, fakeRunner({ xrandr: { stdout: ONE_MONITOR } }));
    expect(r.plans[0].plan.video).toEqual({ backend: "x11grab", xDisplay: ":99", rect: undefined });
    expect(r.geometry).toEqual({ x: 0, y: 0, width: 1920, height: 1080 });
    expect(r.plans[0].label).toBe("x11grab");
  });

  it("says how many displays there are when the display does not exist", async () => {
    await expect(
      resolveLinux({ source: "display:5", outPath: "x.mp4" }, base, DEVICES, sampler(), env, fakeRunner({ xrandr: { stdout: TWO_MONITORS } })),
    ).rejects.toThrow("display:5 does not exist on :99 (2 displays)");
  });

  it("takes the screen size from the pointer helper when no tool can report it", async () => {
    const helperScreens: ScreenInfo[] = [{ name: "helper", x: 0, y: 0, width: 1280, height: 720 }];
    const r = await resolveLinux({ outPath: "x.mp4" }, base, DEVICES, sampler(helperScreens), env, fakeRunner({}));
    expect(r.plans[0].plan.video).toEqual({ backend: "x11grab", xDisplay: ":99", rect: undefined });
    expect(r.geometry).toEqual({ x: 0, y: 0, width: 1280, height: 720 });
  });

  it("records a window by id and reports its geometry", async () => {
    const calls: string[] = [];
    const run = fakeRunner({ xwininfo: { stdout: XWININFO } }, calls);
    const r = await resolveLinux({ source: "window:0x2a", outPath: "x.mp4" }, base, DEVICES, sampler(), env, run);
    expect(r.plans[0].plan.video).toEqual({ backend: "x11grab", xDisplay: ":99", windowId: 0x2a });
    expect(r.geometry).toEqual({ x: 10, y: 20, width: 800, height: 600 });
    expect(r.windowCapture).toBe(true);
    expect(r.warnings).toEqual([]);
    expect(calls).toContain("xwininfo -id 0x2a");
  });

  it("still records a window, and says where pointer positions are lost, when xwininfo is missing", async () => {
    const r = await resolveLinux({ source: "window:42", outPath: "x.mp4" }, base, DEVICES, sampler(), env, fakeRunner({}));
    expect(r.plans[0].plan.video).toEqual({ backend: "x11grab", xDisplay: ":99", windowId: 42 });
    expect(r.geometry).toBeNull();
    expect(r.windowCapture).toBe(true);
    expect(r.warnings).toEqual(["window geometry is unknown (install x11-utils for xwininfo), so pointer positions cannot be placed on the video"]);
  });

  it("adds the microphone and its warnings to the plan", async () => {
    const run = fakeRunner({ xrandr: { stdout: ONE_MONITOR } });
    const withPulse = await resolveLinux({ microphone: "mic1", outPath: "x.mp4" }, base, " D  pulse  Pulse audio input", sampler(), env, run);
    expect(withPulse.plans[0].plan.audio).toEqual({ backend: "pulse", device: "mic1" });
    const none = await resolveLinux({ microphone: true, outPath: "x.mp4" }, base, DEVICES, sampler(), env, run);
    expect(none.plans[0].plan.audio).toBeUndefined();
    expect(none.warnings).toEqual(["this ffmpeg has neither pulse nor alsa input; recording without the microphone"]);
  });
});
