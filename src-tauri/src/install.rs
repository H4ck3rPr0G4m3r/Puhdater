//! Download, verify and run an app's installer; and Puhdater's self-update.

use crate::catalog::App;
use crate::github::{self, Asset};
use crate::registry;
use crate::winapi::{self, RunError};
use futures_util::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub repo: String,
    /// downloading | verifying | closing | installing
    pub stage: &'static str,
    pub received: u64,
    pub total: u64,
}

/// Only ever download from GitHub release URLs for repos owned by OWNER.
fn trusted_url(url: &str) -> bool {
    let prefix = format!("https://github.com/{}/", github::OWNER);
    url.starts_with(&prefix) && url.contains("/releases/download/")
}

/// Stream `asset` into `dest`, then check the bytes that actually landed on
/// disk (size and SHA-256) against what GitHub published. The file is only
/// renamed into place once it checks out.
pub async fn download(
    asset: &Asset,
    dest: &Path,
    mut progress: impl FnMut(&'static str, u64, u64),
) -> Result<(), String> {
    if !trusted_url(&asset.browser_download_url) {
        return Err("Refusing to download from an unexpected address".into());
    }
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir).await.map_err(|e| format!("Can't write the download: {e}"))?;
    }
    let part = dest.with_extension("part");
    let result = fetch(asset, &part, &mut progress).await;
    let result = match result {
        Ok(()) => {
            progress("verifying", asset.size, asset.size);
            verify(asset, &part).await
        }
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => {
            let _ = tokio::fs::remove_file(dest).await;
            tokio::fs::rename(&part, dest).await.map_err(|e| format!("Can't write the download: {e}"))
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            Err(e)
        }
    }
}

/// How long a download may sit without receiving a single byte.
const STALL: Duration = Duration::from_secs(30);

async fn fetch(asset: &Asset, part: &Path, progress: &mut impl FnMut(&'static str, u64, u64)) -> Result<(), String> {
    let resp = github::client()
        .get(&asset.browser_download_url)
        .send()
        .await
        .map_err(|_| "Download failed: can't reach GitHub".to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Download failed (GitHub answered {})", resp.status().as_u16()));
    }
    let total = resp.content_length().unwrap_or(asset.size);
    let write_err = |e: std::io::Error| format!("Can't write the download: {e}");
    let mut file = tokio::fs::File::create(part).await.map_err(write_err)?;
    let mut received = 0u64;
    let mut last = Instant::now() - Duration::from_secs(1);
    let mut stream = resp.bytes_stream();
    loop {
        let next = tokio::time::timeout(STALL, stream.next())
            .await
            .map_err(|_| "The download stalled. Check your connection and try again.".to_string())?;
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|_| "Download interrupted. Check your connection and try again.".to_string())?;
        file.write_all(&chunk).await.map_err(write_err)?;
        received += chunk.len() as u64;
        if last.elapsed() >= Duration::from_millis(80) {
            progress("downloading", received, total);
            last = Instant::now();
        }
    }
    // A failed final write can surface here (e.g. disk full), so don't ignore it.
    file.flush().await.map_err(write_err)?;
    file.sync_all().await.map_err(write_err)?;
    Ok(())
}

/// Hash the file as it is on disk, not the bytes as they arrived.
async fn verify(asset: &Asset, path: &Path) -> Result<(), String> {
    let path = path.to_path_buf();
    let (len, hash) = tokio::task::spawn_blocking(move || -> std::io::Result<(u64, String)> {
        let mut f = std::fs::File::open(&path)?;
        let mut h = Sha256::new();
        let len = std::io::copy(&mut f, &mut h)?;
        Ok((len, hex::encode(h.finalize())))
    })
    .await
    .map_err(|_| "Couldn't check the download".to_string())?
    .map_err(|e| format!("Couldn't check the download: {e}"))?;
    if len != asset.size {
        return Err("The download was incomplete. Try again.".into());
    }
    match asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) {
        Some(want) if !hash.eq_ignore_ascii_case(want) => {
            Err("The download doesn't match the file GitHub published, so it wasn't run. Try again.".into())
        }
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Nsis,
    Inno,
    Msi,
    Unknown,
}

fn detect(path: &Path) -> Kind {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("msi")) {
        return Kind::Msi;
    }
    let Ok(bytes) = std::fs::read(path) else { return Kind::Unknown };
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    if has(b"Inno Setup") {
        Kind::Inno
    } else if has(b"Nullsoft") {
        Kind::Nsis
    } else {
        Kind::Unknown
    }
}

pub enum Outcome {
    Done,
    /// The installer finished but Windows doesn't show the new version.
    Unchanged,
    Cancelled,
}

/// The folder whose processes belong to this app: InstallLocation, but only
/// if the folder is named exactly after the app (`C:\\Boarder`,
/// `...\\AppData\\Local\\Boarder`), never something broad like Program Files
/// or a shared folder such as `C:\\Boarder Tools`.
fn app_dir(app: &App) -> Option<String> {
    let loc = app.installed.as_ref()?.install_location.clone()?;
    let last = Path::new(&loc).file_name()?.to_string_lossy().into_owned();
    let want = registry::normalize(&app.repo);
    (registry::normalize(&last) == want).then_some(loc)
}

pub fn running(app: &App) -> bool {
    let Some(inst) = &app.installed else { return false };
    if app.is_self {
        return false;
    }
    !winapi::find_processes(inst.exe.as_deref(), app_dir(app).as_deref()).is_empty()
}

pub async fn install(
    app: &App,
    downloads: &Path,
    close_first: bool,
    mut progress: impl FnMut(&'static str, u64, u64),
) -> Result<Outcome, String> {
    let exe = app.installed.as_ref().and_then(|i| i.exe.clone());
    let dir = app_dir(app);
    let running_images: Vec<String> = if app.is_self || app.installed.is_none() {
        vec![]
    } else {
        winapi::find_processes(exe.as_deref(), dir.as_deref()).into_iter().map(|(_, path)| path).collect()
    };
    let was_running = !running_images.is_empty();
    if was_running && !close_first {
        return Err("RUNNING".into());
    }

    // A private folder per install, so two downloads (or two Puhdater
    // windows) can never touch each other's files.
    let stage = downloads.join(format!("{}-{}", std::process::id(), github::now_ms()));
    let dest = stage.join(&app.asset.name);
    let result = install_from(app, &dest, was_running, exe.as_deref(), dir.as_deref(), &running_images, &mut progress).await;
    let _ = tokio::fs::remove_dir_all(&stage).await;
    result
}

async fn install_from(
    app: &App,
    dest: &Path,
    was_running: bool,
    exe: Option<&str>,
    dir: Option<&str>,
    running_images: &[String],
    progress: &mut impl FnMut(&'static str, u64, u64),
) -> Result<Outcome, String> {
    download(&app.asset, dest, &mut *progress).await?;

    if was_running {
        progress("closing", 0, 0);
        winapi::close_processes(exe, dir).await;
    }

    progress("installing", 0, 0);
    let kind = detect(dest);
    let (file, args): (PathBuf, String) = match kind {
        // Tauri's NSIS template reads /P as passive mode (progress only, no
        // prompts). Other NSIS installers ignore it and show their normal UI.
        Kind::Nsis => (dest.to_path_buf(), "/P".into()),
        Kind::Inno => (dest.to_path_buf(), "/SILENT /SUPPRESSMSGBOXES /NORESTART /SP-".into()),
        // Absolute path: never let the search order pick some other msiexec.
        Kind::Msi => (system32("msiexec.exe"), format!("/i \"{}\" /passive /norestart", dest.display())),
        Kind::Unknown => (dest.to_path_buf(), String::new()),
    };
    let run = tokio::task::spawn_blocking(move || winapi::run_and_wait(&file, &args))
        .await
        .map_err(|_| "The installer stopped unexpectedly".to_string())?;
    let code = match run {
        Ok(code) => code,
        Err(RunError::Cancelled) => return Ok(Outcome::Cancelled),
        Err(RunError::Failed(msg)) => return Err(msg),
    };

    let mut after = app.clone();
    after.refresh_installed(&registry::scan());
    let before = app.installed.as_ref().and_then(|i| i.version_text.clone());
    let now = after.installed.as_ref().and_then(|i| i.version_text.clone());
    let changed = after.installed.is_some() && (app.installed.is_none() || (now.is_some() && now != before));
    let reached_latest = matches!(after.status(), crate::catalog::Status::Current);

    // Relaunch an app we closed, so updating doesn't cost the user their
    // session. Only an exe that was actually running, never an uninstaller.
    if was_running {
        if let Some(exe) = after.installed.as_ref().and_then(|i| i.exe.clone()) {
            let name = Path::new(&exe).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            let was_one = running_images.iter().any(|p| p.eq_ignore_ascii_case(&exe));
            if was_one && !name.starts_with("unins") {
                winapi::launch(&exe);
            }
        }
    }

    Ok(judge(kind, code, changed, reached_latest)?)
}

/// Decide what happened from the exit code plus what Windows now reports.
/// Success needs positive evidence: the latest version is installed, or the
/// installer exited cleanly and the installed version changed.
fn judge(kind: Kind, code: u32, changed: bool, reached_latest: bool) -> Result<Outcome, String> {
    let ok_code = matches!(code, 0 | 3010 | 1641); // 3010/1641: done, reboot needed
    let cancelled = code == 1223
        || match kind {
            Kind::Msi => code == 1602,
            Kind::Inno => code == 2 || code == 5,
            Kind::Nsis => code == 1,
            Kind::Unknown => false,
        };
    if reached_latest || (ok_code && changed) {
        Ok(Outcome::Done)
    } else if cancelled {
        Ok(Outcome::Cancelled)
    } else if !ok_code {
        Err(format!("The installer reported a problem (code {code})."))
    } else {
        Ok(Outcome::Unchanged)
    }
}

fn system32(exe: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(exe)
}

/// Replace the running Puhdater.exe with the new release and restart.
/// Everything happens inside the exe's own folder, so renames never cross
/// drives. Returns the path of the new exe to launch.
pub async fn self_update(app: &App, mut progress: impl FnMut(&'static str, u64, u64)) -> Result<PathBuf, String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = current.parent().ok_or("Unknown folder")?.to_path_buf();
    let new = dir.join("Puhdater.new.exe");
    let old = dir.join("Puhdater.old.exe");

    // Is this folder writable at all?
    if std::fs::write(dir.join(".puhdater-write-test"), b"").is_err() {
        return Err("CANT_WRITE".into());
    }
    let _ = std::fs::remove_file(dir.join(".puhdater-write-test"));

    download(&app.asset, &new, &mut progress).await?;
    progress("installing", 0, 0);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&current, &old).map_err(|_| {
        let _ = std::fs::remove_file(&new);
        "CANT_WRITE".to_string()
    })?;
    if let Err(e) = std::fs::rename(&new, &current) {
        // put the old one back so the user isn't left without Puhdater
        let _ = std::fs::rename(&old, &current);
        return Err(format!("Couldn't swap in the new version: {e}"));
    }
    Ok(current)
}

/// Undo a self-update whose new exe couldn't be started.
pub fn rollback_self() {
    if let Ok(current) = std::env::current_exe() {
        if let Some(dir) = current.parent() {
            let old = dir.join("Puhdater.old.exe");
            if old.exists() {
                let failed = dir.join("Puhdater.failed.exe");
                let _ = std::fs::remove_file(&failed);
                if std::fs::rename(&current, &failed).is_ok() {
                    let _ = std::fs::rename(&old, &current);
                }
            }
        }
    }
}

/// Remove the previous version left behind by a self-update.
pub fn cleanup_old() {
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        for name in ["Puhdater.old.exe", "Puhdater.failed.exe"] {
            let old = dir.join(name);
            if old.exists() {
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        if std::fs::remove_file(&old).is_ok() || !old.exists() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real network test against Peter's releases: discovery, download,
    /// checksum and installer-type detection. Nothing is installed.
    /// Run with `cargo test -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn real_releases_download_and_verify() {
        let tmp = std::env::temp_dir().join(format!("puhdater-test-{}", std::process::id()));
        let net = github::Net::load(&tmp, true);
        let d = crate::catalog::discover(&net).await.expect("discovery");
        let names: Vec<_> = d.apps.iter().map(|a| a.repo.as_str()).collect();
        println!("apps: {names:?}");
        for (repo, kind) in [("MacroForge", Kind::Nsis), ("Motwi", Kind::Inno)] {
            let app = d.apps.iter().find(|a| a.repo == repo).expect(repo);
            assert!(app.asset.digest.is_some(), "{repo} has a digest");
            let dest = tmp.join(&app.asset.name);
            download(&app.asset, &dest, |_, _, _| {}).await.expect("download + verify");
            assert_eq!(detect(&dest), kind, "{repo}");
            // A corrupted digest must be refused, and leave nothing behind.
            let mut bad = app.asset.clone();
            bad.digest = Some(format!("sha256:{}", "0".repeat(64)));
            let bad_dest = tmp.join(format!("bad-{}", app.asset.name));
            assert!(download(&bad, &bad_dest, |_, _, _| {}).await.is_err());
            assert!(!bad_dest.exists() && !bad_dest.with_extension("part").exists());
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn judges_installer_results() {
        assert!(matches!(judge(Kind::Nsis, 0, true, true), Ok(Outcome::Done)));
        assert!(matches!(judge(Kind::Msi, 3010, true, false), Ok(Outcome::Done)));
        // nonzero exit with no evidence of success is never "done"
        assert!(matches!(judge(Kind::Unknown, 1, false, false), Err(_)));
        assert!(matches!(judge(Kind::Unknown, 7, true, false), Err(_)));
        assert!(matches!(judge(Kind::Inno, 5, false, false), Ok(Outcome::Cancelled)));
        assert!(matches!(judge(Kind::Msi, 1602, false, false), Ok(Outcome::Cancelled)));
        assert!(matches!(judge(Kind::Nsis, 0, false, false), Ok(Outcome::Unchanged)));
    }

    #[test]
    fn run_and_wait_returns_exit_code() {
        let code = winapi::run_and_wait(Path::new("cmd.exe"), "/c exit 3").ok().unwrap();
        assert_eq!(code, 3);
    }

    #[test]
    fn only_trusts_owner_release_urls() {
        assert!(trusted_url("https://github.com/H4ck3rPr0G4m3r/Boarder/releases/download/v1.0.3/Boarder_0.1.3_x64-setup.exe"));
        assert!(!trusted_url("https://github.com/someone/Boarder/releases/download/v1/x.exe"));
        assert!(!trusted_url("https://evil.example/H4ck3rPr0G4m3r/releases/download/x.exe"));
    }
}
