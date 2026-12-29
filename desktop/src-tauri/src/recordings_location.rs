//! Where recordings are saved.
//!
//! Recordings used to live only in the app data folder, so a computer whose
//! system drive was nearly full could not record at all ("Clipy needs at
//! least 5.0 GB free in C:\Users\…" with 1 TB free on D:). The user can now
//! pick another folder: a drive from a short list, or any folder. Clipy
//! keeps its own two folders inside it, `local-recordings` (Local takes) and
//! `recordings` (Instant takes waiting to upload), so the expiry and recovery
//! sweeps only ever delete inside folders Clipy made.
//!
//! Moving does not move old recordings. Every folder used before is
//! remembered, and the library, the recovery scan and the media player look
//! in all of them, so nothing recorded earlier disappears from the app.
//!
//! Stored in `settings.json` under `recordings_location`:
//! `{"folder": "<absolute path>" | null, "previous": ["<path>", …]}`.
//! `folder` null (or the key missing) is the app data folder.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_store::StoreExt;

use crate::commands::SETTINGS_STORE;

const STORE_KEY: &str = "recordings_location";
/// Local takes, one folder per take.
pub const LOCAL_FOLDER: &str = "local-recordings";
/// Instant takes until they finish uploading (and ones left to recover).
pub const CLOUD_FOLDER: &str = "recordings";
/// Earlier folders kept for lookups. Old entries fall off the end.
const MAX_PREVIOUS: usize = 16;
/// The folder a drive picked from the list gets.
const DRIVE_FOLDER: &str = "Clipy";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    folder: Option<PathBuf>,
    #[serde(default)]
    previous: Vec<PathBuf>,
    /// The top of the file system `folder` was on when it was chosen, when
    /// that is not the root one (a disk mounted at `/mnt/data`). An empty
    /// mount point stays behind when its disk is unmounted, so a take checks
    /// that this is still a mount point before writing. Unix only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mount: Option<PathBuf>,
}

impl Stored {
    fn from_value(value: Option<&serde_json::Value>) -> Self {
        let mut stored: Stored = value
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        // Only absolute paths count: a relative one would resolve against
        // whatever the working directory happens to be.
        stored.folder = stored.folder.filter(|path| path.is_absolute());
        stored.previous.retain(|path| path.is_absolute());
        stored.mount = stored
            .mount
            .filter(|path| path.is_absolute() && stored.folder.is_some());
        stored
    }

    /// `next` becomes the folder; the one it replaces is remembered.
    fn switch_to(&self, next: Option<PathBuf>, default: &Path) -> Stored {
        let old = self.folder.clone().unwrap_or_else(|| default.to_path_buf());
        let new = next.clone().unwrap_or_else(|| default.to_path_buf());
        let mut previous = vec![old];
        previous.extend(self.previous.iter().cloned());
        let mut kept: Vec<PathBuf> = Vec::new();
        for path in previous {
            // The app data folder is always searched, and the new folder is
            // current, so neither needs a place in the list.
            if same_path(&path, &new) || same_path(&path, default) {
                continue;
            }
            if kept.iter().any(|seen| same_path(seen, &path)) {
                continue;
            }
            kept.push(path);
        }
        kept.truncate(MAX_PREVIOUS);
        Stored {
            folder: next.filter(|path| !same_path(path, default)),
            previous: kept,
            mount: None,
        }
    }
}

/// Windows paths compare without case; elsewhere exactly.
fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// The current folder first, then earlier ones, then the app data folder,
/// each once.
fn ordered_bases(stored: &Stored, default: &Path) -> Vec<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    let current = stored.folder.clone().unwrap_or_else(|| default.to_path_buf());
    for path in std::iter::once(current)
        .chain(stored.previous.iter().cloned())
        .chain(std::iter::once(default.to_path_buf()))
    {
        if !bases.iter().any(|seen| same_path(seen, &path)) {
            bases.push(path);
        }
    }
    bases
}

fn load<R: Runtime>(app: &AppHandle<R>) -> Stored {
    let value = app.store(SETTINGS_STORE).ok().and_then(|store| store.get(STORE_KEY));
    Stored::from_value(value.as_ref())
}

fn save<R: Runtime>(app: &AppHandle<R>, stored: &Stored) -> Result<()> {
    let store = app.store(SETTINGS_STORE).context("open the settings file")?;
    store.set(STORE_KEY, serde_json::to_value(stored)?);
    store.save().context("save the settings file")?;
    Ok(())
}

fn app_data<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf> {
    app.path().app_data_dir().context("resolve the app data folder")
}

/// The folder new recordings go to (it holds `local-recordings` and
/// `recordings`).
pub fn base<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf> {
    match load(app).folder {
        Some(folder) => Ok(folder),
        None => app_data(app),
    }
}

/// Where a new Local take's folder goes.
pub fn local_root<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf> {
    Ok(base(app)?.join(LOCAL_FOLDER))
}

/// Every folder that may hold recordings, the current one first.
pub fn bases<R: Runtime>(app: &AppHandle<R>) -> Vec<PathBuf> {
    match app_data(app) {
        Ok(default) => ordered_bases(&load(app), &default),
        Err(_) => load(app).folder.into_iter().collect(),
    }
}

/// Every `local-recordings` folder, the current one first.
pub fn local_roots<R: Runtime>(app: &AppHandle<R>) -> Vec<PathBuf> {
    bases(app).into_iter().map(|base| base.join(LOCAL_FOLDER)).collect()
}

/// Every `recordings` folder, the current one first.
pub fn cloud_roots<R: Runtime>(app: &AppHandle<R>) -> Vec<PathBuf> {
    bases(app).into_iter().map(|base| base.join(CLOUD_FOLDER)).collect()
}

/// A Local take's folder: wherever it already is, else in the current
/// folder (a take being started).
pub fn find_local<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<PathBuf> {
    for root in local_roots(app) {
        let dir = root.join(id);
        if dir.is_dir() {
            return Ok(dir);
        }
    }
    Ok(local_root(app)?.join(id))
}

/// Makes the folder a new take goes in, with a message that says what to do
/// when a chosen folder cannot be reached (a drive that was unplugged).
pub fn prepare_root<R: Runtime>(app: &AppHandle<R>, folder: &str) -> Result<PathBuf> {
    let stored = load(app);
    let base = match &stored.folder {
        Some(folder) => folder.clone(),
        None => app_data(app)?,
    };
    if let Err(message) = reachable(&stored) {
        bail!(message);
    }
    let root = base.join(folder);
    std::fs::create_dir_all(&root).with_context(|| {
        if stored.folder.is_some() {
            unavailable_message(&base)
        } else {
            "create recordings dir".to_string()
        }
    })?;
    Ok(root)
}

/// Whether a chosen folder can be written to without landing on the wrong
/// drive. It must already exist (creating it again could put it on the
/// system drive under a missing drive's mount point), and the disk it was
/// chosen on must still be mounted (an empty mount point stays behind).
fn reachable(stored: &Stored) -> Result<(), String> {
    let Some(folder) = &stored.folder else {
        return Ok(());
    };
    if !folder.is_dir() || stored.mount.as_deref().is_some_and(|mount| !still_mounted(mount)) {
        return Err(unavailable_message(folder));
    }
    Ok(())
}

/// The top of the file system `path` is on, when that is not the root one:
/// `/mnt/data` for `/mnt/data/Clipy` when a disk is mounted there.
#[cfg(unix)]
fn mount_root(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let path = std::fs::canonicalize(path).ok()?;
    let device = std::fs::metadata(&path).ok()?.dev();
    let mut top = path;
    while let Some(parent) = top.parent() {
        match std::fs::metadata(parent) {
            Ok(meta) if meta.dev() == device => top = parent.to_path_buf(),
            _ => break,
        }
    }
    top.parent().is_some().then_some(top)
}

#[cfg(not(unix))]
fn mount_root(_path: &Path) -> Option<PathBuf> {
    // A Windows drive letter goes away with its drive.
    None
}

/// Whether `mount` is still a mount point: on another device than its parent.
#[cfg(unix)]
fn still_mounted(mount: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(meta), Some(parent)) = (std::fs::metadata(mount), mount.parent()) else {
        return false;
    };
    std::fs::metadata(parent).is_ok_and(|parent| parent.dev() != meta.dev())
}

#[cfg(not(unix))]
fn still_mounted(mount: &Path) -> bool {
    mount.is_dir()
}

fn unavailable_message(base: &Path) -> String {
    format!(
        "Clipy can't reach {}, where recordings are saved. Connect that drive, or choose another folder in Settings, Video & audio, Save recordings to.",
        base.display()
    )
}

/// Lets the webview's asset protocol read every recordings folder (the
/// bundled scope only covers the app data folder).
pub fn allow_in_asset_scope<R: Runtime>(app: &AppHandle<R>) {
    let scope = app.asset_protocol_scope();
    for base in bases(app) {
        for folder in [LOCAL_FOLDER, CLOUD_FOLDER] {
            if let Err(err) = scope.allow_directory(base.join(folder), true) {
                tracing::debug!("asset scope for a recordings folder: {err}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingsLocationDto {
    /// The folder new recordings go to.
    pub path: String,
    /// Clipy's own folder, not one the user chose.
    pub is_default: bool,
    /// Free space where new recordings go. Absent when it cannot be read.
    pub free_bytes: Option<u64>,
    /// What a recording needs free to start.
    pub needs_bytes: u64,
    pub volumes: Vec<VolumeDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeDto {
    /// "Local Disk (C:)", "Data (D:)", "Macintosh HD", "Backup".
    pub name: String,
    /// The drive or mount point.
    pub mount: String,
    /// The folder picking this drive saves to. Absent for the drive that
    /// holds Clipy's own folder: picking it goes back to the default.
    pub folder: Option<String>,
    pub free_bytes: u64,
    pub total_bytes: u64,
    /// New recordings go to this drive now.
    pub current: bool,
    /// Holds Clipy's own folder.
    pub holds_default: bool,
}

fn dto<R: Runtime>(app: &AppHandle<R>) -> Result<RecordingsLocationDto> {
    let default = app_data(app)?;
    let stored = load(app);
    let path = stored.folder.clone().unwrap_or_else(|| default.clone());
    let free_bytes = fs2::available_space(existing_ancestor(&path)).ok();
    let mounts = volumes::list_mounts();
    let default_mount = volumes::owner_of(&mounts, &default);
    let current_mount = volumes::owner_of(&mounts, &path);
    let volumes = volumes::list(&mounts)
        .into_iter()
        .filter_map(|volume| {
            let holds_default = default_mount
                .as_deref()
                .is_some_and(|mount| same_path(mount, &volume.mount));
            // A drive the user cannot write to (the root file system when
            // home is its own disk) is only listed when it holds Clipy's
            // own folder.
            if !holds_default && !writable(&volume.mount) {
                return None;
            }
            Some(VolumeDto {
                folder: (!holds_default)
                    .then(|| volume.mount.join(DRIVE_FOLDER).to_string_lossy().into_owned()),
                current: current_mount
                    .as_deref()
                    .is_some_and(|mount| same_path(mount, &volume.mount)),
                holds_default,
                name: volume.name,
                mount: volume.mount.to_string_lossy().into_owned(),
                free_bytes: volume.free_bytes,
                total_bytes: volume.total_bytes,
            })
        })
        .collect();
    Ok(RecordingsLocationDto {
        path: path.to_string_lossy().into_owned(),
        is_default: stored.folder.is_none(),
        free_bytes,
        needs_bytes: crate::recording::MIN_RECORDING_FREE_BYTES,
        volumes,
    })
}

/// The nearest folder of `path` that exists, for a free-space reading.
fn existing_ancestor(path: &Path) -> &Path {
    let mut current = path;
    while !current.exists() {
        match current.parent() {
            Some(parent) => current = parent,
            None => break,
        }
    }
    current
}

#[tauri::command]
pub async fn get_recordings_location(app: AppHandle) -> Result<RecordingsLocationDto, String> {
    tauri::async_runtime::spawn_blocking(move || dto(&app))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| format!("{err:#}"))
}

/// `path` null goes back to Clipy's own folder. Otherwise the folder is
/// made if needed and checked for writing before it is saved.
#[tauri::command]
pub async fn set_recordings_location(
    app: AppHandle,
    path: Option<String>,
) -> Result<RecordingsLocationDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        set(&app, path.map(PathBuf::from))?;
        dto(&app)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| format!("{err:#}"))
}

fn set<R: Runtime>(app: &AppHandle<R>, path: Option<PathBuf>) -> Result<()> {
    let default = app_data(app)?;
    let next = match path {
        None => None,
        Some(path) => {
            if !path.is_absolute() {
                bail!("Choose a full folder path.");
            }
            if same_path(&path, &default) {
                None
            } else {
                check_folder(app, &path)?;
                Some(path)
            }
        }
    };
    let stored = load(app);
    let mut updated = stored.switch_to(next, &default);
    updated.mount = updated.folder.as_deref().and_then(mount_root);
    if updated != stored {
        save(app, &updated).map_err(|_| anyhow::anyhow!("Could not save the settings file."))?;
        tracing::info!(
            custom = updated.folder.is_some(),
            previous = updated.previous.len(),
            "recordings location changed"
        );
    }
    allow_in_asset_scope(app);
    Ok(())
}

/// Refuses a folder Clipy cannot write to, or one inside a folder Clipy
/// already keeps recordings in (the sweeps would see it as a take).
fn check_folder<R: Runtime>(app: &AppHandle<R>, path: &Path) -> Result<()> {
    for base in bases(app) {
        for folder in [LOCAL_FOLDER, CLOUD_FOLDER] {
            if path.starts_with(base.join(folder)) {
                bail!("That folder is inside one Clipy already uses. Choose another.");
            }
        }
    }
    std::fs::create_dir_all(path)
        .with_context(|| format!("Clipy can't create {}.", path.display()))?;
    let probe = path.join(format!(".clipy-write-check-{}", uuid::Uuid::new_v4()));
    std::fs::write(&probe, b"ok")
        .with_context(|| format!("Clipy can't save files in {}.", path.display()))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// Opens the folder new recordings go to in the file manager.
#[tauri::command]
pub async fn open_recordings_location(app: AppHandle) -> Result<(), String> {
    let stored = load(&app);
    // Never recreate a chosen folder: on a drive that is not connected that
    // would put it on the system drive under the mount point, and the next
    // take would quietly record there.
    reachable(&stored)?;
    let base = match stored.folder {
        Some(folder) => folder,
        None => {
            let base = app_data(&app).map_err(|err| format!("{err:#}"))?;
            std::fs::create_dir_all(&base).map_err(|err| format!("{err}"))?;
            base
        }
    };
    crate::local::open_folder(&base).map_err(|err| format!("{err:#}"))
}

// ---------------------------------------------------------------------------
// Drives
// ---------------------------------------------------------------------------

mod volumes {
    use std::path::{Path, PathBuf};

    pub struct Volume {
        pub name: String,
        pub mount: PathBuf,
        pub free_bytes: u64,
        pub total_bytes: u64,
    }

    /// Drives a user would save recordings to: fixed and removable drives
    /// they can write to, never system, network or pseudo file systems.
    pub fn list(mounts: &[(PathBuf, String)]) -> Vec<Volume> {
        let mut volumes: Vec<Volume> = mounts
            .iter()
            .filter_map(|(mount, name)| {
                let total_bytes = fs2::total_space(mount).ok()?;
                let free_bytes = fs2::available_space(mount).ok()?;
                (total_bytes > 0).then(|| Volume {
                    name: name.clone(),
                    mount: mount.clone(),
                    free_bytes,
                    total_bytes,
                })
            })
            .collect();
        volumes.dedup_by(|a, b| a.mount == b.mount);
        volumes
    }

    /// The mount point `path` is on: the longest mount that is a prefix.
    pub fn owner_of(mounts: &[(PathBuf, String)], path: &Path) -> Option<PathBuf> {
        let lowered;
        let path = if cfg!(windows) {
            lowered = PathBuf::from(path.to_string_lossy().to_lowercase());
            lowered.as_path()
        } else {
            path
        };
        mounts
            .iter()
            .map(|(mount, _)| mount)
            .filter(|mount| {
                if cfg!(windows) {
                    path.starts_with(mount.to_string_lossy().to_lowercase())
                } else {
                    path.starts_with(mount)
                }
            })
            .max_by_key(|mount| mount.as_os_str().len())
            .cloned()
    }

    #[cfg(target_os = "windows")]
    pub fn list_mounts() -> Vec<(PathBuf, String)> {
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        };
        // GetDriveTypeW: 2 removable, 3 fixed. Network, CD and RAM drives
        // are left out.
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_FIXED: u32 = 3;
        // SAFETY: no arguments; returns a bit mask of drive letters.
        let mask = unsafe { GetLogicalDrives() };
        let mut mounts = Vec::new();
        for index in 0..26u32 {
            if mask & (1 << index) == 0 {
                continue;
            }
            let letter = char::from(b'A' + index as u8);
            let root = format!("{letter}:\\");
            let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives
            // both calls; the label buffer is a local array of the size given.
            let kind = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
            if kind != DRIVE_FIXED && kind != DRIVE_REMOVABLE {
                continue;
            }
            let mut label = [0u16; 261];
            let named = unsafe {
                GetVolumeInformationW(
                    PCWSTR(wide.as_ptr()),
                    Some(&mut label),
                    None,
                    None,
                    None,
                    None,
                )
            }
            .is_ok();
            let label = if named {
                let len = label.iter().position(|&c| c == 0).unwrap_or(label.len());
                String::from_utf16_lossy(&label[..len])
            } else {
                String::new()
            };
            let label = if label.trim().is_empty() {
                if kind == DRIVE_REMOVABLE { "USB Drive" } else { "Local Disk" }.to_string()
            } else {
                label
            };
            mounts.push((PathBuf::from(root), format!("{label} ({letter}:)")));
        }
        mounts
    }

    #[cfg(target_os = "macos")]
    pub fn list_mounts() -> Vec<(PathBuf, String)> {
        use std::os::unix::fs::MetadataExt;
        let mut mounts = vec![(PathBuf::from("/"), startup_disk_name())];
        let root_dev = std::fs::metadata("/").map(|m| m.dev()).ok();
        if let Ok(entries) = std::fs::read_dir("/Volumes") {
            for entry in entries.flatten() {
                let path = entry.path();
                // The startup disk shows up as a link to "/".
                let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
                if !meta.is_dir() || Some(meta.dev()) == root_dev {
                    continue;
                }
                if !super::writable(&path) || network_volume(&path) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                mounts.push((path, name));
            }
        }
        mounts
    }

    /// SMB, AFP, NFS and WebDAV shares: too slow and too easily lost to
    /// stream a recording to.
    #[cfg(target_os = "macos")]
    fn network_volume(path: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return true;
        };
        // SAFETY: `c_path` is NUL-terminated and `stat` is a zeroed local the
        // call fills in; the type name is read only after success.
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } != 0 {
            return true;
        }
        if stat.f_flags & libc::MNT_LOCAL as u32 == 0 {
            return true;
        }
        false
    }

    #[cfg(target_os = "macos")]
    fn startup_disk_name() -> String {
        // The link in /Volumes that points at "/" carries the disk's name.
        std::fs::read_dir("/Volumes")
            .ok()
            .and_then(|entries| {
                entries.flatten().find_map(|entry| {
                    let target = std::fs::read_link(entry.path()).ok()?;
                    (target == Path::new("/"))
                        .then(|| entry.file_name().to_string_lossy().into_owned())
                })
            })
            .unwrap_or_else(|| "Macintosh HD".to_string())
    }

    #[cfg(target_os = "linux")]
    pub fn list_mounts() -> Vec<(PathBuf, String)> {
        let table = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        super::linux_mounts(&table, home.as_deref())
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    pub fn list_mounts() -> Vec<(PathBuf, String)> {
        Vec::new()
    }
}

/// Windows answers this when the folder is made and checked
/// (`check_folder`); listing never refuses a drive there.
#[cfg(not(unix))]
fn writable(_path: &Path) -> bool {
    true
}

#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c_path` is a valid NUL-terminated string for the call.
    unsafe { libc::access(c_path.as_ptr(), libc::W_OK) == 0 }
}

/// The drives in a Linux mount table worth offering: the root file system,
/// the home folder's own file system when it is separate, and disks mounted
/// under /media, /run/media and /mnt. Pure, so it is tested anywhere.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn linux_mounts(table: &str, home: Option<&Path>) -> Vec<(PathBuf, String)> {
    const DISK_FS: &[&str] = &[
        "ext2", "ext3", "ext4", "btrfs", "xfs", "f2fs", "zfs", "vfat", "exfat", "ntfs", "ntfs3",
        "fuseblk", "bcachefs", "jfs", "reiserfs",
    ];
    // Disk file systems in table order, mount points unescaped (the table
    // writes spaces, tabs and backslashes as octal).
    let disks: Vec<String> = table
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (_device, mount, fs) = (fields.next()?, fields.next()?, fields.next()?);
            DISK_FS.contains(&fs).then(|| {
                mount
                    .replace("\\040", " ")
                    .replace("\\011", "\t")
                    .replace("\\134", "\\")
            })
        })
        .collect();
    // The file system holding the home folder, when it is not the root one:
    // the deepest mount the home folder sits in (`/home` for `/home/user`).
    let home_mount: Option<PathBuf> = home.and_then(|home| {
        disks
            .iter()
            .map(PathBuf::from)
            .filter(|mount| mount != Path::new("/") && home.starts_with(mount))
            .max_by_key(|mount| mount.components().count())
    });
    let mut mounts: Vec<(PathBuf, String)> = Vec::new();
    for mount in disks {
        let path = PathBuf::from(&mount);
        let name = if mount == "/" {
            "Computer".to_string()
        } else if home_mount.as_deref() == Some(path.as_path()) {
            "Home".to_string()
        } else if ["/media/", "/run/media/", "/mnt/"]
            .iter()
            .any(|prefix| mount.starts_with(prefix))
        {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| mount.clone())
        } else {
            continue;
        };
        if !mounts.iter().any(|(seen, _)| seen == &path) {
            mounts.push((path, name));
        }
    }
    mounts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(path: &str) -> PathBuf {
        PathBuf::from(path)
    }

    #[test]
    fn a_new_folder_remembers_the_one_it_replaces() {
        let default = p("/data/clipy");
        let start = Stored::default();
        let moved = start.switch_to(Some(p("/mnt/big/Clipy")), &default);
        assert_eq!(moved.folder, Some(p("/mnt/big/Clipy")));
        // The app data folder is always searched, so it is not listed.
        assert!(moved.previous.is_empty());

        let again = moved.switch_to(Some(p("/media/usb/Clipy")), &default);
        assert_eq!(again.folder, Some(p("/media/usb/Clipy")));
        assert_eq!(again.previous, vec![p("/mnt/big/Clipy")]);

        // Back to the default: both chosen folders stay searchable.
        let back = again.switch_to(None, &default);
        assert_eq!(back.folder, None);
        assert_eq!(back.previous, vec![p("/media/usb/Clipy"), p("/mnt/big/Clipy")]);
        assert_eq!(
            ordered_bases(&back, &default),
            vec![default.clone(), p("/media/usb/Clipy"), p("/mnt/big/Clipy")]
        );
    }

    #[test]
    fn picking_an_earlier_folder_again_does_not_list_it_twice() {
        let default = p("/data/clipy");
        let stored = Stored {
            folder: Some(p("/b")),
            previous: vec![p("/a")],
            mount: None,
        };
        let back = stored.switch_to(Some(p("/a")), &default);
        assert_eq!(back.folder, Some(p("/a")));
        assert_eq!(back.previous, vec![p("/b")]);
        assert_eq!(
            ordered_bases(&back, &default),
            vec![p("/a"), p("/b"), default]
        );
    }

    #[test]
    fn choosing_the_app_data_folder_is_the_default() {
        let default = p("/data/clipy");
        let stored = Stored {
            folder: Some(p("/b")),
            previous: vec![],
            mount: None,
        };
        let back = stored.switch_to(Some(default.clone()), &default);
        assert_eq!(back.folder, None);
        assert_eq!(back.previous, vec![p("/b")]);
    }

    #[test]
    fn a_chosen_folder_must_exist_and_stay_on_its_disk() {
        let dir = std::env::temp_dir().join(format!("clipy-reach-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let chosen = |mount: Option<PathBuf>| Stored {
            folder: Some(dir.clone()),
            previous: vec![],
            mount,
        };
        // The default folder and a folder on the root file system.
        assert!(reachable(&Stored::default()).is_ok());
        assert!(reachable(&chosen(None)).is_ok());
        // The disk it was chosen on is still mounted.
        if let Some(mount) = mount_root(&dir) {
            assert!(still_mounted(&mount));
            assert!(reachable(&chosen(Some(mount))).is_ok());
        }
        // A mount point that is now an empty folder on its parent's disk.
        let empty = dir.join("mnt");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(!still_mounted(&empty) || cfg!(not(unix)));
        if cfg!(unix) {
            assert!(reachable(&chosen(Some(empty))).is_err());
        }
        // A folder that is gone.
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(reachable(&chosen(None)).is_err());
    }

    #[test]
    fn the_list_of_earlier_folders_is_capped() {
        let default = p("/data/clipy");
        let mut stored = Stored::default();
        for index in 0..(MAX_PREVIOUS + 5) {
            stored = stored.switch_to(Some(p(&format!("/f{index}"))), &default);
        }
        assert_eq!(stored.previous.len(), MAX_PREVIOUS);
        assert_eq!(stored.previous[0], p(&format!("/f{}", MAX_PREVIOUS + 3)));
    }

    #[test]
    fn relative_or_damaged_values_read_as_the_default() {
        assert_eq!(Stored::from_value(None), Stored::default());
        assert_eq!(
            Stored::from_value(Some(&serde_json::json!("nonsense"))),
            Stored::default()
        );
        // Windows paths are absolute only with a drive or a share.
        let absolute = if cfg!(windows) { r"C:\ok" } else { "/ok" };
        let stored = Stored::from_value(Some(&serde_json::json!({
            "folder": "relative/path",
            "previous": [absolute, "also/relative"]
        })));
        assert_eq!(stored.folder, None);
        assert_eq!(stored.previous, vec![p(absolute)]);
    }

    #[test]
    fn linux_offers_disks_not_system_mounts() {
        let table = "\
/dev/nvme0n1p2 / ext4 rw,relatime 0 0
proc /proc proc rw 0 0
tmpfs /run tmpfs rw 0 0
/dev/nvme0n1p3 /home/user ext4 rw 0 0
/dev/sda1 /media/user/Big\\040Disk exfat rw 0 0
/dev/sdb1 /run/media/user/USB vfat rw 0 0
/dev/sdc1 /mnt/data btrfs rw 0 0
/dev/nvme0n1p1 /boot/efi vfat rw 0 0
//server/share /mnt/share cifs rw 0 0
/dev/loop0 /snap/core/1 squashfs ro 0 0
";
        let mounts = linux_mounts(table, Some(Path::new("/home/user")));
        assert_eq!(
            mounts,
            vec![
                (p("/"), "Computer".to_string()),
                (p("/home/user"), "Home".to_string()),
                (p("/media/user/Big Disk"), "Big Disk".to_string()),
                (p("/run/media/user/USB"), "USB".to_string()),
                (p("/mnt/data"), "data".to_string()),
            ]
        );
    }

    #[test]
    fn a_separate_home_file_system_is_listed() {
        // `/home` is its own file system and the home folder sits inside it.
        let table = "\
/dev/nvme0n1p2 / ext4 rw 0 0
/dev/nvme0n1p3 /home ext4 rw 0 0
/dev/sdc1 /mnt/data btrfs rw 0 0
";
        assert_eq!(
            linux_mounts(table, Some(Path::new("/home/user"))),
            vec![
                (p("/"), "Computer".to_string()),
                (p("/home"), "Home".to_string()),
                (p("/mnt/data"), "data".to_string()),
            ]
        );
        // Only the deepest mount holding the home folder is Home.
        let nested = "/dev/a / ext4 rw 0 0\n/dev/b /home ext4 rw 0 0\n/dev/c /home/user xfs rw 0 0\n";
        assert_eq!(
            linux_mounts(nested, Some(Path::new("/home/user"))),
            vec![
                (p("/"), "Computer".to_string()),
                (p("/home/user"), "Home".to_string()),
            ]
        );
    }

    #[test]
    fn a_path_belongs_to_its_longest_mount() {
        let mounts = vec![
            (p("/"), "Computer".to_string()),
            (p("/media/user/Big Disk"), "Big Disk".to_string()),
        ];
        assert_eq!(
            volumes::owner_of(&mounts, Path::new("/media/user/Big Disk/Clipy")),
            Some(p("/media/user/Big Disk"))
        );
        assert_eq!(
            volumes::owner_of(&mounts, Path::new("/home/user/.local/share/clipy")),
            Some(p("/"))
        );
    }
}
