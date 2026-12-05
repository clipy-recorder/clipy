//! Files handed to Clipy on the command line (Linux).
//!
//! macOS delivers a double-clicked `.arec` as `RunEvent::Opened`. On Linux
//! the file manager runs the `.desktop` entry's `Exec=clipy-local %U`
//! instead: the file arrives in argv on a first launch, or in the argv the
//! single-instance plugin forwards from a second launch. `%U` hands over
//! `file://` URLs (and plain paths from a terminal), and the same slot
//! carries `clipy-local://` deep links, which the deep-link plugin handles.

use std::path::{Path, PathBuf};

/// The local files named in `args` (argv without the program name), resolved
/// against `cwd` when relative. Flags, deep links and anything that is not an
/// existing file or folder are skipped; `local::viewer::show_path` decides
/// whether a path really is a Clipy recording.
pub(crate) fn opened_paths<S: AsRef<str>>(args: &[S], cwd: &Path) -> Vec<PathBuf> {
    args.iter()
        .filter_map(|arg| candidate_path(arg.as_ref(), cwd))
        .filter(|path| path.exists())
        .collect()
}

/// One argv entry as a path, without touching the filesystem.
fn candidate_path(arg: &str, cwd: &Path) -> Option<PathBuf> {
    if arg.is_empty() || arg.starts_with('-') {
        return None;
    }
    if arg.starts_with("file:") {
        // `file:///home/me/x.arec`, percent-encoded by the file manager.
        return url::Url::parse(arg).ok()?.to_file_path().ok();
    }
    // Any other `scheme://` is a deep link (or not ours): not a file.
    if arg.contains("://") {
        return None;
    }
    let path = Path::new(arg);
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    })
}

/// Open each recording named in `args` in its viewer. True when at least one
/// path was handed over, so the caller need not also surface the popover.
pub(crate) fn open_recordings<R: tauri::Runtime, S: AsRef<str>>(
    app: &tauri::AppHandle<R>,
    args: &[S],
    cwd: &Path,
) -> bool {
    let paths = opened_paths(args, cwd);
    for path in &paths {
        if let Err(err) = crate::local::viewer::show_path(app, path) {
            tracing::warn!("open recording from the file manager failed: {err:#}");
        }
    }
    !paths.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("clipy-launch-args-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn file_urls_and_paths_become_existing_files() {
        let dir = scratch("files");
        let arec = dir.join("recording with space.arec");
        std::fs::write(&arec, "# AREC").unwrap();
        let url = url::Url::from_file_path(&arec).unwrap().to_string();
        assert!(
            url.contains("%20"),
            "the file manager percent-encodes: {url}"
        );

        assert_eq!(
            opened_paths(&[url.as_str()], Path::new("/")),
            vec![arec.clone()]
        );
        assert_eq!(
            opened_paths(&[arec.to_str().unwrap()], Path::new("/")),
            vec![arec.clone()]
        );
        // Relative to the second instance's working directory.
        assert_eq!(
            opened_paths(&["recording with space.arec"], &dir),
            vec![arec.clone()]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deep_links_flags_and_missing_files_are_not_opened() {
        let dir = scratch("skip");
        let args = [
            "clipy-local://local/abc",
            "--flag",
            "-v",
            "",
            "missing.arec",
            "file:///definitely/not/here.arec",
        ];
        assert!(opened_paths(&args, &dir).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
