//! The macOS app menu: the menu named after the app, left of File (owner,
//! 2026-12-10).
//!
//! Tauri's default app menu has About, Services, Hide, Hide Others and Quit
//! and nothing else, so a Mac user had no place to look for an update the way
//! they do in every other Mac app. This keeps Tauri's default File, Edit,
//! View, Window and Help menus (Edit carries copy and paste for every webview)
//! and replaces only the app menu with the usual layout: About, Check for
//! Updates…, Settings… (⌘,), Services, Hide, Hide Others, Show All, Quit.
//!
//! "Check for Updates…" (official app only: Clipy Local has no updater) says
//! what the updater is doing in its own label, as Sparkle apps do:
//! "Checking for Updates…", "Downloading Update… 21%", then "Restart to Update
//! to X…" once an update is staged, whichever check found it (the 30-minute
//! watch included). A click answers in a dialog: up to date, ready to install
//! (Restart Now or Later), or what went wrong. The install itself goes
//! through the updater's own restart, so it keeps that restart's recording
//! and upload gate.
//!
//! Menu events reach every `on_menu_event` handler, and the tray's handler is
//! where Clipy dispatches them: `settings` and [`CHECK_UPDATES_ID`] are
//! handled in `tray.rs`.

use std::sync::atomic::{AtomicU8, Ordering};

use tauri::menu::{AboutMetadata, IsMenuItem, Menu, MenuItem, MenuItemKind, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Listener, Manager, Runtime};

use crate::i18n::{t, t_with};

/// The app menu's "Check for Updates…" item.
pub const CHECK_UPDATES_ID: &str = "app_check_updates";
/// The tray's Settings id, so the tray's handler opens Settings for both.
const SETTINGS_ID: &str = "settings";

/// No download is running.
const NO_DOWNLOAD: u8 = u8::MAX;
/// A download is running and its size is unknown.
const DOWNLOAD_UNSIZED: u8 = u8::MAX - 1;
/// What the updater is downloading now: [`NO_DOWNLOAD`], [`DOWNLOAD_UNSIZED`]
/// or a percent.
static DOWNLOAD: AtomicU8 = AtomicU8::new(NO_DOWNLOAD);

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct AppMenuItems<R: Runtime> {
    settings: MenuItem<R>,
    check: Option<MenuItem<R>>,
}

/// What the update item says.
#[derive(Debug, PartialEq)]
enum Label {
    Check,
    Checking,
    Downloading(Option<u8>),
    Restart(String),
}

/// A download in progress wins (a newer update can download while an older
/// one is staged), then a staged update, then a check from this menu.
fn label(staged: Option<String>, download: u8, checking: bool) -> Label {
    match download {
        NO_DOWNLOAD => {}
        DOWNLOAD_UNSIZED => return Label::Downloading(None),
        percent => return Label::Downloading(Some(percent.min(100))),
    }
    if let Some(version) = staged {
        return Label::Restart(version);
    }
    if checking {
        Label::Checking
    } else {
        Label::Check
    }
}

/// The item's text, and whether it can be clicked.
fn label_text(label: &Label) -> (String, bool) {
    match label {
        Label::Check => (t("appMenu.checkForUpdates"), true),
        Label::Checking => (t("appMenu.checking"), false),
        Label::Downloading(None) => (t("appMenu.downloading"), false),
        Label::Downloading(Some(percent)) => (
            t_with("appMenu.downloadingPercent", &[("percent", percent.to_string())]),
            false,
        ),
        Label::Restart(version) => (
            t_with("appMenu.restartToUpdate", &[("version", version.as_str())]),
            true,
        ),
    }
}

/// Replaces Tauri's default app menu. macOS only; called once from setup.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn install<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let menu = Menu::default(app)?;
    let pkg = app.package_info();
    let config = app.config();
    let about = AboutMetadata {
        name: Some(pkg.name.clone()),
        version: Some(pkg.version.to_string()),
        copyright: config.bundle.copyright.clone(),
        authors: config.bundle.publisher.clone().map(|p| vec![p]),
        ..Default::default()
    };

    let about_item = PredefinedMenuItem::about(app, None, Some(about))?;
    let check = if false {
        Some(MenuItem::with_id(
            app,
            CHECK_UPDATES_ID,
            t("appMenu.checkForUpdates"),
            true,
            None::<&str>,
        )?)
    } else {
        None
    };
    let settings = MenuItem::with_id(
        app,
        SETTINGS_ID,
        t("tray.settings"),
        true,
        Some("CmdOrCtrl+,"),
    )?;
    let separators = [
        PredefinedMenuItem::separator(app)?,
        PredefinedMenuItem::separator(app)?,
        PredefinedMenuItem::separator(app)?,
        PredefinedMenuItem::separator(app)?,
    ];
    let services = PredefinedMenuItem::services(app, None)?;
    let hide = PredefinedMenuItem::hide(app, None)?;
    let hide_others = PredefinedMenuItem::hide_others(app, None)?;
    let show_all = PredefinedMenuItem::show_all(app, None)?;
    let quit = PredefinedMenuItem::quit(app, None)?;

    let mut items: Vec<&dyn IsMenuItem<R>> = vec![&about_item];
    if let Some(check) = &check {
        items.push(check);
    }
    items.extend([
        &separators[0] as &dyn IsMenuItem<R>,
        &settings,
        &separators[1],
        &services,
        &separators[2],
        &hide,
        &hide_others,
        &show_all,
        &separators[3],
        &quit,
    ]);
    let app_menu = Submenu::with_items(app, pkg.name.clone(), true, &items)?;

    // Tauri's own app menu comes first on macOS; take it out only when it
    // is really there, so a future default can never lose Edit instead.
    let first_is_app_menu = matches!(
        menu.items()?.first(),
        Some(MenuItemKind::Submenu(sub)) if sub.text().map(|text| text == pkg.name).unwrap_or(false)
    );
    if first_is_app_menu {
        menu.remove_at(0)?;
    }
    menu.insert(&app_menu, 0)?;
    app.set_menu(menu)?;

    app.manage(AppMenuItems { settings, check });

    let for_locale = app.clone();
    app.listen_any(crate::i18n::EVENT_UI_LOCALE_CHANGED, move |_| {
        if let Some(items) = for_locale.try_state::<AppMenuItems<R>>() {
            if let Err(err) = items.settings.set_text(t("tray.settings")) {
                tracing::warn!("app menu: Settings label: {err:#}");
            }
        }
        refresh(&for_locale);
    });
    refresh(app);
    Ok(())
}

/// Puts the update item's label in step with the updater. A no-op where
/// there is no app menu (Windows, Linux, Clipy Local).
pub fn refresh<R: Runtime>(app: &AppHandle<R>) {
    let Some(items) = app.try_state::<AppMenuItems<R>>() else {
        return;
    };
    let Some(check) = &items.check else {
        return;
    };
    let (staged, checking) = (None, false);
    let (text, enabled) = label_text(&label(staged, DOWNLOAD.load(Ordering::SeqCst), checking));
    if let Err(err) = check.set_text(text) {
        tracing::warn!("app menu: update label: {err:#}");
    }
    if let Err(err) = check.set_enabled(enabled) {
        tracing::warn!("app menu: update item state: {err:#}");
    }
}

/// Shows "Downloading Update…" for as long as it lives, whichever check
/// started the download.
pub struct DownloadLabel<R: Runtime>(AppHandle<R>);

impl<R: Runtime> DownloadLabel<R> {
    pub fn start(app: &AppHandle<R>) -> Self {
        DOWNLOAD.store(DOWNLOAD_UNSIZED, Ordering::SeqCst);
        refresh(app);
        Self(app.clone())
    }

    /// A new percent; called only when it changes.
    pub fn progress(app: &AppHandle<R>, percent: u8) {
        DOWNLOAD.store(percent.min(100), Ordering::SeqCst);
        refresh(app);
    }
}

impl<R: Runtime> Drop for DownloadLabel<R> {
    fn drop(&mut self) {
        DOWNLOAD.store(NO_DOWNLOAD, Ordering::SeqCst);
        refresh(&self.0);
    }
}

/// "Check for Updates…" was clicked (or "Restart to Update to X…", the same
/// item once an update is staged).

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_follows_the_updater() {
        assert_eq!(label(None, NO_DOWNLOAD, false), Label::Check);
        assert_eq!(label(None, NO_DOWNLOAD, true), Label::Checking);
        assert_eq!(label(None, DOWNLOAD_UNSIZED, true), Label::Downloading(None));
        assert_eq!(label(None, 21, true), Label::Downloading(Some(21)));
        assert_eq!(
            label(Some("1.2.0".into()), NO_DOWNLOAD, false),
            Label::Restart("1.2.0".into())
        );
    }

    #[test]
    fn a_newer_download_shows_over_a_staged_update() {
        assert_eq!(
            label(Some("1.2.0".into()), 40, false),
            Label::Downloading(Some(40))
        );
    }

    #[test]
    fn only_the_idle_and_restart_labels_can_be_clicked() {
        assert!(label_text(&Label::Check).1);
        assert!(label_text(&Label::Restart("1.2.0".into())).1);
        assert!(!label_text(&Label::Checking).1);
        assert!(!label_text(&Label::Downloading(Some(5))).1);
        assert!(!label_text(&Label::Downloading(None)).1);
    }

    #[test]
    fn labels_fill_their_values() {
        assert_eq!(
            label_text(&Label::Downloading(Some(21))).0,
            "Downloading Update… 21%"
        );
        assert_eq!(
            label_text(&Label::Restart("1.2.0".into())).0,
            "Restart to Update to 1.2.0…"
        );
    }
}
