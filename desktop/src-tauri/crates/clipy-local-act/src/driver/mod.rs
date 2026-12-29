//! The computer-use driver: a separate program this crate installs, checks
//! and starts. It is Cua Driver (MIT, <https://github.com/trycua/cua>),
//! unchanged, one pinned version.

mod client;
mod install;

pub(crate) use client::{Client, DriverError, Reply};

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::{clipy_dir, DriverConfig};

/// The one driver version this crate works with.
pub const VERSION: &str = "0.84.1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DriverSource {
    /// Downloaded by [`install`], checked against the pinned hash.
    Installed,
    /// Named by the caller or `CLIPY_CUA_DRIVER`.
    Override,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverStatus {
    /// Is there a driver to start?
    pub ready: bool,
    pub path: Option<PathBuf>,
    pub version: String,
    pub source: Option<DriverSource>,
    /// Is there a download for this computer?
    pub supported: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "stage",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InstallProgress {
    /// `total` is None when the server does not say.
    Downloading {
        received: u64,
        total: Option<u64>,
    },
    Checking,
    Unpacking,
    Done,
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("there is no driver for this kind of computer")]
    Unsupported,
    #[error("the driver could not be downloaded ({0})")]
    Download(String),
    #[error("the downloaded driver is not the expected file, so it was not used")]
    WrongHash,
    #[error("the driver could not be unpacked ({0})")]
    Unpack(String),
}

/// `~/.config/clipy/computer`: the driver and its own private home.
pub(crate) fn computer_dir() -> PathBuf {
    clipy_dir().join("computer")
}

fn install_root(config: &DriverConfig) -> PathBuf {
    config
        .install_dir
        .clone()
        .unwrap_or_else(|| computer_dir().join("driver"))
}

/// The driver's own files: beside the installed versions, not in the user's
/// home.
pub(crate) fn home(config: &DriverConfig) -> PathBuf {
    let root = install_root(config);
    root.parent().unwrap_or(&root).join("home")
}

/// Is the driver installed, and where?
pub fn status(config: &DriverConfig) -> DriverStatus {
    let named = config.path.clone().or_else(|| {
        let path = std::env::var_os("CLIPY_CUA_DRIVER").filter(|v| !v.is_empty());
        path.map(PathBuf::from)
    });
    let source = if named.is_some() {
        DriverSource::Override
    } else {
        DriverSource::Installed
    };
    let path = named.unwrap_or_else(|| install::binary(&install_root(config).join(VERSION)));
    let ready = path.is_file();
    DriverStatus {
        ready,
        path: ready.then_some(path),
        version: VERSION.into(),
        source: ready.then_some(source),
        supported: install::asset().is_some(),
    }
}

/// Downloads the driver after the user agreed. Returns the binary's path.
/// Dropping the future cancels it. Needs a tokio runtime.
pub async fn install(
    config: &DriverConfig,
    progress: impl FnMut(InstallProgress),
) -> Result<PathBuf, InstallError> {
    let asset = install::asset().ok_or(InstallError::Unsupported)?;
    install::run(&asset, install::BASE_URL, &install_root(config), progress).await
}
