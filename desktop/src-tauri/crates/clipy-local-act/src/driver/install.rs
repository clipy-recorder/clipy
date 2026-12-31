//! Downloads one pinned archive, checks its hash, unpacks it beside its
//! destination and renames it into place.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::{InstallError, InstallProgress, VERSION};

pub(super) const BASE_URL: &str =
    "https://github.com/trycua/cua/releases/download/cua-driver-rs-v0.84.1";
/// The archives are 20 to 40 MB.
const MAX_ARCHIVE: usize = 200 * 1024 * 1024;
const MAX_UNPACKED: u64 = 600 * 1024 * 1024;

pub(super) struct Asset {
    pub target: &'static str,
    pub ext: &'static str,
    pub sha256: &'static str,
}

impl Asset {
    fn file(&self) -> String {
        format!("cua-driver-rs-{VERSION}-{}-cli.{}", self.target, self.ext)
    }
}

/// The archive for this computer. The `-cli` packages: the driver and its
/// licence, no installer.
pub(super) fn asset() -> Option<Asset> {
    asset_on(std::env::consts::OS, std::env::consts::ARCH)
}

fn asset_on(os: &str, arch: &str) -> Option<Asset> {
    let (target, ext, sha256) = match (os, arch) {
        ("macos", "aarch64") => (
            "darwin-arm64",
            "tar.gz",
            "2f5b54610ee9d72e81e377697edba34b207c2c7d22b84fbf6c9efbe4cbec4748",
        ),
        ("macos", "x86_64") => (
            "darwin-x86_64",
            "tar.gz",
            "f0bebd12f6fc74041ef4fa3cb3d4831a54fcf275e56caa5b63971f726a95d60c",
        ),
        ("linux", "x86_64") => (
            "linux-x86_64",
            "tar.gz",
            "bbf2727b15ca95eb37f37786846131b0d09938eb154af7414913735228f8c3da",
        ),
        ("linux", "aarch64") => (
            "linux-arm64",
            "tar.gz",
            "b7ced7288514e351677306f69f4d261762056e3980b40a90fc1e1d716a8b184d",
        ),
        ("windows", "x86_64") => (
            "windows-x86_64",
            "zip",
            "31780f43beae61b25a8f20d0af99fb7e19c0fcfd016c5ff9d08211d3a161f4a7",
        ),
        ("windows", "aarch64") => (
            "windows-arm64",
            "zip",
            "531d42cdb8c15f530598540f5782c7b2c96e12b9173772270a2d4e9f3a131587",
        ),
        _ => return None,
    };
    Some(Asset {
        target,
        ext,
        sha256,
    })
}

/// The driver inside an installed version. On a Mac the app bundle stays
/// whole: its signature covers the folder.
pub(super) fn binary(dir: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        dir.join("CuaDriver.app/Contents/MacOS/cua-driver")
    } else if cfg!(windows) {
        dir.join("cua-driver.exe")
    } else {
        dir.join("cua-driver")
    }
}

pub(super) async fn run(
    asset: &Asset,
    base_url: &str,
    root: &Path,
    mut progress: impl FnMut(InstallProgress),
) -> Result<PathBuf, InstallError> {
    let archive = download(&format!("{base_url}/{}", asset.file()), &mut progress).await?;
    progress(InstallProgress::Checking);
    if hex(&Sha256::digest(&archive)) != asset.sha256 {
        return Err(InstallError::WrongHash);
    }
    progress(InstallProgress::Unpacking);
    let dir = root.join(VERSION);
    let temp = Temp(root.join(format!(".{VERSION}-{:08x}", crate::folder::random_u32())));
    let (is_zip, to) = (asset.ext == "zip", temp.0.clone());
    let final_dir = dir.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
        if is_zip {
            unpack_zip(&archive, &to)?;
        } else {
            unpack_tar(&archive, &to)?;
        }
        let binary = binary(&to);
        if !binary.is_file() {
            return Err("the driver is not in the archive".into());
        }
        crate::folder::make_executable(&binary).map_err(|e| e.to_string())?;
        // An older copy of the same version goes away first.
        if final_dir.exists() {
            std::fs::remove_dir_all(&final_dir).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&to, &final_dir).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| InstallError::Unpack(e.to_string()))?
    .map_err(InstallError::Unpack)?;
    drop(temp);
    progress(InstallProgress::Done);
    Ok(binary(&dir))
}

/// A folder that goes away unless it was renamed.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn download(
    url: &str,
    progress: &mut impl FnMut(InstallProgress),
) -> Result<Vec<u8>, InstallError> {
    let failed = |e: reqwest::Error| {
        let why = match e.status() {
            Some(status) => format!("HTTP {}", status.as_u16()),
            None if e.is_timeout() => "it took too long".into(),
            None => "no connection".into(),
        };
        InstallError::Download(why)
    };
    // The release page answers with a redirect to its file host. The hash
    // decides whether what arrives is used.
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(failed)?;
    let mut response = client
        .get(url)
        .header("User-Agent", "clipy-local-act")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(failed)?;
    let total = response.content_length();
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if out.len() + chunk.len() > MAX_ARCHIVE {
            return Err(InstallError::Download("the file is too large".into()));
        }
        out.extend_from_slice(&chunk);
        progress(InstallProgress::Downloading {
            received: out.len() as u64,
            total,
        });
    }
    Ok(out)
}

/// Where an archive entry goes. The Mac and Windows archives hold one folder
/// named after the release, which is left out. None: skip it.
fn place(path: &Path, to: &Path) -> Result<Option<PathBuf>, String> {
    let mut parts = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(p) => parts.push(p),
            Component::CurDir => {}
            _ => return Err("the archive points outside its folder".into()),
        }
    }
    let top = parts.first().and_then(|p| p.to_str()).unwrap_or("");
    if top.starts_with("cua-driver-rs-") {
        parts.remove(0);
    }
    Ok((!parts.is_empty()).then(|| parts.iter().fold(to.to_path_buf(), |dir, p| dir.join(p))))
}

fn unpack_tar(archive: &[u8], to: &Path) -> Result<(), String> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive).take(MAX_UNPACKED));
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        let Some(out) = place(&path, to)? else {
            continue;
        };
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else if kind.is_file() {
            let mode = entry.header().mode().unwrap_or(0o644);
            write(&out, &mut entry)?;
            if mode & 0o111 != 0 {
                crate::folder::make_executable(&out).map_err(|e| e.to_string())?;
            }
        } else {
            // The pinned archives hold no links.
            return Err("the archive holds something other than files".into());
        }
    }
    Ok(())
}

fn unpack_zip(archive: &[u8], to: &Path) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(out) = place(Path::new(&entry.name().replace('\\', "/")), to)? else {
            continue;
        };
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else {
            write(&out, &mut entry)?;
        }
    }
    Ok(())
}

fn write(out: &Path, from: &mut impl Read) -> Result<(), String> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut file = std::fs::File::create_new(out).map_err(|e| e.to_string())?;
    std::io::copy(&mut from.take(MAX_UNPACKED), &mut file).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Serves one file once.
    async fn serve(body: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(&body).await;
        });
        url
    }

    fn tar(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, body) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o755);
            // Written past the checks of `append_data`, as an attacker would.
            header.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_cksum();
            tar.append(&header, *body).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn asset_for(archive: &[u8]) -> Asset {
        Asset {
            target: "test",
            ext: "tar.gz",
            sha256: Box::leak(hex(&Sha256::digest(archive)).into_boxed_str()),
        }
    }

    fn driver_name() -> String {
        let dir = Path::new("cua-driver-rs-x-cli");
        binary(dir).to_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn a_checked_archive_is_put_in_place_whole() {
        let archive = tar(&[
            (&driver_name(), b"#!"),
            ("cua-driver-rs-x-cli/LICENSE", b"MIT"),
        ]);
        let url = serve(archive.clone()).await;
        let root = tempfile::tempdir().unwrap();
        let mut stages = Vec::new();
        let path = run(&asset_for(&archive), &url, root.path(), |p| stages.push(p))
            .await
            .unwrap();
        assert!(path.is_file());
        assert_eq!(
            std::fs::read(root.path().join(VERSION).join("LICENSE")).unwrap(),
            b"MIT"
        );
        assert!(matches!(stages[0], InstallProgress::Downloading { .. }));
        assert_eq!(stages.last(), Some(&InstallProgress::Done));
        // Nothing left behind.
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn another_file_is_never_unpacked() {
        let url = serve(tar(&[(&driver_name(), b"not it")])).await;
        let root = tempfile::tempdir().unwrap();
        let asset = asset_for(b"what was expected");
        let result = run(&asset, &url, root.path(), |_| {}).await;
        assert!(matches!(result, Err(InstallError::WrongHash)));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn an_archive_cannot_write_outside_its_folder() {
        let archive = tar(&[(&driver_name(), b"#!"), ("../../evil", b"x")]);
        let url = serve(archive.clone()).await;
        let root = tempfile::tempdir().unwrap();
        let inner = root.path().join("a/b");
        let result = run(&asset_for(&archive), &url, &inner, |_| {}).await;
        assert!(matches!(result, Err(InstallError::Unpack(_))));
        assert!(!root.path().join("evil").exists() && !root.path().join("a/evil").exists());
        assert!(!inner.join(VERSION).exists());
    }

    #[test]
    fn there_is_a_download_for_this_computer() {
        let asset = asset().expect("a supported computer");
        assert_eq!(asset.sha256.len(), 64);
        assert!(asset.file().starts_with("cua-driver-rs-0.84.1-"));
    }

    /// `CLIPY_ACT_TEST_ARCHIVES`: a folder with published archives, to check
    /// the pinned hashes and the paths inside them against the real files.
    #[test]
    fn the_published_archives_match() {
        let Some(dir) = std::env::var_os("CLIPY_ACT_TEST_ARCHIVES").map(PathBuf::from) else {
            use std::io::Write;
            let note =
                b"\n*** SKIPPED the published archives: CLIPY_ACT_TEST_ARCHIVES is not set\n";
            let _ = std::io::stderr().write_all(note);
            return;
        };
        let mut found = 0;
        for (os, arch) in [
            ("macos", "aarch64"),
            ("linux", "x86_64"),
            ("windows", "x86_64"),
        ] {
            let asset = asset_on(os, arch).unwrap();
            let file = dir.join(format!("{}-cli.{}", asset.target, asset.ext));
            let Ok(archive) = std::fs::read(file) else {
                continue;
            };
            assert_eq!(hex(&Sha256::digest(&archive)), asset.sha256, "{os}");
            let to = tempfile::tempdir().unwrap();
            match asset.ext {
                "zip" => unpack_zip(&archive, to.path()).unwrap(),
                _ => unpack_tar(&archive, to.path()).unwrap(),
            }
            let program = match os {
                "macos" => "CuaDriver.app/Contents/MacOS/cua-driver",
                "windows" => "cua-driver.exe",
                _ => "cua-driver",
            };
            for file in [program, "LICENSE", "THIRD_PARTY_NOTICES.md"] {
                assert!(to.path().join(file).is_file(), "{os}: {file}");
            }
            found += 1;
        }
        assert!(found > 0, "no archive there");
    }
}
