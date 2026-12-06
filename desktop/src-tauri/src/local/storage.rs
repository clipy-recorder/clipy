//! Where Clipy Local saves recordings, and preflight checks before a take starts.
//!
//! By default, takes live under `app_data_dir()/local-recordings`. A user can
//! pick another folder (for example on an external drive) in Settings. The
//! choice lives in `local-recordings-folder.json` in app data so settings,
//! API keys, speech models, and agent bridge files always stay in app data.
//!
//! Changing the folder never moves or deletes existing takes. Previous custom
//! folders are remembered in `knownRoots` so the Local library and viewer
//! continue to find takes across both the default and custom locations. If the
//! chosen folder is missing, unmounted, not writable, or low on space, Clipy
//! refuses to record with a clear error instead of falling back silently.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};
#[cfg(not(target_os = "macos"))]
use tauri_plugin_dialog::DialogExt;

pub(crate) const CONFIG_FILE: &str = "local-recordings-folder.json";
pub(crate) const DEFAULT_DIR_NAME: &str = "local-recordings";
pub(crate) const EVENT_RECORDINGS_FOLDER_CHANGED: &str = "local-recordings-folder-changed";

// A 1080p H.264 desktop recording at the 6 Mbps target plus audio is roughly
// 3 GiB/hour. Requiring 5 GiB avoids mid-take encoder failures while still
// allowing short takes on tight disks.
pub(crate) const MIN_RECORDING_FREE_BYTES: u64 = 5 * 1024 * 1024 * 1024;
const MAX_KNOWN_ROOTS: usize = 20;

static CONFIG_LOCK: parking_lot::Mutex<()> = parking_lot::const_mutex(());

// Lock ordering invariant: never acquire `CONFIG_LOCK` while holding `ROOTS_CACHE`.
struct ResolvedRootsCache {
    config_path: PathBuf,
    default_root: PathBuf,
    roots: Vec<PathBuf>,
}

static ROOTS_CACHE: parking_lot::Mutex<Option<ResolvedRootsCache>> =
    parking_lot::const_mutex(None);

static ALLOWED_TAKE_DIRS: parking_lot::Mutex<Option<HashSet<PathBuf>>> =
    parking_lot::const_mutex(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageFailureKind {
    ConfigCorrupt,
    MissingOrUnmounted,
    NotADirectory,
    NotWritable,
    LowSpace,
    TooBroad,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageError {
    pub kind: StorageFailureKind,
    pub is_custom: bool,
    pub message: String,
}

impl StorageError {
    pub fn error_code(&self) -> &'static str {
        match self.kind {
            StorageFailureKind::ConfigCorrupt => "local_storage_config_corrupt",
            StorageFailureKind::MissingOrUnmounted => "local_storage_missing",
            StorageFailureKind::NotADirectory => "local_storage_invalid",
            StorageFailureKind::NotWritable => "local_storage_not_writable",
            StorageFailureKind::LowSpace => "local_storage_low_space",
            StorageFailureKind::TooBroad => "local_storage_too_broad",
        }
    }
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StorageError {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KnownRoot {
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmark_base64: Option<String>,
    #[serde(default)]
    pub bookmark_security_scoped: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredRecordingsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_root: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmark_base64: Option<String>,
    #[serde(default)]
    pub bookmark_security_scoped: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub known_roots: Vec<KnownRoot>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageIssueDto {
    pub kind: StorageFailureKind,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalRecordingsFolderDto {
    pub path: PathBuf,
    pub default_path: PathBuf,
    pub is_custom: bool,
    pub available_bytes: Option<u64>,
    pub issue: Option<StorageIssueDto>,
}

pub(crate) fn default_root_in(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(DEFAULT_DIR_NAME)
}

pub(crate) fn config_path_in(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(CONFIG_FILE)
}

pub fn default_root<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf> {
    Ok(default_root_in(&app.path().app_data_dir()?))
}

fn config_path<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf> {
    Ok(config_path_in(&app.path().app_data_dir()?))
}

pub(crate) fn load_config_from(path: &Path) -> std::result::Result<StoredRecordingsConfig, StorageError> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| StorageError {
            kind: StorageFailureKind::ConfigCorrupt,
            is_custom: true,
            message: format!(
                "Clipy could not read your saved recordings folder setting ({}). Choose another folder or restore the default in Settings.",
                path.display()
            ),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(StoredRecordingsConfig::default())
        }
        Err(error) => Err(StorageError {
            kind: StorageFailureKind::ConfigCorrupt,
            is_custom: true,
            message: format!(
                "Clipy could not open your saved recordings folder setting ({}): {error}. Choose another folder or restore the default in Settings.",
                path.display()
            ),
        }),
    }
}

pub(crate) fn save_config_to(path: &Path, config: &StoredRecordingsConfig) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let temp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(config)?;
    std::fs::write(&temp, bytes).with_context(|| format!("write {}", temp.display()))?;
    std::fs::rename(&temp, path).with_context(|| format!("save {}", path.display()))?;
    Ok(())
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy();
        if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

fn canonicalize_existing_prefix(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return strip_windows_verbatim_prefix(&canonical);
    }
    let normalized = normalize_lexical(&strip_windows_verbatim_prefix(path));
    let mut suffix = Vec::new();
    let mut cursor = normalized.as_path();
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            suffix.push(name.to_os_string());
        }
        if let Ok(canonical) = parent.canonicalize() {
            let mut out = strip_windows_verbatim_prefix(&canonical);
            for part in suffix.into_iter().rev() {
                out.push(part);
            }
            return normalize_lexical(&out);
        }
        cursor = parent;
    }
    normalized
}

fn component_eq(a: Component<'_>, b: Component<'_>) -> bool {
    #[cfg(windows)]
    {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

pub(crate) fn paths_match(a: &Path, b: &Path) -> bool {
    let a_norm = canonicalize_existing_prefix(a);
    let b_norm = canonicalize_existing_prefix(b);
    let mut a_comps = a_norm.components();
    let mut b_comps = b_norm.components();
    loop {
        match (a_comps.next(), b_comps.next()) {
            (None, None) => return true,
            (Some(ac), Some(bc)) if component_eq(ac, bc) => continue,
            _ => return false,
        }
    }
}

fn path_is_same_or_ancestor(ancestor: &Path, descendant: &Path) -> bool {
    let anc = canonicalize_existing_prefix(ancestor);
    let desc = canonicalize_existing_prefix(descendant);
    let anc_comps: Vec<Component<'_>> = anc.components().collect();
    if anc_comps.is_empty() {
        return false;
    }
    let desc_comps: Vec<Component<'_>> = desc.components().collect();
    if anc_comps.len() > desc_comps.len() {
        return false;
    }
    anc_comps
        .iter()
        .zip(desc_comps.iter())
        .all(|(a, b)| component_eq(*a, *b))
}

fn is_drive_or_mount_root(path: &Path) -> bool {
    let norm = canonicalize_existing_prefix(path);
    if norm.parent().is_none() {
        return true;
    }
    #[cfg(unix)]
    {
        let normal_parts: Vec<&str> = norm
            .components()
            .filter_map(|c| match c {
                Component::Normal(part) => part.to_str(),
                _ => None,
            })
            .collect();
        if norm.is_absolute()
            && matches!(
                normal_parts.as_slice(),
                ["Volumes"]
                    | ["Volumes", _]
                    | ["System", "Volumes"]
                    | ["System", "Volumes", _]
                    | ["mnt"]
                    | ["mnt", _]
                    | ["media"]
                    | ["media", _]
                    | ["media", _, _]
                    | ["run", "media"]
                    | ["run", "media", _]
                    | ["run", "media", _, _]
            )
        {
            return true;
        }
    }
    false
}

/// Refuses broad directories (drive/volume roots, the user's home folder or
/// its ancestors, and Clipy's app-data directory, its parent, or siblings
/// inside it) so neither retention sweeps nor webview asset scope ever cover
/// an overly broad tree. Picking the exact default root remains allowed so it
/// acts as Restore default.
pub(crate) fn validate_custom_root_not_broad(
    candidate: &Path,
    default_root: &Path,
    app_data_dir: &Path,
    home_dir: Option<&Path>,
) -> std::result::Result<(), StorageError> {
    if paths_match(candidate, default_root) {
        return Ok(());
    }
    if is_drive_or_mount_root(candidate) {
        return Err(StorageError {
            kind: StorageFailureKind::TooBroad,
            is_custom: true,
            message: format!(
                "Choose a dedicated subfolder for recordings instead of a drive root ({}).",
                candidate.display()
            ),
        });
    }
    if home_dir.is_some_and(|home| path_is_same_or_ancestor(candidate, home)) {
        return Err(StorageError {
            kind: StorageFailureKind::TooBroad,
            is_custom: true,
            message: format!(
                "Choose a dedicated subfolder for recordings instead of your home folder ({}).",
                candidate.display()
            ),
        });
    }
    if path_is_same_or_ancestor(candidate, app_data_dir)
        || path_is_same_or_ancestor(app_data_dir, candidate)
    {
        return Err(StorageError {
            kind: StorageFailureKind::TooBroad,
            is_custom: true,
            message: format!(
                "Choose a dedicated folder outside Clipy's app data directory ({}), or restore the default.",
                candidate.display()
            ),
        });
    }
    Ok(())
}

pub(crate) fn is_inside_single_recording(dir: &Path) -> bool {
    dir.join("status.json").is_file() || dir.join("recording.arec").is_file()
}

pub(crate) fn probe_writable(dir: &Path) -> std::io::Result<()> {
    let probe = dir.join(format!(".clipy-write-probe-{}.tmp", uuid::Uuid::new_v4()));
    let file = OpenOptions::new().write(true).create_new(true).open(&probe)?;
    drop(file);
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

fn is_storage_full_io(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    if error.raw_os_error() == Some(28) {
        return true;
    }
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(39) | Some(112)) {
        return true;
    }
    #[cfg(not(any(unix, windows)))]
    let _ = error;
    false
}

fn format_space(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1} GB", bytes as f64 / GIB)
    } else {
        format!("{:.0} MB", bytes as f64 / MIB)
    }
}

fn location_noun(is_custom: bool) -> &'static str {
    if is_custom {
        "the chosen recordings folder"
    } else {
        "the default recordings folder"
    }
}

pub(crate) fn validate_recordings_root_with<F, W>(
    root: &Path,
    is_custom: bool,
    min_free_bytes: u64,
    free_space: F,
    write_probe: W,
) -> std::result::Result<u64, StorageError>
where
    F: FnOnce(&Path) -> std::io::Result<u64>,
    W: FnOnce(&Path) -> std::io::Result<()>,
{
    let meta = match std::fs::metadata(root) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !is_custom => {
            std::fs::create_dir_all(root).map_err(|create_err| StorageError {
                kind: if create_err.kind() == std::io::ErrorKind::PermissionDenied {
                    StorageFailureKind::NotWritable
                } else {
                    StorageFailureKind::MissingOrUnmounted
                },
                is_custom,
                message: format!(
                    "Could not create {} ({}): {create_err}.",
                    location_noun(is_custom),
                    root.display()
                ),
            })?;
            std::fs::metadata(root).map_err(|meta_err| StorageError {
                kind: StorageFailureKind::MissingOrUnmounted,
                is_custom,
                message: format!(
                    "Recordings folder is unavailable ({}): {meta_err}.",
                    root.display()
                ),
            })?
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(StorageError {
                kind: StorageFailureKind::NotWritable,
                is_custom,
                message: format!(
                    "Clipy does not have permission to open {} ({}). Pick another folder or restore the default.",
                    location_noun(is_custom),
                    root.display()
                ),
            });
        }
        Err(_) => {
            return Err(StorageError {
                kind: StorageFailureKind::MissingOrUnmounted,
                is_custom,
                message: format!(
                    "The recordings folder ({}) is missing or disconnected. Reconnect the drive, choose another folder, or restore the default.",
                    root.display()
                ),
            });
        }
    };

    if !meta.is_dir() {
        return Err(StorageError {
            kind: StorageFailureKind::NotADirectory,
            is_custom,
            message: format!(
                "The recordings location ({}) is a file, not a folder. Choose another folder or restore the default.",
                root.display()
            ),
        });
    }

    let available = match free_space(root) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(StorageError {
                kind: StorageFailureKind::NotWritable,
                is_custom,
                message: format!(
                    "Clipy does not have permission to access {} ({}). Pick another folder or restore the default.",
                    location_noun(is_custom),
                    root.display()
                ),
            });
        }
        Err(_) => {
            return Err(StorageError {
                kind: StorageFailureKind::MissingOrUnmounted,
                is_custom,
                message: format!(
                    "The recordings folder ({}) is unavailable or disconnected. Reconnect the drive, choose another folder, or restore the default.",
                    root.display()
                ),
            });
        }
    };

    if available < min_free_bytes {
        return Err(StorageError {
            kind: StorageFailureKind::LowSpace,
            is_custom,
            message: format!(
                "Not enough free disk space in {}. Clipy needs at least {} free, but only {} is available.",
                root.display(),
                format_space(min_free_bytes),
                format_space(available)
            ),
        });
    }

    if let Err(error) = write_probe(root) {
        if is_storage_full_io(&error) {
            return Err(StorageError {
                kind: StorageFailureKind::LowSpace,
                is_custom,
                message: format!(
                    "The drive for {} ({}) is full. Free up space, choose another folder, or restore the default.",
                    location_noun(is_custom),
                    root.display()
                ),
            });
        }
        return Err(StorageError {
            kind: StorageFailureKind::NotWritable,
            is_custom,
            message: format!(
                "Clipy cannot write to {} ({}): {error}. Check folder permissions, choose another folder, or restore the default.",
                location_noun(is_custom),
                root.display()
            ),
        });
    }

    Ok(available)
}

pub(crate) fn validate_recordings_root(
    root: &Path,
    is_custom: bool,
    min_free_bytes: u64,
) -> std::result::Result<u64, StorageError> {
    validate_recordings_root_with(
        root,
        is_custom,
        min_free_bytes,
        |dir| fs2::available_space(dir),
        probe_writable,
    )
}

fn push_known_root(
    known: &mut Vec<KnownRoot>,
    default_root: &Path,
    path: PathBuf,
    bookmark_base64: Option<String>,
    bookmark_security_scoped: bool,
) {
    if paths_match(&path, default_root) {
        return;
    }
    known.retain(|entry| !paths_match(&entry.path, &path));
    known.insert(
        0,
        KnownRoot {
            path,
            bookmark_base64,
            bookmark_security_scoped,
        },
    );
    known.truncate(MAX_KNOWN_ROOTS);
}

pub(crate) fn apply_custom_root(
    config: &mut StoredRecordingsConfig,
    default_root: &Path,
    candidate: PathBuf,
    bookmark: Option<(String, bool)>,
) {
    if let Some(prev) = config.custom_root.take() {
        let prev_bookmark = config.bookmark_base64.take();
        let prev_scoped = std::mem::take(&mut config.bookmark_security_scoped);
        if !paths_match(&prev, &candidate) {
            push_known_root(
                &mut config.known_roots,
                default_root,
                prev,
                prev_bookmark,
                prev_scoped,
            );
        }
    }

    if paths_match(&candidate, default_root) {
        config.custom_root = None;
        config.bookmark_base64 = None;
        config.bookmark_security_scoped = false;
        return;
    }

    config
        .known_roots
        .retain(|entry| !paths_match(&entry.path, &candidate));
    config.custom_root = Some(candidate);
    match bookmark {
        Some((data, scoped)) => {
            config.bookmark_base64 = Some(data);
            config.bookmark_security_scoped = scoped;
        }
        None => {
            config.bookmark_base64 = None;
            config.bookmark_security_scoped = false;
        }
    }
}

pub(crate) fn apply_restore_default(config: &mut StoredRecordingsConfig, default_root: &Path) {
    if let Some(prev) = config.custom_root.take() {
        let prev_bookmark = config.bookmark_base64.take();
        let prev_scoped = std::mem::take(&mut config.bookmark_security_scoped);
        push_known_root(
            &mut config.known_roots,
            default_root,
            prev,
            prev_bookmark,
            prev_scoped,
        );
    } else {
        config.bookmark_base64 = None;
        config.bookmark_security_scoped = false;
    }
}

pub(crate) fn all_roots_from_config(
    default_root: &Path,
    config: &StoredRecordingsConfig,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push_unique = |candidate: PathBuf| {
        if !roots.iter().any(|existing| paths_match(existing, &candidate)) {
            roots.push(candidate);
        }
    };
    if let Some(custom) = &config.custom_root {
        push_unique(custom.clone());
    }
    push_unique(default_root.to_path_buf());
    for entry in &config.known_roots {
        push_unique(entry.path.clone());
    }
    roots
}

pub(crate) fn find_existing_take_dir(roots: &[PathBuf], id: &str) -> Result<Option<PathBuf>> {
    uuid::Uuid::parse_str(id).context("Invalid local recording id")?;
    Ok(roots
        .iter()
        .map(|root| root.join(id))
        .find(|dir| dir.is_dir()))
}

#[cfg(target_os = "macos")]
mod bookmark {
    use anyhow::{bail, Result};
    use serde_json::{json, Value};
    use std::ffi::{CStr, CString};
    use std::path::{Path, PathBuf};

    extern "C" {
        fn clipy_local_bookmark_op(input: *const std::ffi::c_char) -> *mut std::ffi::c_char;
        fn clipy_local_bookmark_free(value: *mut std::ffi::c_char);
    }

    pub(super) struct PickedFolder {
        pub path: PathBuf,
        pub bookmark_base64: String,
        pub security_scoped: bool,
    }

    pub(super) struct ResolvedBookmark {
        pub path: PathBuf,
        pub refreshed_bookmark: Option<String>,
    }

    fn call(input: Value) -> Result<Value> {
        let input = CString::new(input.to_string())?;
        // SAFETY: clipy_local_bookmark_op synchronously reads a NUL-terminated JSON
        // string and returns an owned C string freed once via clipy_local_bookmark_free.
        let output = unsafe { clipy_local_bookmark_op(input.as_ptr()) };
        if output.is_null() {
            bail!("macOS bookmark operation returned no result");
        }
        let bytes = unsafe { CStr::from_ptr(output) }.to_bytes().to_vec();
        unsafe { clipy_local_bookmark_free(output) };
        let value: Value = serde_json::from_slice(&bytes)?;
        Ok(value)
    }

    pub(super) fn pick_folder(title: &str, directory: Option<&Path>) -> Result<Option<PickedFolder>> {
        let result = call(json!({
            "op": "pick",
            "title": title,
            "directory": directory.map(|p| p.to_string_lossy().into_owned()),
        }))?;
        if result["cancelled"].as_bool() == Some(true) {
            return Ok(None);
        }
        if let Some(error) = result["error"].as_str() {
            bail!("{error}");
        }
        let path = result["path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let bookmark = result["bookmark"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let Some((path, bookmark_base64)) = path.zip(bookmark) else {
            bail!("macOS folder picker did not return a folder bookmark");
        };
        let security_scoped = result["securityScoped"].as_bool().unwrap_or(false);
        Ok(Some(PickedFolder {
            path,
            bookmark_base64,
            security_scoped,
        }))
    }

    #[cfg(test)]
    pub(super) fn create_for_path(path: &Path) -> Result<(String, bool)> {
        let result = call(json!({
            "op": "create",
            "path": path.to_string_lossy().into_owned(),
        }))?;
        if let Some(error) = result["error"].as_str() {
            bail!("{error}");
        }
        let bookmark = result["bookmark"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("Missing bookmark data"))?;
        let security_scoped = result["securityScoped"].as_bool().unwrap_or(false);
        Ok((bookmark, security_scoped))
    }

    pub(super) fn resolve(
        bookmark_base64: &str,
        security_scoped: bool,
    ) -> std::result::Result<ResolvedBookmark, String> {
        let result = call(json!({
            "op": "resolve",
            "bookmark": bookmark_base64,
            "securityScoped": security_scoped,
        }))
        .map_err(|e| e.to_string())?;
        if let Some(error) = result["error"].as_str() {
            return Err(error.to_string());
        }
        let path = result["path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| "Resolved bookmark had no path".to_string())?;
        let refreshed_bookmark = result["refreshedBookmark"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok(ResolvedBookmark {
            path,
            refreshed_bookmark,
        })
    }

    pub(super) fn stop_path(path: &Path) {
        let _ = call(json!({
            "op": "stop",
            "path": path.to_string_lossy().into_owned(),
        }));
    }

    pub(super) fn stop_all() {
        let _ = call(json!({ "op": "stop_all" }));
    }
}

pub(crate) fn is_allowable_take_dir(take_dir: &Path, default_root: &Path) -> bool {
    let Some(name) = take_dir.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if uuid::Uuid::parse_str(name).is_err() {
        return false;
    }
    // Takes in the default root are already covered by `$APPDATA/local-recordings/**`.
    if take_dir
        .parent()
        .is_some_and(|parent| paths_match(parent, default_root))
    {
        return false;
    }
    let Ok(dir_meta) = std::fs::symlink_metadata(take_dir) else {
        return false;
    };
    if !dir_meta.file_type().is_dir() {
        return false;
    }
    let Ok(status_meta) = std::fs::symlink_metadata(take_dir.join("status.json")) else {
        return false;
    };
    status_meta.file_type().is_file()
}

/// Grants webview asset-protocol access only to verified individual take
/// directories outside the default root, rather than opening an entire custom
/// root tree.
pub(crate) fn allow_take_asset_dir<R: Runtime>(app: &AppHandle<R>, take_dir: &Path) {
    let Ok(def_root) = default_root(app) else {
        return;
    };
    if !is_allowable_take_dir(take_dir, &def_root) {
        return;
    }
    let key = canonicalize_existing_prefix(take_dir);
    {
        let guard = ALLOWED_TAKE_DIRS.lock();
        if guard.as_ref().is_some_and(|set| set.contains(&key)) {
            return;
        }
    }
    match app.asset_protocol_scope().allow_directory(take_dir, true) {
        Ok(()) => {
            let mut guard = ALLOWED_TAKE_DIRS.lock();
            guard.get_or_insert_with(HashSet::new).insert(key);
        }
        Err(err) => {
            tracing::warn!(dir = %take_dir.display(), "could not add take folder to asset scope: {err}");
        }
    }
}

fn store_cached_roots(
    cache_slot: &parking_lot::Mutex<Option<ResolvedRootsCache>>,
    cfg_path: &Path,
    def_root: &Path,
    roots: Vec<PathBuf>,
) -> Vec<PathBuf> {
    let mut guard = cache_slot.lock();
    *guard = Some(ResolvedRootsCache {
        config_path: cfg_path.to_path_buf(),
        default_root: def_root.to_path_buf(),
        roots: roots.clone(),
    });
    roots
}

fn cached_roots_if_present(
    cache_slot: &parking_lot::Mutex<Option<ResolvedRootsCache>>,
    cfg_path: &Path,
    def_root: &Path,
) -> Option<Vec<PathBuf>> {
    let guard = cache_slot.lock();
    guard
        .as_ref()
        .filter(|entry| entry.config_path == cfg_path && entry.default_root == def_root)
        .map(|entry| entry.roots.clone())
}

pub(crate) fn get_or_load_cached_roots_with<F>(
    cache_slot: &parking_lot::Mutex<Option<ResolvedRootsCache>>,
    cfg_path: &Path,
    def_root: &Path,
    loader: F,
) -> Vec<PathBuf>
where
    F: FnOnce() -> Vec<PathBuf>,
{
    if let Some(roots) = cached_roots_if_present(cache_slot, cfg_path, def_root) {
        return roots;
    }
    let loaded = loader();
    store_cached_roots(cache_slot, cfg_path, def_root, loaded)
}

#[cfg(target_os = "macos")]
fn resolve_config_bookmarks(config: &mut StoredRecordingsConfig) -> bool {
    let mut changed = false;
    if let (Some(custom), Some(bookmark_b64)) =
        (config.custom_root.as_mut(), config.bookmark_base64.as_deref())
    {
        if let Ok(resolved) = bookmark::resolve(bookmark_b64, config.bookmark_security_scoped) {
            if !paths_match(custom, &resolved.path) {
                *custom = resolved.path;
                changed = true;
            }
            if let Some(refreshed) = resolved.refreshed_bookmark {
                config.bookmark_base64 = Some(refreshed);
                changed = true;
            }
        }
    }
    for entry in &mut config.known_roots {
        if let Some(bookmark_b64) = entry.bookmark_base64.as_deref() {
            if let Ok(resolved) = bookmark::resolve(bookmark_b64, entry.bookmark_security_scoped) {
                if !paths_match(&entry.path, &resolved.path) {
                    entry.path = resolved.path;
                    changed = true;
                }
                if let Some(refreshed) = resolved.refreshed_bookmark {
                    entry.bookmark_base64 = Some(refreshed);
                    changed = true;
                }
            }
        }
    }
    changed
}

fn load_roots_from_disk_locked(cfg_path: &Path, def_root: &Path) -> Vec<PathBuf> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut config = match load_config_from(cfg_path) {
        Ok(config) => config,
        Err(err) => {
            tracing::warn!("local recordings config unreadable: {err}");
            return vec![def_root.to_path_buf()];
        }
    };
    #[cfg(target_os = "macos")]
    if resolve_config_bookmarks(&mut config) {
        if let Err(err) = save_config_to(cfg_path, &config) {
            tracing::warn!("could not save refreshed recordings folder bookmark: {err:#}");
        }
    }
    all_roots_from_config(def_root, &config)
}

pub fn init_storage<R: Runtime>(app: &AppHandle<R>) {
    let Ok(cfg_path) = config_path(app) else {
        return;
    };
    let Ok(def_root) = default_root(app) else {
        return;
    };
    let _guard = CONFIG_LOCK.lock();
    let roots = load_roots_from_disk_locked(&cfg_path, &def_root);
    store_cached_roots(&ROOTS_CACHE, &cfg_path, &def_root, roots);
}

pub fn shutdown_storage() {
    *ROOTS_CACHE.lock() = None;
    *ALLOWED_TAKE_DIRS.lock() = None;
    #[cfg(target_os = "macos")]
    bookmark::stop_all();
}

/// Resolves and validates the active recordings root for creating a new take.
/// Never falls back silently when a custom folder is missing, unmounted, not
/// writable, or out of space.
pub fn prepare_active_root<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf> {
    let app_data_dir = app.path().app_data_dir()?;
    let cfg_path = config_path_in(&app_data_dir);
    let def_root = default_root_in(&app_data_dir);
    let home_dir = app.path().home_dir().ok();
    let _guard = CONFIG_LOCK.lock();
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut config = load_config_from(&cfg_path).map_err(anyhow::Error::new)?;

    if let Some(custom) = config.custom_root.clone() {
        #[cfg(target_os = "macos")]
        let active = {
            if let Some(bookmark_b64) = config.bookmark_base64.as_deref() {
                match bookmark::resolve(bookmark_b64, config.bookmark_security_scoped) {
                    Ok(resolved) => {
                        let mut changed = false;
                        if !paths_match(&custom, &resolved.path) {
                            config.custom_root = Some(resolved.path.clone());
                            changed = true;
                        }
                        if let Some(refreshed) = resolved.refreshed_bookmark {
                            config.bookmark_base64 = Some(refreshed);
                            changed = true;
                        }
                        if changed {
                            let _ = save_config_to(&cfg_path, &config);
                        }
                        resolved.path
                    }
                    Err(_) => {
                        return Err(StorageError {
                            kind: StorageFailureKind::MissingOrUnmounted,
                            is_custom: true,
                            message: format!(
                                "The recordings folder ({}) is missing or disconnected. Reconnect the drive, choose another folder, or restore the default.",
                                custom.display()
                            ),
                        }
                        .into());
                    }
                }
            } else {
                custom
            }
        };
        #[cfg(not(target_os = "macos"))]
        let active = custom;

        store_cached_roots(
            &ROOTS_CACHE,
            &cfg_path,
            &def_root,
            all_roots_from_config(&def_root, &config),
        );
        validate_custom_root_not_broad(&active, &def_root, &app_data_dir, home_dir.as_deref())
            .map_err(anyhow::Error::new)?;
        validate_recordings_root(&active, true, MIN_RECORDING_FREE_BYTES)
            .map_err(anyhow::Error::new)?;
        return Ok(active);
    }

    store_cached_roots(
        &ROOTS_CACHE,
        &cfg_path,
        &def_root,
        all_roots_from_config(&def_root, &config),
    );
    validate_recordings_root(&def_root, false, MIN_RECORDING_FREE_BYTES)
        .map_err(anyhow::Error::new)?;
    Ok(def_root)
}

/// Resolves the active folder for "Open recordings folder" without creating a
/// missing custom folder or falling back silently.
pub fn active_root_for_open<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf> {
    let cfg_path = config_path(app)?;
    let def_root = default_root(app)?;
    let _guard = CONFIG_LOCK.lock();
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut config = load_config_from(&cfg_path).map_err(anyhow::Error::new)?;
    if let Some(custom) = config.custom_root.clone() {
        #[cfg(target_os = "macos")]
        let target = if let Some(bookmark_b64) = config.bookmark_base64.as_deref() {
            match bookmark::resolve(bookmark_b64, config.bookmark_security_scoped) {
                Ok(resolved) => {
                    let mut changed = false;
                    if !paths_match(&custom, &resolved.path) {
                        config.custom_root = Some(resolved.path.clone());
                        changed = true;
                    }
                    if let Some(refreshed) = resolved.refreshed_bookmark {
                        config.bookmark_base64 = Some(refreshed);
                        changed = true;
                    }
                    if changed {
                        let _ = save_config_to(&cfg_path, &config);
                    }
                    resolved.path
                }
                Err(_) => custom,
            }
        } else {
            custom
        };
        #[cfg(not(target_os = "macos"))]
        let target = custom;

        store_cached_roots(
            &ROOTS_CACHE,
            &cfg_path,
            &def_root,
            all_roots_from_config(&def_root, &config),
        );
        if !target.is_dir() {
            return Err(StorageError {
                kind: StorageFailureKind::MissingOrUnmounted,
                is_custom: true,
                message: format!(
                    "The recordings folder ({}) is missing or disconnected. Reconnect the drive, choose another folder, or restore the default.",
                    target.display()
                ),
            }
            .into());
        }
        Ok(target)
    } else {
        store_cached_roots(
            &ROOTS_CACHE,
            &cfg_path,
            &def_root,
            all_roots_from_config(&def_root, &config),
        );
        std::fs::create_dir_all(&def_root)
            .context("Could not create the local recordings folder")?;
        Ok(def_root)
    }
}

/// Every recordings root that may hold existing takes (active custom, default,
/// and historical custom roots). Never fails library listing when an external
/// folder is offline or config is corrupt — still lists the default root.
pub fn all_scan_roots<R: Runtime>(app: &AppHandle<R>) -> Result<Vec<PathBuf>> {
    let cfg_path = config_path(app)?;
    let def_root = default_root(app)?;
    if let Some(roots) = cached_roots_if_present(&ROOTS_CACHE, &cfg_path, &def_root) {
        return Ok(roots);
    }
    let _guard = CONFIG_LOCK.lock();
    Ok(get_or_load_cached_roots_with(
        &ROOTS_CACHE,
        &cfg_path,
        &def_root,
        || load_roots_from_disk_locked(&cfg_path, &def_root),
    ))
}

/// Finds an existing take directory across active, default, and previously used
/// roots; if missing everywhere, resolves under the active (or default) root so
/// callers produce their normal missing-recording error.
pub fn find_take_directory<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<PathBuf> {
    let roots = all_scan_roots(app)?;
    if let Some(found) = find_existing_take_dir(&roots, id)? {
        return Ok(found);
    }
    let fallback_root = roots.into_iter().next().unwrap_or(default_root(app)?);
    Ok(fallback_root.join(id))
}

pub fn folder_status<R: Runtime>(app: &AppHandle<R>) -> Result<LocalRecordingsFolderDto> {
    let app_data_dir = app.path().app_data_dir()?;
    let cfg_path = config_path_in(&app_data_dir);
    let def_root = default_root_in(&app_data_dir);
    let home_dir = app.path().home_dir().ok();
    let _guard = CONFIG_LOCK.lock();
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut config = match load_config_from(&cfg_path) {
        Ok(config) => config,
        Err(err) => {
            store_cached_roots(&ROOTS_CACHE, &cfg_path, &def_root, vec![def_root.clone()]);
            return Ok(LocalRecordingsFolderDto {
                path: def_root.clone(),
                default_path: def_root,
                is_custom: false,
                available_bytes: None,
                issue: Some(StorageIssueDto {
                    kind: err.kind,
                    message: err.message,
                }),
            });
        }
    };

    let Some(custom) = config.custom_root.clone() else {
        store_cached_roots(
            &ROOTS_CACHE,
            &cfg_path,
            &def_root,
            all_roots_from_config(&def_root, &config),
        );
        let validation = validate_recordings_root(&def_root, false, MIN_RECORDING_FREE_BYTES);
        return match validation {
            Ok(available) => Ok(LocalRecordingsFolderDto {
                path: def_root.clone(),
                default_path: def_root,
                is_custom: false,
                available_bytes: Some(available),
                issue: None,
            }),
            Err(err) => Ok(LocalRecordingsFolderDto {
                path: def_root.clone(),
                default_path: def_root,
                is_custom: false,
                available_bytes: fs2::available_space(&def_root).ok(),
                issue: Some(StorageIssueDto {
                    kind: err.kind,
                    message: err.message,
                }),
            }),
        };
    };

    #[cfg(target_os = "macos")]
    let active = if let Some(bookmark_b64) = config.bookmark_base64.as_deref() {
        match bookmark::resolve(bookmark_b64, config.bookmark_security_scoped) {
            Ok(resolved) => {
                let mut changed = false;
                if !paths_match(&custom, &resolved.path) {
                    config.custom_root = Some(resolved.path.clone());
                    changed = true;
                }
                if let Some(refreshed) = resolved.refreshed_bookmark {
                    config.bookmark_base64 = Some(refreshed);
                    changed = true;
                }
                if changed {
                    let _ = save_config_to(&cfg_path, &config);
                }
                resolved.path
            }
            Err(_) => {
                store_cached_roots(
                    &ROOTS_CACHE,
                    &cfg_path,
                    &def_root,
                    all_roots_from_config(&def_root, &config),
                );
                return Ok(LocalRecordingsFolderDto {
                    path: custom.clone(),
                    default_path: def_root,
                    is_custom: true,
                    available_bytes: None,
                    issue: Some(StorageIssueDto {
                        kind: StorageFailureKind::MissingOrUnmounted,
                        message: format!(
                            "The recordings folder ({}) is missing or disconnected. Reconnect the drive, choose another folder, or restore the default.",
                            custom.display()
                        ),
                    }),
                });
            }
        }
    } else {
        custom
    };
    #[cfg(not(target_os = "macos"))]
    let active = custom;

    store_cached_roots(
        &ROOTS_CACHE,
        &cfg_path,
        &def_root,
        all_roots_from_config(&def_root, &config),
    );
    if let Err(err) =
        validate_custom_root_not_broad(&active, &def_root, &app_data_dir, home_dir.as_deref())
    {
        return Ok(LocalRecordingsFolderDto {
            available_bytes: fs2::available_space(&active).ok(),
            path: active,
            default_path: def_root,
            is_custom: true,
            issue: Some(StorageIssueDto {
                kind: err.kind,
                message: err.message,
            }),
        });
    }
    match validate_recordings_root(&active, true, MIN_RECORDING_FREE_BYTES) {
        Ok(available) => Ok(LocalRecordingsFolderDto {
            path: active,
            default_path: def_root,
            is_custom: true,
            available_bytes: Some(available),
            issue: None,
        }),
        Err(err) => Ok(LocalRecordingsFolderDto {
            available_bytes: fs2::available_space(&active).ok(),
            path: active,
            default_path: def_root,
            is_custom: true,
            issue: Some(StorageIssueDto {
                kind: err.kind,
                message: err.message,
            }),
        }),
    }
}

#[cfg(target_os = "macos")]
fn stop_picked_bookmark_if_unknown(cfg_path: &Path, def_root: &Path, picked: &Path) {
    let already_known = {
        let _guard = CONFIG_LOCK.lock();
        load_config_from(cfg_path)
            .map(|cfg| {
                all_roots_from_config(def_root, &cfg)
                    .iter()
                    .any(|r| paths_match(r, picked))
            })
            .unwrap_or(false)
    };
    if !already_known {
        bookmark::stop_path(picked);
    }
}

fn ensure_idle<R: Runtime>(app: &AppHandle<R>) -> std::result::Result<(), String> {
    if app
        .state::<crate::recording::RecordingController>()
        .dto()
        .phase
        != crate::types::RecordingPhase::Idle
    {
        return Err("Stop recording before changing the recordings folder.".into());
    }
    Ok(())
}

fn emit_folder_changed<R: Runtime>(app: &AppHandle<R>, dto: &LocalRecordingsFolderDto) {
    if let Err(err) = app.emit(EVENT_RECORDINGS_FOLDER_CHANGED, dto) {
        tracing::warn!("local recordings folder changed event failed: {err:#}");
    }
}

#[tauri::command]
pub async fn get_local_recordings_folder(
    app: AppHandle,
) -> std::result::Result<LocalRecordingsFolderDto, String> {
    tauri::async_runtime::spawn_blocking(move || folder_status(&app))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn pick_local_recordings_folder(
    app: AppHandle,
    window: WebviewWindow,
) -> std::result::Result<Option<LocalRecordingsFolderDto>, String> {
    ensure_idle(&app)?;
    tauri::async_runtime::spawn_blocking(move || -> Result<Option<LocalRecordingsFolderDto>> {
        let title = crate::i18n::t("localStorage.pickFolderTitle");
        let app_data_dir = app.path().app_data_dir()?;
        let cfg_path = config_path_in(&app_data_dir);
        let def_root = default_root_in(&app_data_dir);
        let home_dir = app.path().home_dir().ok();
        let start_dir = {
            let _guard = CONFIG_LOCK.lock();
            load_config_from(&cfg_path)
                .ok()
                .and_then(|cfg| cfg.custom_root)
                .filter(|p| p.is_dir())
                .or_else(|| def_root.is_dir().then(|| def_root.clone()))
                .or_else(|| home_dir.clone())
        };

        #[cfg(target_os = "macos")]
        let (picked, bookmark_pair) = {
            let _ = &window;
            let Some(selection) = bookmark::pick_folder(&title, start_dir.as_deref())? else {
                return Ok(None);
            };
            (
                selection.path,
                Some((selection.bookmark_base64, selection.security_scoped)),
            )
        };

        #[cfg(not(target_os = "macos"))]
        let (picked, bookmark_pair): (PathBuf, Option<(String, bool)>) = {
            let mut dialog = app.dialog().file().set_parent(&window).set_title(title);
            if let Some(dir) = start_dir.filter(|d| d.is_dir()) {
                dialog = dialog.set_directory(dir);
            }
            let Some(picked) = dialog.blocking_pick_folder().and_then(|fp| fp.into_path().ok())
            else {
                return Ok(None);
            };
            (picked, None)
        };

        if is_inside_single_recording(&picked) {
            #[cfg(target_os = "macos")]
            stop_picked_bookmark_if_unknown(&cfg_path, &def_root, &picked);
            anyhow::bail!(
                "Pick a folder for your recordings, not an individual recording folder."
            );
        }

        if let Err(err) =
            validate_custom_root_not_broad(&picked, &def_root, &app_data_dir, home_dir.as_deref())
        {
            #[cfg(target_os = "macos")]
            stop_picked_bookmark_if_unknown(&cfg_path, &def_root, &picked);
            return Err(err.into());
        }

        let is_default = paths_match(&picked, &def_root);
        if let Err(err) = validate_recordings_root(&picked, !is_default, MIN_RECORDING_FREE_BYTES)
        {
            #[cfg(target_os = "macos")]
            stop_picked_bookmark_if_unknown(&cfg_path, &def_root, &picked);
            return Err(err.into());
        }

        {
            let _guard = CONFIG_LOCK.lock();
            let mut config = load_config_from(&cfg_path).unwrap_or_default();
            apply_custom_root(&mut config, &def_root, picked.clone(), bookmark_pair);
            save_config_to(&cfg_path, &config)?;
            store_cached_roots(
                &ROOTS_CACHE,
                &cfg_path,
                &def_root,
                all_roots_from_config(&def_root, &config),
            );
        }

        let dto = folder_status(&app)?;
        emit_folder_changed(&app, &dto);
        Ok(Some(dto))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn reset_local_recordings_folder(
    app: AppHandle,
) -> std::result::Result<LocalRecordingsFolderDto, String> {
    ensure_idle(&app)?;
    tauri::async_runtime::spawn_blocking(move || -> Result<LocalRecordingsFolderDto> {
        let cfg_path = config_path(&app)?;
        let def_root = default_root(&app)?;
        {
            let _guard = CONFIG_LOCK.lock();
            let mut config = load_config_from(&cfg_path).unwrap_or_default();
            apply_restore_default(&mut config, &def_root);
            save_config_to(&cfg_path, &config)?;
            store_cached_roots(
                &ROOTS_CACHE,
                &cfg_path,
                &def_root,
                all_roots_from_config(&def_root, &config),
            );
        }
        let dto = folder_status(&app)?;
        emit_folder_changed(&app, &dto);
        Ok(dto)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_resolution_and_persistence_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let app_data = temp.path().join("app-data");
        let default_root = default_root_in(&app_data);
        let cfg_path = config_path_in(&app_data);

        // Absent config resolves to default and creates it on demand.
        let initial = load_config_from(&cfg_path).unwrap();
        assert_eq!(initial.custom_root, None);
        assert_eq!(
            all_roots_from_config(&default_root, &initial),
            vec![default_root.clone()]
        );
        validate_recordings_root(&default_root, false, 1).unwrap();
        assert!(default_root.is_dir());

        // Switching to a custom folder persists across reload ("restart").
        let custom = temp.path().join("external-recordings");
        std::fs::create_dir_all(&custom).unwrap();
        validate_recordings_root(&custom, true, 1).unwrap();

        let mut cfg = load_config_from(&cfg_path).unwrap();
        apply_custom_root(&mut cfg, &default_root, custom.clone(), None);
        save_config_to(&cfg_path, &cfg).unwrap();

        let reloaded = load_config_from(&cfg_path).unwrap();
        assert_eq!(reloaded.custom_root.as_deref(), Some(custom.as_path()));
        let roots = all_roots_from_config(&default_root, &reloaded);
        assert_eq!(roots.len(), 2);
        assert!(paths_match(&roots[0], &custom));
        assert!(paths_match(&roots[1], &default_root));
    }

    #[test]
    fn missing_custom_folder_is_refused_and_never_created() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("unplugged-drive").join("Clipy");
        let err = validate_recordings_root(&missing, true, 1).unwrap_err();
        assert_eq!(err.kind, StorageFailureKind::MissingOrUnmounted);
        assert_eq!(err.error_code(), "local_storage_missing");
        assert!(err.is_custom);
        assert!(!missing.exists(), "must never auto-create missing custom folder");
    }

    #[test]
    fn file_path_instead_of_directory_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        let err = validate_recordings_root(&file, true, 1).unwrap_err();
        assert_eq!(err.kind, StorageFailureKind::NotADirectory);
        assert_eq!(err.error_code(), "local_storage_invalid");
    }

    #[test]
    fn no_write_access_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("read-only");
        std::fs::create_dir_all(&dir).unwrap();
        let err = validate_recordings_root_with(
            &dir,
            true,
            1024,
            |_| Ok(100 * 1024),
            |_| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        )
        .unwrap_err();
        assert_eq!(err.kind, StorageFailureKind::NotWritable);
        assert_eq!(err.error_code(), "local_storage_not_writable");
        assert!(err.is_custom);
    }

    #[cfg(unix)]
    #[test]
    fn unix_unwritable_directory_is_refused_by_real_probe() {
        use std::os::unix::fs::PermissionsExt;
        // Root ignores POSIX mode bits, so skip when running as uid 0.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("chmod-555");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let res = validate_recordings_root(&dir, true, 1);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = res.unwrap_err();
        assert_eq!(err.kind, StorageFailureKind::NotWritable);
    }

    #[test]
    fn low_disk_space_is_refused_clearly() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("small-disk");
        std::fs::create_dir_all(&dir).unwrap();

        let err = validate_recordings_root_with(
            &dir,
            true,
            MIN_RECORDING_FREE_BYTES,
            |_| Ok(512 * 1024 * 1024),
            |_| Ok(()),
        )
        .unwrap_err();
        assert_eq!(err.kind, StorageFailureKind::LowSpace);
        assert_eq!(err.error_code(), "local_storage_low_space");
        assert!(err.message.contains("5.0 GB"), "{}", err.message);
        assert!(err.message.contains("512 MB"), "{}", err.message);

        // Also verify real fs2::available_space triggers LowSpace when min exceeds disk size.
        let real_err = validate_recordings_root(&dir, true, u64::MAX).unwrap_err();
        assert_eq!(real_err.kind, StorageFailureKind::LowSpace);
    }

    #[test]
    fn restore_default_preserves_known_roots_without_moving_takes() {
        let temp = tempfile::tempdir().unwrap();
        let app_data = temp.path().join("app-data");
        let default_root = default_root_in(&app_data);
        let custom_a = temp.path().join("drive-a");
        let custom_b = temp.path().join("drive-b");
        std::fs::create_dir_all(&default_root).unwrap();
        std::fs::create_dir_all(&custom_a).unwrap();
        std::fs::create_dir_all(&custom_b).unwrap();

        let id_default = "11111111-1111-4111-8111-111111111111";
        let id_a = "22222222-2222-4222-8222-222222222222";
        let id_b = "33333333-3333-4333-8333-333333333333";
        std::fs::create_dir_all(default_root.join(id_default)).unwrap();
        std::fs::create_dir_all(custom_a.join(id_a)).unwrap();
        std::fs::create_dir_all(custom_b.join(id_b)).unwrap();

        let mut cfg = StoredRecordingsConfig::default();
        apply_custom_root(&mut cfg, &default_root, custom_a.clone(), None);
        apply_custom_root(&mut cfg, &default_root, custom_b.clone(), None);
        apply_restore_default(&mut cfg, &default_root);

        assert_eq!(cfg.custom_root, None);
        let roots = all_roots_from_config(&default_root, &cfg);
        assert_eq!(roots.len(), 3);
        assert!(paths_match(&roots[0], &default_root));

        // Existing takes remain untouched in their original directories and stay discoverable.
        assert!(paths_match(
            &find_existing_take_dir(&roots, id_default).unwrap().unwrap(),
            &default_root.join(id_default)
        ));
        assert!(paths_match(
            &find_existing_take_dir(&roots, id_a).unwrap().unwrap(),
            &custom_a.join(id_a)
        ));
        assert!(paths_match(
            &find_existing_take_dir(&roots, id_b).unwrap().unwrap(),
            &custom_b.join(id_b)
        ));

        // Explicitly picking the default folder restores default without duplicating it.
        apply_custom_root(&mut cfg, &default_root, custom_a.clone(), None);
        apply_custom_root(&mut cfg, &default_root, default_root.clone(), None);
        assert_eq!(cfg.custom_root, None);
        assert!(!cfg
            .known_roots
            .iter()
            .any(|k| paths_match(&k.path, &default_root)));
    }

    #[test]
    fn corrupt_config_is_reported_and_never_falls_back_silently() {
        let temp = tempfile::tempdir().unwrap();
        let cfg_path = temp.path().join(CONFIG_FILE);
        std::fs::write(&cfg_path, b"{not valid json").unwrap();
        let err = load_config_from(&cfg_path).unwrap_err();
        assert_eq!(err.kind, StorageFailureKind::ConfigCorrupt);
        assert_eq!(err.error_code(), "local_storage_config_corrupt");
    }

    #[test]
    fn rejects_individual_take_folder_selection() {
        let temp = tempfile::tempdir().unwrap();
        let take = temp.path().join("some-take");
        std::fs::create_dir_all(&take).unwrap();
        assert!(!is_inside_single_recording(&take));
        std::fs::write(take.join("status.json"), b"{}").unwrap();
        assert!(is_inside_single_recording(&take));
    }

    #[test]
    fn broad_folders_are_refused_while_subfolders_and_default_are_allowed() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let app_data_parent = home.join("AppData");
        let app_data_dir = app_data_parent.join("Clipy");
        let default_root = default_root_in(&app_data_dir);
        let home_subfolder = home.join("Videos").join("Clipy");
        let external_subfolder = temp.path().join("external").join("Clipy");
        let app_data_sibling = app_data_dir.join("other-subdir");
        std::fs::create_dir_all(&default_root).unwrap();
        std::fs::create_dir_all(&home_subfolder).unwrap();
        std::fs::create_dir_all(&external_subfolder).unwrap();
        std::fs::create_dir_all(&app_data_sibling).unwrap();

        for broad in [
            home.as_path(),
            temp.path(),
            app_data_dir.as_path(),
            app_data_parent.as_path(),
            app_data_sibling.as_path(),
        ] {
            let err =
                validate_custom_root_not_broad(broad, &default_root, &app_data_dir, Some(&home))
                    .unwrap_err();
            assert_eq!(err.kind, StorageFailureKind::TooBroad, "{}", broad.display());
            assert_eq!(err.error_code(), "local_storage_too_broad");
        }

        #[cfg(windows)]
        {
            let err = validate_custom_root_not_broad(
                Path::new(r"C:\"),
                &default_root,
                &app_data_dir,
                Some(&home),
            )
            .unwrap_err();
            assert_eq!(err.kind, StorageFailureKind::TooBroad);
        }

        #[cfg(unix)]
        {
            for root in [Path::new("/"), Path::new("/Volumes/External")] {
                let err = validate_custom_root_not_broad(
                    root,
                    &default_root,
                    &app_data_dir,
                    Some(&home),
                )
                .unwrap_err();
                assert_eq!(err.kind, StorageFailureKind::TooBroad);
            }
        }

        validate_custom_root_not_broad(&default_root, &default_root, &app_data_dir, Some(&home))
            .unwrap();
        validate_custom_root_not_broad(&home_subfolder, &default_root, &app_data_dir, Some(&home))
            .unwrap();
        validate_custom_root_not_broad(
            &external_subfolder,
            &default_root,
            &app_data_dir,
            Some(&home),
        )
        .unwrap();
    }

    #[test]
    fn resolved_roots_cache_avoids_reloading_until_updated() {
        let temp = tempfile::tempdir().unwrap();
        let cfg_a = temp.path().join("a").join(CONFIG_FILE);
        let def_a = temp.path().join("a").join(DEFAULT_DIR_NAME);
        let custom_1 = temp.path().join("custom-1");
        let custom_2 = temp.path().join("custom-2");
        let cache = parking_lot::Mutex::new(None);

        let mut loads = 0usize;
        let first = get_or_load_cached_roots_with(&cache, &cfg_a, &def_a, || {
            loads += 1;
            vec![custom_1.clone(), def_a.clone()]
        });
        let second = get_or_load_cached_roots_with(&cache, &cfg_a, &def_a, || {
            loads += 1;
            vec![def_a.clone()]
        });
        assert_eq!(loads, 1);
        assert_eq!(first, vec![custom_1.clone(), def_a.clone()]);
        assert_eq!(second, first);

        store_cached_roots(&cache, &cfg_a, &def_a, vec![custom_2.clone(), def_a.clone()]);
        let updated = get_or_load_cached_roots_with(&cache, &cfg_a, &def_a, || {
            loads += 1;
            vec![def_a.clone()]
        });
        assert_eq!(loads, 1);
        assert_eq!(updated, vec![custom_2, def_a.clone()]);

        let cfg_b = temp.path().join("b").join(CONFIG_FILE);
        let reloaded = get_or_load_cached_roots_with(&cache, &cfg_b, &def_a, || {
            loads += 1;
            vec![def_a.clone()]
        });
        assert_eq!(loads, 2);
        assert_eq!(reloaded, vec![def_a.clone()]);

        *cache.lock() = None;
        let after_clear = get_or_load_cached_roots_with(&cache, &cfg_b, &def_a, || {
            loads += 1;
            vec![custom_1.clone(), def_a.clone()]
        });
        assert_eq!(loads, 3);
        assert_eq!(after_clear, vec![custom_1, def_a]);
    }

    #[test]
    fn allowable_take_dir_requires_uuid_name_non_default_parent_and_status_json() {
        let temp = tempfile::tempdir().unwrap();
        let default_root = temp.path().join("app-data").join(DEFAULT_DIR_NAME);
        let custom_root = temp.path().join("custom-root");
        let take_id = "44444444-4444-4444-8444-444444444444";

        let in_default = default_root.join(take_id);
        std::fs::create_dir_all(&in_default).unwrap();
        std::fs::write(in_default.join("status.json"), b"{}").unwrap();
        assert!(!is_allowable_take_dir(&in_default, &default_root));

        let non_uuid = custom_root.join("not-a-take");
        std::fs::create_dir_all(&non_uuid).unwrap();
        std::fs::write(non_uuid.join("status.json"), b"{}").unwrap();
        assert!(!is_allowable_take_dir(&non_uuid, &default_root));
        assert!(!is_allowable_take_dir(&custom_root, &default_root));

        let missing_status = custom_root.join(take_id);
        std::fs::create_dir_all(&missing_status).unwrap();
        assert!(!is_allowable_take_dir(&missing_status, &default_root));

        std::fs::write(missing_status.join("status.json"), b"{}").unwrap();
        assert!(is_allowable_take_dir(&missing_status, &default_root));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_bookmark_creates_resolves_and_reports_deleted_folder() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("recordings");
        std::fs::create_dir_all(&folder).unwrap();
        let (bm, scoped) = bookmark::create_for_path(&folder).unwrap();
        assert!(!bm.is_empty());
        let resolved = bookmark::resolve(&bm, scoped).unwrap();
        assert!(paths_match(&resolved.path, &folder));
        bookmark::stop_path(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(bookmark::resolve(&bm, scoped).is_err());
    }
}
