//! Version parsing and comparison.
//!
//! Peter's release tags and installer filenames don't always agree, so the
//! "latest" version is read from the installer filename first, and compared
//! with what Windows records as installed (`DisplayVersion`).

use std::cmp::Ordering;

#[derive(Debug, Clone)]
pub struct Version {
    parts: Vec<u64>,
    /// Pre-release suffix (`1.0.0-beta.2` -> `beta.2`). Sorts before no suffix.
    pre: Option<String>,
    pub text: String,
}

impl Version {
    /// Parse a plain version string such as `1.4.1`, `v1.0.3`, `0.01` or `1.0.0-beta.2`.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        // build metadata (`+build5`) never affects ordering
        let s = s.split_once('+').map_or(s, |(v, _)| v);
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p.to_string()).filter(|p| !p.is_empty())),
            None => (s, None),
        };
        if core.is_empty() {
            return None;
        }
        let parts: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
        let parts = parts?;
        Some(Version {
            text: match &pre {
                Some(p) => format!("{}-{}", core, p),
                None => core.to_string(),
            },
            parts,
            pre,
        })
    }

    /// Find the first dotted number run (`\d+(\.\d+)+`) in a filename.
    /// `BettrFTHR_1.4.1_x64-setup.exe` -> `1.4.1`; `Puhdater.exe` -> None.
    pub fn from_filename(name: &str) -> Option<Version> {
        let b = name.as_bytes();
        let mut i = 0;
        while i < b.len() {
            // A version starts at a digit that doesn't continue another number:
            // `App1.2.3` -> 1.2.3 (not 2.3), while `x64` has no dot so never matches.
            if b[i].is_ascii_digit() && (i == 0 || !(b[i - 1].is_ascii_digit() || b[i - 1] == b'.')) {
                let start = i;
                let mut j = i;
                let mut dots = 0;
                loop {
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j + 1 < b.len() && b[j] == b'.' && b[j + 1].is_ascii_digit() {
                        dots += 1;
                        j += 1;
                    } else {
                        break;
                    }
                }
                if dots >= 1 {
                    return Version::parse(&name[start..j]);
                }
                i = j.max(i + 1);
            } else {
                i += 1;
            }
        }
        None
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.parts.len().max(other.parts.len());
        for k in 0..n {
            let a = self.parts.get(k).copied().unwrap_or(0);
            let b = other.parts.get(k).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a), Some(b)) => cmp_pre(a, b),
        }
    }
}

/// Semver pre-release order: dot-separated, numeric parts compared as numbers
/// (`beta.10` > `beta.2`), numbers before words, fewer parts first.
fn cmp_pre(a: &str, b: &str) -> Ordering {
    let mut x = a.split('.');
    let mut y = b.split('.');
    loop {
        match (x.next(), y.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) => {
                let o = match (p.parse::<u64>(), q.parse::<u64>()) {
                    (Ok(m), Ok(n)) => m.cmp(&n),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => p.cmp(q),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn filenames_from_real_releases() {
        assert_eq!(Version::from_filename("BettrFTHR_1.4.1_x64-setup.exe").unwrap().text, "1.4.1");
        assert_eq!(Version::from_filename("Boarder_0.1.3_x64-setup.exe").unwrap().text, "0.1.3");
        assert_eq!(Version::from_filename("MacroForge_1.0.1_x64-setup.exe").unwrap().text, "1.0.1");
        assert_eq!(Version::from_filename("Motwi-Setup-0.1.0.exe").unwrap().text, "0.1.0");
        assert_eq!(Version::from_filename("App_v2.3.4_x64_en-US.msi").unwrap().text, "2.3.4");
        assert!(Version::from_filename("Puhdater.exe").is_none());
        assert!(Version::from_filename("MacroForge-portable.exe").is_none());
        assert!(Version::from_filename("win64-setup.exe").is_none());
        assert_eq!(Version::from_filename("App1.2.3.exe").unwrap().text, "1.2.3");
    }

    #[test]
    fn ordering() {
        assert!(v("1.4.1") > v("1.4.0"));
        assert!(v("1.0.1") > v("1.0.0"));
        assert!(v("1.0") == v("1.0.0"));
        assert!(v("v1.10.0") > v("1.9.9"));
        assert!(v("1.0.0") > v("1.0.0-beta.2"));
        assert!(v("1.2.3.4") > v("1.2.3"));
        assert!(v("0.01") == v("0.1"));
        assert!(v("1.0.0-beta.10") > v("1.0.0-beta.2"));
        assert!(v("1.2.3+build5") == v("1.2.3"));
        assert!(v("1.2.4") > v("1.2.3+build9"));
    }

    #[test]
    fn rejects_garbage() {
        assert!(Version::parse("").is_none());
        assert!(Version::parse("latest").is_none());
        assert!(Version::parse("1.x").is_none());
    }
}
