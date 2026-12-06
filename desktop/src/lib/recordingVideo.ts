import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { isLinux } from "./platform";

/**
 * The URL a `<video>` plays a local recording from. WebKitGTK's player
 * cannot read Tauri's `asset://` URLs, so on Linux the app serves the file
 * on loopback (src-tauri/src/local_media.rs); elsewhere the asset URL plays
 * directly.
 */
export function useRecordingVideoSrc(
  path: string | null | undefined,
  /**
   * Changes when the file may have appeared or changed (a take's
   * `updatedAtMs`). On Linux a failed lookup (the MP4 not written yet) is
   * retried when it changes; elsewhere it is ignored.
   */
  retryKey?: unknown,
): string | undefined {
  const [linuxSrc, setLinuxSrc] = useState<{ path: string; url: string } | null>(null);
  const resolved = linuxSrc?.path === path;
  useEffect(() => {
    if (!isLinux || !path || resolved) return;
    let current = true;
    invoke<string>("local_media_url", { path })
      .then((url) => {
        if (current) setLinuxSrc({ path, url });
      })
      .catch((error) => console.warn("local media url failed", error));
    return () => {
      current = false;
    };
  }, [path, resolved, retryKey]);
  if (!path) return undefined;
  if (!isLinux) return convertFileSrc(path);
  return linuxSrc?.path === path ? linuxSrc.url : undefined;
}
