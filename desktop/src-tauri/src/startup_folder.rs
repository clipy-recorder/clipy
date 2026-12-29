//! A Windows PC that will not let Clipy create its data folder.
//!
//! Tauri puts WebView2's data in `%LOCALAPPDATA%\<identifier>` and creates it
//! while building the first window, before `.setup()` runs. When Windows
//! refuses (security software, or permissions on the folder above it), Tauri
//! panics with "Failed to setup app: ... (os error 5)": Clipy closed at every
//! launch and said nothing. Checked here first, so the person is told which
//! folder it is and what to do.

use std::io;
use std::path::Path;

/// Why `dir` cannot be used, trying to create it when it is not there.
/// The same test Tauri makes, so nothing that would have worked is refused.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub(crate) fn refused(dir: &Path) -> Option<io::Error> {
    if dir.exists() {
        return None;
    }
    std::fs::create_dir_all(dir).err()
}

/// Shows the message and returns true when Clipy cannot start here. Blocks
/// until the person closes it.
#[cfg(target_os = "windows")]
pub(crate) fn stop_if_refused(identifier: &str) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
    };

    // The folder Tauri asks Windows for. Without the variable, leave it to
    // Tauri rather than guess.
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let dir = Path::new(&base).join(identifier);
    let Some(err) = refused(&dir) else {
        return false;
    };
    // The kind only: the path holds the person's Windows user name.
    tracing::error!(kind = ?err.kind(), "Windows refused Clipy's data folder; not starting");
    if let Some(language) = crate::local::system_language() {
        crate::i18n::use_language(&language);
    }
    let path = dir.display().to_string();
    let title = HSTRING::from(crate::i18n::t("startup.dataFolderTitle"));
    let body = HSTRING::from(crate::i18n::t_with(
        "startup.dataFolderBody",
        &[("path", path.as_str())],
    ));
    // SAFETY: both strings outlive the call; no owner window is needed.
    unsafe {
        MessageBoxW(None, &body, &title, MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_exists_or_can_be_made_is_fine() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a").join("b");
        assert!(refused(&dir).is_none());
        assert!(dir.is_dir(), "created on the way");
        assert!(refused(&dir).is_none());
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_refused() {
        // A file where a parent folder should be: refused for any user, root
        // included.
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("file");
        std::fs::write(&file, b"x").unwrap();
        assert!(refused(&file.join("online.clipy.desktop")).is_some());
    }

    #[test]
    fn the_message_names_the_folder_in_every_language() {
        for locale in crate::i18n::LOCALES {
            let body = crate::i18n::text_in(locale, "startup.dataFolderBody");
            assert!(body.contains("{path}"), "{locale}: {body}");
            assert!(!crate::i18n::text_in(locale, "startup.dataFolderTitle").contains("startup."));
        }
    }
}
