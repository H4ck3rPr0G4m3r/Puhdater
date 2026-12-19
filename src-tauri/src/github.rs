//! Anonymous GitHub access with an on-disk ETag cache.
//!
//! Anonymous API calls are limited to 60 an hour per IP. Conditional requests
//! (`If-None-Match`) that come back 304 don't count, so after the first run a
//! refresh is almost free. When offline or rate-limited, the cache answers.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

pub const OWNER: &str = "H4ck3rPr0G4m3r";
pub const SELF_REPO: &str = "puhdater";
const API: &str = "https://api.github.com";

#[derive(Default, Serialize, Deserialize)]
struct CacheFile {
    entries: HashMap<String, CacheEntry>,
    /// Unix ms of the last refresh that reached GitHub without problems.
    checked_at: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct CacheEntry {
    etag: Option<String>,
    /// None = the URL answered 404 (remembered so we don't keep asking).
    body: Option<String>,
}

pub struct Net {
    client: reqwest::Client,
    cache: Mutex<CacheFile>,
    path: PathBuf,
    pub online: bool,
    /// Set when any request fell back to the cache during this pass.
    problem: Mutex<Option<Problem>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Problem {
    Offline,
    RateLimited,
}

#[derive(Debug, Deserialize)]
pub struct Repo {
    pub name: String,
    pub description: Option<String>,
    pub html_url: String,
    pub default_branch: String,
    #[serde(default)]
    pub fork: bool,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    pub html_url: String,
    pub body: Option<String>,
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    pub digest: Option<String>,
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("Puhdater/", env!("CARGO_PKG_VERSION"), " (+https://github.com/H4ck3rPr0G4m3r/puhdater)"))
        .connect_timeout(Duration::from_secs(8))
        // no bytes for this long = give up (a stalled transfer must not hang the queue)
        .read_timeout(Duration::from_secs(30))
        .build()
        .expect("http client")
}

impl Net {
    pub fn load(dir: &std::path::Path, online: bool) -> Net {
        let path = dir.join("http-cache.json");
        let cache = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Net { client: client(), cache: Mutex::new(cache), path, online, problem: Mutex::new(None) }
    }

    pub fn checked_at(&self) -> Option<i64> {
        self.cache.lock().unwrap().checked_at
    }

    pub fn problem(&self) -> Option<Problem> {
        *self.problem.lock().unwrap()
    }

    fn entry(&self, key: &str) -> Option<CacheEntry> {
        self.cache.lock().unwrap().entries.get(key).cloned()
    }

    fn put(&self, key: String, entry: CacheEntry) {
        self.cache.lock().unwrap().entries.insert(key, entry);
    }

    pub fn save(&self, mark_checked: bool) {
        let mut cache = self.cache.lock().unwrap();
        if mark_checked && self.online && self.problem().is_none() {
            cache.checked_at = Some(now_ms());
        }
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(bytes) = serde_json::to_vec(&*cache) {
            let tmp = self.path.with_extension("json.tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    /// GET a URL, honouring the cache. Returns Ok(None) for 404.
    /// Errors only when there's neither a network answer nor a cached one.
    pub async fn get(&self, url: &str) -> Result<Option<String>, String> {
        let cached = self.entry(url);
        if !self.online {
            return cached.map(|c| c.body).ok_or_else(|| "not cached".into());
        }
        let mut req = self.client.get(url).timeout(Duration::from_secs(15));
        if url.starts_with(API) {
            req = req
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28");
        }
        if let Some(etag) = cached.as_ref().and_then(|c| c.etag.clone()) {
            req = req.header("If-None-Match", etag);
        }
        let fallback = |net: &Net, p: Problem| {
            net.problem.lock().unwrap().get_or_insert(p);
            cached.clone().map(|c| c.body).ok_or_else(|| match p {
                Problem::Offline => "Can't reach GitHub".to_string(),
                Problem::RateLimited => "GitHub rate limit reached".to_string(),
            })
        };
        let resp = match req.send().await {
            Ok(r) => r,
            Err(_) => return fallback(self, Problem::Offline),
        };
        let status = resp.status().as_u16();
        let etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(String::from);
        let remaining_zero = resp
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == "0");
        match status {
            304 => Ok(cached.and_then(|c| c.body)),
            200 => match resp.text().await {
                Ok(body) => {
                    self.put(url.to_string(), CacheEntry { etag, body: Some(body.clone()) });
                    Ok(Some(body))
                }
                Err(_) => fallback(self, Problem::Offline),
            },
            404 => {
                self.put(url.to_string(), CacheEntry { etag, body: None });
                Ok(None)
            }
            403 | 429 if remaining_zero || status == 429 => fallback(self, Problem::RateLimited),
            _ => fallback(self, Problem::Offline),
        }
    }

    /// Cheap existence probe for raw.githubusercontent files (not API-limited).
    /// Cached forever per URL; a refresh only probes URLs it hasn't seen.
    pub async fn exists(&self, url: &str) -> bool {
        let key = format!("HEAD {url}");
        if let Some(c) = self.entry(&key) {
            return c.body.is_some();
        }
        if !self.online {
            return false;
        }
        match self.client.head(url).timeout(Duration::from_secs(8)).send().await {
            Ok(r) if r.status().is_success() => {
                self.put(key, CacheEntry { etag: None, body: Some(String::new()) });
                true
            }
            Ok(r) if r.status().as_u16() == 404 => {
                self.put(key, CacheEntry { etag: None, body: None });
                false
            }
            _ => false,
        }
    }
}

pub fn repos_url(page: u32) -> String {
    format!("{API}/users/{OWNER}/repos?per_page=100&type=owner&sort=pushed&page={page}")
}

/// The release *list* rather than `/releases/latest`: a repo with no releases
/// answers `[]` with an ETag (free to re-check via 304), where `/latest`
/// answers an uncacheable 404 that costs a request on every refresh.
pub fn releases_url(repo: &str) -> String {
    format!("{API}/repos/{OWNER}/{repo}/releases?per_page=10")
}

pub fn raw_url(repo: &str, branch: &str, path: &str) -> String {
    format!("https://raw.githubusercontent.com/{OWNER}/{repo}/{branch}/{path}")
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
