/** Longest title a local recording keeps, in characters. The rename command
 *  in `src-tauri/src/local/mod.rs` (`LOCAL_TITLE_MAX_CHARS`) enforces the
 *  same number; the inputs stop typing there so nothing is cut silently. */
export const LOCAL_TITLE_MAX_CHARS = 200;

/** Keeps a rename draft within the limit, counting characters (code points)
 *  the way the Rust side does, so an emoji is never split in half. */
export function limitLocalTitle(draft: string): string {
  const chars = Array.from(draft);
  return chars.length <= LOCAL_TITLE_MAX_CHARS ? draft : chars.slice(0, LOCAL_TITLE_MAX_CHARS).join("");
}
