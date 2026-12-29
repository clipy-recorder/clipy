import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  CAMERA_PREVIEW_FORMAT_RGBA,
  CAMERA_PREVIEW_TRAILER_LENGTH,
  FRAME_TIMEOUT_MS,
  RECONNECT_DELAYS_MS,
  UNAVAILABLE_AFTER_FAILURES,
  connectCameraPreview,
  type CameraPreviewWebSocket,
} from "../src/lib/cameraPreviewSocket";

type FakeSocket = CameraPreviewWebSocket & { closed: boolean };
function fakeSocket(): FakeSocket {
  return {
    binaryType: "blob",
    onopen: null,
    onmessage: null,
    onclose: null,
    onerror: null,
    closed: false,
    close() {
      this.closed = true;
    },
  };
}

function frameMessage(frameNumber = 1, width = 2, height = 2): MessageEvent {
  const buffer = new ArrayBuffer(width * height * 4 + CAMERA_PREVIEW_TRAILER_LENGTH);
  const trailer = new DataView(buffer, buffer.byteLength - CAMERA_PREVIEW_TRAILER_LENGTH);
  trailer.setUint32(0, width, true);
  trailer.setUint32(4, height, true);
  trailer.setUint32(8, frameNumber, true);
  trailer.setUint32(12, CAMERA_PREVIEW_FORMAT_RGBA, true);
  return { data: buffer } as MessageEvent;
}
const malformedMessage = () => ({ data: new ArrayBuffer(4) }) as MessageEvent;

/** Let the async open() (it awaits getUrl) settle so the socket exists. */
async function settle() {
  for (let i = 0; i < 5; i++) await Promise.resolve();
}

function setup() {
  const sockets: FakeSocket[] = [];
  const events = { frames: 0, unavailable: [] as string[], recovered: 0 };
  const dispose = connectCameraPreview({
    getUrl: async () => "ws://preview",
    onFrame: () => {
      events.frames += 1;
    },
    onUnavailable: (reason) => events.unavailable.push(reason),
    onRecovered: () => {
      events.recovered += 1;
    },
    createSocket: () => {
      const socket = fakeSocket();
      sockets.push(socket);
      return socket;
    },
  });
  return { sockets, events, dispose };
}

describe("connectCameraPreview frame watchdog", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("reconnects a stalled socket without a banner, and closes it", async () => {
    const { sockets, events } = setup();
    await settle();
    sockets[0].onopen?.({} as Event);
    await vi.advanceTimersByTimeAsync(FRAME_TIMEOUT_MS);
    // The stalled socket is closed, not just detached, so it does not leak.
    expect(sockets[0].closed).toBe(true);
    // A quiet camera is not an outage.
    expect(events.unavailable).toEqual([]);
    await vi.advanceTimersByTimeAsync(RECONNECT_DELAYS_MS[0]);
    await settle();
    expect(sockets).toHaveLength(2);
    expect(events.frames).toBe(0);
  });

  it("does not report a quiet camera as unavailable, however long it stays quiet", async () => {
    const { sockets, events } = setup();
    await settle();
    sockets[0].onopen?.({} as Event);
    for (let i = 0; i < UNAVAILABLE_AFTER_FAILURES + 2; i++) {
      await vi.advanceTimersByTimeAsync(FRAME_TIMEOUT_MS);
      await vi.advanceTimersByTimeAsync(RECONNECT_DELAYS_MS[RECONNECT_DELAYS_MS.length - 1]);
      await settle();
      sockets[sockets.length - 1].onopen?.({} as Event);
    }
    expect(events.unavailable).toEqual([]);
  });

  it("keeps the preview alive while frames arrive inside the window", async () => {
    const { sockets, events } = setup();
    await settle();
    sockets[0].onopen?.({} as Event);
    for (let i = 0; i < 3; i++) {
      await vi.advanceTimersByTimeAsync(FRAME_TIMEOUT_MS - 1000);
      sockets[0].onmessage?.(frameMessage(i + 1));
    }
    await vi.advanceTimersByTimeAsync(FRAME_TIMEOUT_MS - 1000);
    expect(events.unavailable).toEqual([]);
    expect(events.frames).toBe(3);
  });

  it("does not let a malformed frame reset the watchdog", async () => {
    const { sockets, events } = setup();
    await settle();
    sockets[0].onopen?.({} as Event);
    await vi.advanceTimersByTimeAsync(3000);
    sockets[0].onmessage?.(malformedMessage());
    await vi.advanceTimersByTimeAsync(3000);
    // Six seconds without a real frame still trips the watchdog and reconnects.
    expect(sockets[0].closed).toBe(true);
    expect(events.unavailable).toEqual([]);
    expect(events.frames).toBe(0);
  });

  it("delivers frames that resume on the reconnected socket", async () => {
    const { sockets, events } = setup();
    await settle();
    sockets[0].onopen?.({} as Event);
    await vi.advanceTimersByTimeAsync(FRAME_TIMEOUT_MS);
    await vi.advanceTimersByTimeAsync(RECONNECT_DELAYS_MS[0]);
    await settle();
    const live = sockets[sockets.length - 1];
    live.onopen?.({} as Event);
    live.onmessage?.(frameMessage());
    expect(events.frames).toBe(1);
    // No outage was ever reported, so there is nothing to recover from.
    expect(events.unavailable).toEqual([]);
    expect(events.recovered).toBe(0);
  });

  it("clears the watchdog and closes the socket on dispose", async () => {
    const { sockets, events, dispose } = setup();
    await settle();
    sockets[0].onopen?.({} as Event);
    dispose();
    expect(sockets[0].closed).toBe(true);
    await vi.advanceTimersByTimeAsync(FRAME_TIMEOUT_MS * 2);
    expect(events.unavailable).toEqual([]);
    expect(sockets).toHaveLength(1);
  });

  it("still reports unavailable after repeated connection failures", async () => {
    const unavailable: string[] = [];
    connectCameraPreview({
      getUrl: async () => "ws://preview",
      onFrame: () => {},
      onUnavailable: (reason) => unavailable.push(reason),
      createSocket: () => {
        throw new Error("cannot connect");
      },
    });
    await settle();
    for (let i = 0; i < UNAVAILABLE_AFTER_FAILURES; i++) {
      await vi.advanceTimersByTimeAsync(RECONNECT_DELAYS_MS[RECONNECT_DELAYS_MS.length - 1]);
      await settle();
    }
    expect(unavailable).toEqual(["Camera preview connection keeps failing."]);
  });
});
