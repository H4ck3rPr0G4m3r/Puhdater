//! Turns Peter's public repos into the app list: which repos are apps, what
//! their latest installer is, and how each compares with what's installed.

use crate::github::{self, Asset, Net, Release, Repo};
use crate::registry::{self, InstalledEntry};
use crate::version::Version;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Optional per-repo overrides, from `catalog.json` in the puhdater repo.
#[derive(Debug, Default, Deserialize)]
struct Overrides {
    #[serde(default)]
    apps: HashMap<String, Override>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Override {
    #[serde(default)]
    hidden: bool,
    display_name: Option<String>,
    icon: Option<String>,
    blurb: Option<String>,
    #[serde(default, rename = "match")]
    match_names: Vec<String>,
}

/// Everything known about one app. Kept in app state; `view()` is what the UI sees.
#[derive(Debug, Clone)]
pub struct App {
    pub repo: String,
    pub name: String,
    pub description: String,
    pub repo_url: String,
    pub release: Release,
    pub asset: Asset,
    pub latest: Option<Version>,
    pub icon_url: Option<String>,
    pub is_self: bool,
    match_names: Vec<String>,
    pub installed: Option<Installed>,
}

#[derive(Debug, Clone)]
pub struct Installed {
    pub version: Option<Version>,
    pub version_text: Option<String>,
    pub exe: Option<String>,
    pub install_location: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Update,
    Current,
    Available,
    /// Installed, but versions couldn't be compared: offer "Reinstall latest".
    Unknown,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppView {
    pub repo: String,
    pub name: String,
    pub description: String,
    pub repo_url: String,
    pub release_url: String,
    pub icon_url: Option<String>,
    pub is_self: bool,
    pub latest: String,
    pub installed: Option<String>,
    pub status: Status,
    pub notes: String,
    pub published_at: Option<String>,
    pub asset_name: String,
    pub asset_size: u64,
}

impl App {
    pub fn status(&self) -> Status {
        match &self.installed {
            None => Status::Available,
            Some(i) => match (&self.latest, &i.version) {
                (Some(l), Some(v)) if l > v => Status::Update,
                (Some(_), Some(_)) => Status::Current,
                _ => Status::Unknown,
            },
        }
    }

    pub fn latest_text(&self) -> String {
        match &self.latest {
            Some(v) => v.text.clone(),
            None => self.release.tag_name.trim_start_matches(['v', 'V']).to_string(),
        }
    }

    pub fn view(&self) -> AppView {
        AppView {
            repo: self.repo.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            repo_url: self.repo_url.clone(),
            release_url: self.release.html_url.clone(),
            icon_url: self.icon_url.clone(),
            is_self: self.is_self,
            latest: self.latest_text(),
            installed: self.installed.as_ref().map(|i| i.version_text.clone().unwrap_or_default()),
            status: self.status(),
            notes: self.release.body.clone().unwrap_or_default(),
            published_at: self.release.published_at.clone(),
            asset_name: self.asset.name.clone(),
            asset_size: self.asset.size,
        }
    }

    /// Re-read the registry for this app (after an install).
    pub fn refresh_installed(&mut self, entries: &[InstalledEntry]) {
        if !self.is_self {
            self.installed = match_installed(&self.repo, &self.match_names, entries);
        }
    }
}

/// Choose the Windows installer from a release's assets.
pub fn pick_asset(repo: &str, assets: &[Asset]) -> Option<Asset> {
    let lower = |a: &Asset| a.name.to_lowercase();
    if repo.eq_ignore_ascii_case(github::SELF_REPO) {
        // Puhdater ships as a portable exe; this special case runs before the
        // general "skip portable" rule below.
        // Only the exact portable build may replace the running exe.
        return assets.iter().find(|a| lower(a) == "puhdater.exe").cloned();
    }
    assets
        .iter()
        .filter(|a| {
            let n = lower(a);
            (n.ends_with(".exe") || n.ends_with(".msi"))
                && !n.contains("portable")
                && !n.contains("arm64")
                && !n.contains("aarch64")
                && !n.contains("uninstall")
        })
        .max_by_key(|a| {
            let n = lower(a);
            // setup/installer exe first, then msi, then any other exe
            if n.ends_with(".exe") && (n.contains("setup") || n.contains("install")) {
                3
            } else if n.ends_with(".msi") {
                2
            } else {
                1
            }
        })
        .cloned()
}

fn match_installed(repo: &str, aliases: &[String], entries: &[InstalledEntry]) -> Option<Installed> {
    let mut wanted = vec![registry::normalize(repo)];
    wanted.extend(aliases.iter().map(|a| registry::normalize(a)));
    entries
        .iter()
        .filter(|e| wanted.contains(&registry::normalize(&e.display_name)))
        .map(|e| Installed {
            version: e.version.as_deref().and_then(Version::parse),
            version_text: e.version.clone(),
            exe: e.exe.clone(),
            install_location: e.install_location.clone(),
        })
        // if the same app is registered twice, the highest version wins
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// Conventional icon locations, tried in order on raw.githubusercontent.com.
const ICON_PATHS: &[&str] = &[
    "src-tauri/icons/128x128.png",
    "app/src-tauri/icons/128x128.png",
    "src-tauri/icons/icon.png",
    "app/src-tauri/icons/icon.png",
    "assets/icon.png",
    "icon.png",
];

pub struct Discovery {
    pub apps: Vec<App>,
}

/// Build the app list. With `net.online == false` it only uses the cache.
pub async fn discover(net: &Net) -> Result<Discovery, String> {
    // 1. Repos (paginated; anonymous users only ever see public ones).
    let mut repos: Vec<Repo> = Vec::new();
    for page in 1..=5 {
        let body = net.get(&github::repos_url(page)).await?.unwrap_or_default();
        let batch: Vec<Repo> = serde_json::from_str(&body).map_err(|e| format!("Unexpected answer from GitHub: {e}"))?;
        let n = batch.len();
        repos.extend(batch);
        if n < 100 {
            break;
        }
    }
    repos.retain(|r| !r.fork && !r.archived);

    // 2. Overrides file (optional).
    let overrides: Overrides = net
        .get(&github::raw_url(github::SELF_REPO, "HEAD", "catalog.json"))
        .await
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_str(&b).ok())
        .unwrap_or_default();
    let ov = |name: &str| -> Override {
        overrides
            .apps
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    repos.retain(|r| !ov(&r.name).hidden);

    // 3. Latest release of every repo, in parallel.
    // Err = GitHub couldn't be asked (offline, rate-limited, not cached),
    // which is different from Ok(None) = the repo has no release.
    let releases: Vec<Result<Option<Release>, String>> = join_all(repos.iter().map(|r| async move {
        let Some(body) = net.get(&github::releases_url(&r.name)).await? else { return Ok(None) };
        let list: Vec<Release> = serde_json::from_str(&body).map_err(|e| format!("Unexpected answer from GitHub: {e}"))?;
        // newest first; the latest proper release, same as GitHub's "Latest"
        Ok(list.into_iter().find(|r| !r.draft && !r.prerelease))
    }))
    .await;
    let first_failure = releases.iter().find_map(|r| r.as_ref().err().cloned());

    let entries = registry::scan();
    let mut apps = Vec::new();
    for (repo, release) in repos.into_iter().zip(releases) {
        let Ok(Some(release)) = release else { continue };
        let Some(asset) = pick_asset(&repo.name, &release.assets) else { continue };
        let o = ov(&repo.name);
        let is_self = repo.name.eq_ignore_ascii_case(github::SELF_REPO);
        let latest = Version::from_filename(&asset.name).or_else(|| Version::parse(&release.tag_name));
        let installed = if is_self {
            let v = env!("CARGO_PKG_VERSION");
            Some(Installed {
                version: Version::parse(v),
                version_text: Some(v.to_string()),
                exe: std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()),
                install_location: None,
            })
        } else {
            match_installed(&repo.name, &o.match_names, &entries)
        };
        apps.push((
            repo.default_branch.clone(),
            o.icon.clone(),
            App {
                name: o.display_name.clone().unwrap_or_else(|| repo.name.clone()),
                description: o.blurb.clone().or(repo.description.clone()).unwrap_or_default(),
                repo_url: repo.html_url.clone(),
                repo: repo.name,
                release,
                asset,
                latest,
                icon_url: None,
                is_self,
                match_names: o.match_names,
                installed,
            },
        ));
    }

    // 4. Icons: override, else the first conventional path that exists.
    let icons = join_all(apps.iter().map(|(branch, icon, app)| async move {
        if icon.is_some() {
            return icon.clone();
        }
        for path in ICON_PATHS {
            let url = github::raw_url(&app.repo, branch, path);
            if net.exists(&url).await {
                return Some(url);
            }
        }
        None
    }))
    .await;

    let mut apps: Vec<App> = apps
        .into_iter()
        .zip(icons)
        .map(|((_, _, mut app), icon)| {
            app.icon_url = icon;
            app
        })
        .collect();
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    // Nothing found *because* GitHub couldn't be asked is an error, never
    // "no apps". (Some found + some failed = partial list; the UI says so.)
    if apps.is_empty() {
        if let Some(e) = first_failure {
            return Err(e);
        }
    }
    Ok(Discovery { apps })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> Asset {
        Asset { name: name.into(), size: 1, browser_download_url: String::new(), digest: None }
    }

    #[test]
    fn picks_setup_over_portable() {
        let a = [asset("MacroForge-portable.exe"), asset("MacroForge_1.0.1_x64-setup.exe")];
        assert_eq!(pick_asset("MacroForge", &a).unwrap().name, "MacroForge_1.0.1_x64-setup.exe");
    }

    #[test]
    fn skips_repos_without_installers() {
        assert!(pick_asset("Thing", &[asset("source.zip"), asset("Thing-portable.exe")]).is_none());
    }

    #[test]
    fn prefers_setup_exe_then_msi() {
        let a = [asset("App_1.0.0_x64_en-US.msi"), asset("App_1.0.0_x64-setup.exe")];
        assert_eq!(pick_asset("App", &a).unwrap().name, "App_1.0.0_x64-setup.exe");
        let a = [asset("App_1.0.0_x64_en-US.msi"), asset("App_1.0.0_arm64-setup.exe")];
        assert_eq!(pick_asset("App", &a).unwrap().name, "App_1.0.0_x64_en-US.msi");
    }

    #[test]
    fn puhdater_uses_its_portable_exe() {
        let a = [asset("Puhdater.exe"), asset("puhdater-0.1.0.zip")];
        assert_eq!(pick_asset("puhdater", &a).unwrap().name, "Puhdater.exe");
        assert!(pick_asset("puhdater", &[asset("Puhdater-setup.exe"), asset("Puhdater-arm64.exe")]).is_none());
    }

    /// The repo list is known but none of the release lookups can be answered
    /// (rate-limited / offline / not cached yet). That must be an error, not
    /// "this person has no apps".
    #[tokio::test]
    async fn unanswerable_release_lookups_are_an_error_not_an_empty_list() {
        let dir = std::env::temp_dir().join(format!("puhdater-catalog-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let repos = r#"[{"name":"Boarder","description":"x","html_url":"https://github.com/H4ck3rPr0G4m3r/Boarder","default_branch":"main"}]"#;
        let cache = serde_json::json!({ "entries": { github::repos_url(1): { "etag": null, "body": repos } } });
        std::fs::write(dir.join("http-cache.json"), cache.to_string()).unwrap();
        let net = Net::load(&dir, false); // cache only: the release lookup can't be answered
        let result = discover(&net).await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(result.is_err(), "expected an error, got {} apps", result.map(|d| d.apps.len()).unwrap_or(0));
    }

    #[test]
    fn matches_registry_entries() {
        let e = vec![
            InstalledEntry { display_name: "Motwi version 0.1.0".into(), version: Some("0.1.0".into()), exe: None, install_location: None },
            InstalledEntry { display_name: "Boarder".into(), version: Some("0.1.2".into()), exe: None, install_location: None },
            InstalledEntry { display_name: "Boarder".into(), version: Some("0.1.3".into()), exe: None, install_location: None },
        ];
        assert_eq!(match_installed("Motwi", &[], &e).unwrap().version_text.as_deref(), Some("0.1.0"));
        assert_eq!(match_installed("Boarder", &[], &e).unwrap().version_text.as_deref(), Some("0.1.3"));
        assert!(match_installed("Resona", &[], &e).is_none());
        assert!(match_installed("Resona", &["Motwi".into()], &e).is_some());
    }
}
