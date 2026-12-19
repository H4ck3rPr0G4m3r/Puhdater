//! Reads the Windows "installed programs" list (the uninstall registry keys,
//! the same source "Apps & features" uses).

use winreg::enums::*;
use winreg::RegKey;

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

#[derive(Debug, Clone)]
pub struct InstalledEntry {
    pub display_name: String,
    pub version: Option<String>,
    /// The app's main exe, from `DisplayIcon` (quotes and `,0` icon index stripped).
    pub exe: Option<String>,
    pub install_location: Option<String>,
}

pub fn scan() -> Vec<InstalledEntry> {
    let roots = [
        (HKEY_CURRENT_USER, KEY_READ),
        (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_32KEY),
    ];
    let mut out = Vec::new();
    for (root, flags) in roots {
        let Ok(key) = RegKey::predef(root).open_subkey_with_flags(UNINSTALL, flags) else {
            continue;
        };
        for name in key.enum_keys().flatten() {
            let Ok(sub) = key.open_subkey_with_flags(&name, flags) else {
                continue;
            };
            let Ok(display_name) = sub.get_value::<String, _>("DisplayName") else {
                continue;
            };
            let version = sub.get_value::<String, _>("DisplayVersion").ok().filter(|s| !s.trim().is_empty());
            let exe = sub
                .get_value::<String, _>("DisplayIcon")
                .ok()
                .map(|s| clean_path(&s))
                .filter(|s| s.to_ascii_lowercase().ends_with(".exe"));
            let install_location = sub
                .get_value::<String, _>("InstallLocation")
                .ok()
                .map(|s| clean_path(&s))
                .filter(|s| !s.is_empty());
            out.push(InstalledEntry { display_name, version, exe, install_location });
        }
    }
    out
}

/// `"C:\App\app.exe",0` -> `C:\App\app.exe`
fn clean_path(s: &str) -> String {
    let s = s.trim();
    let s = match s.rfind(',') {
        Some(i) if s[i + 1..].trim().parse::<i32>().is_ok() => &s[..i],
        _ => s,
    };
    s.trim().trim_matches('"').trim_end_matches(['\\', '/']).to_string()
}

/// Lowercase alphanumerics only, with a trailing version / "version x.y" /
/// architecture tag removed: `Motwi version 0.1.0` and `Motwi (x64)` -> `motwi`.
pub fn normalize(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut words: Vec<&str> = lower
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '_' || c == '-')
        .filter(|w| !w.is_empty())
        .collect();
    while let Some(last) = words.last() {
        let w = last.trim_start_matches('v');
        let is_version = !w.is_empty() && w.chars().all(|c| c.is_ascii_digit() || c == '.');
        let is_noise = matches!(*last, "version" | "x64" | "x86" | "bit" | "64bit" | "32bit");
        if (is_version && words.len() > 1) || (is_noise && words.len() > 1) {
            words.pop();
        } else {
            break;
        }
    }
    words.concat().chars().filter(|c| c.is_alphanumeric()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_display_names() {
        assert_eq!(normalize("BettrFTHR"), "bettrfthr");
        assert_eq!(normalize("Motwi version 0.1.0"), "motwi");
        assert_eq!(normalize("Motwi 0.1.0"), "motwi");
        assert_eq!(normalize("Boarder (x64)"), "boarder");
        assert_eq!(normalize("Macro Forge"), "macroforge");
        assert_eq!(normalize("7-Zip 24.08 (x64)"), "7zip");
    }

    #[test]
    fn cleans_paths() {
        assert_eq!(clean_path(r#""C:\BettrFTHR\bettr-app.exe""#), r"C:\BettrFTHR\bettr-app.exe");
        assert_eq!(clean_path(r#"C:\App\app.exe,0"#), r"C:\App\app.exe");
        assert_eq!(clean_path(r#""C:\BettrFTHR""#), r"C:\BettrFTHR");
    }
}
