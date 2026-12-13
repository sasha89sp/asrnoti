use serde::{Deserialize, Serialize};

pub const FALLBACK_GITHUB_UPDATE_REPO: &str = "sasha89sp/asrnoti";

/// Returns the compile-time GitHub repository (`owner/repo`) if provided by CI,
/// otherwise falls back to `sasha89sp/asrnoti`.
pub fn default_github_update_repo() -> &'static str {
    if let Some(raw) = option_env!("GITHUB_REPOSITORY") {
        let trimmed = raw.trim();
        if let Ok(norm) = normalize_github_repo(trimmed) {
            if !norm.is_empty() {
                return match option_env!("GITHUB_REPOSITORY") {
                    Some(s) if s.trim() == norm => s.trim(),
                    _ => FALLBACK_GITHUB_UPDATE_REPO,
                };
            }
        }
    }
    FALLBACK_GITHUB_UPDATE_REPO
}

pub fn default_github_update_repo_string() -> String {
    default_github_update_repo().to_string()
}

/// Normalizes user input (`owner/repo` or `https://github.com/owner/repo/...`) into `owner/repo`.
/// Empty input yields `Ok(String::new())`, meaning automatic/manual GitHub update checks are disabled.
pub fn normalize_github_repo(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }

    let without_query = trimmed
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('/');

    let path_part = if let Some(rest) = strip_prefix_ci(without_query, "https://") {
        strip_github_host(rest)?
    } else if let Some(rest) = strip_prefix_ci(without_query, "http://") {
        strip_github_host(rest)?
    } else if let Some(rest) = strip_prefix_ci(without_query, "github.com/") {
        rest
    } else if let Some(rest) = strip_prefix_ci(without_query, "www.github.com/") {
        rest
    } else if without_query.contains("://") {
        return Err("Допустимы только ссылки GitHub (https://github.com/owner/repo) или формат owner/repo".into());
    } else {
        without_query
    };

    let clean = path_part.trim_start_matches('/').trim_end_matches('/');
    let mut parts = clean.split('/').filter(|s| !s.is_empty());
    let Some(owner) = parts.next() else {
        return Err("Укажите репозиторий в формате owner/repo".into());
    };
    let Some(repo_raw) = parts.next() else {
        return Err("Укажите репозиторий в формате owner/repo".into());
    };

    let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
    if !is_valid_gh_segment(owner) || !is_valid_gh_segment(repo) {
        return Err("Некорректное имя владельца или репозитория GitHub".into());
    }

    Ok(format!("{owner}/{repo}"))
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn strip_github_host(after_scheme: &str) -> Result<&str, String> {
    if let Some(rest) = strip_prefix_ci(after_scheme, "github.com/") {
        Ok(rest)
    } else if let Some(rest) = strip_prefix_ci(after_scheme, "www.github.com/") {
        Ok(rest)
    } else {
        Err("Поддерживаются только репозитории github.com".into())
    }
}

fn is_valid_gh_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePlatform {
    WindowsX64,
    AndroidApk,
    MacOsAppZip,
    Unsupported,
}

impl UpdatePlatform {
    pub fn current() -> Self {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            Self::WindowsX64
        }
        #[cfg(target_os = "android")]
        {
            Self::AndroidApk
        }
        #[cfg(target_os = "macos")]
        {
            Self::MacOsAppZip
        }
        #[cfg(not(any(
            all(target_os = "windows", target_arch = "x86_64"),
            target_os = "android",
            target_os = "macos"
        )))]
        {
            Self::Unsupported
        }
    }

    pub fn expected_asset_name(self) -> Option<&'static str> {
        match self {
            Self::WindowsX64 => Some("AsrQ-windows-x64.exe"),
            Self::AndroidApk => Some("AsrQ-android.apk"),
            Self::MacOsAppZip => Some("AsrQ-macos.zip"),
            Self::Unsupported => None,
        }
    }
}

/// Parses `v0.8.1`, `0.8.1`, or `0.8.1-beta.1` into `(major, minor, patch)`.
pub fn parse_semver_tuple(raw: &str) -> Option<(u32, u32, u32)> {
    let stripped = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?
        .trim();
    let mut nums = stripped.split('.');
    let major = nums.next()?.parse::<u32>().ok()?;
    let minor = nums.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = nums.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

/// Returns `true` when `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver_tuple(current), parse_semver_tuple(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Extracts lowercase 64-hex SHA-256 digest for `asset_name` from a `checksums.txt` manifest.
pub fn parse_checksums_txt(content: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim();
    if target.is_empty() {
        return None;
    }
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(hash_raw) = parts.next().map(str::trim) else {
            continue;
        };
        let Some(file_raw) = parts.next().map(str::trim) else {
            continue;
        };
        if hash_raw.len() != 64 || !hash_raw.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let normalized_name = file_raw
            .trim_start_matches('*')
            .trim_start_matches("./")
            .trim_start_matches(".\\")
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("");
        if normalized_name.eq_ignore_ascii_case(target) {
            return Some(hash_raw.to_ascii_lowercase());
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdatePhase {
    Idle,
    Disabled,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Verifying,
    Applying,
    Error,
}

impl UpdatePhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Disabled => "disabled",
            Self::Checking => "checking",
            Self::UpToDate => "up_to_date",
            Self::Available => "available",
            Self::Downloading => "downloading",
            Self::Verifying => "verifying",
            Self::Applying => "applying",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestReleaseInfo {
    pub repo_slug: String,
    pub tag_name: String,
    pub version: String,
    pub release_url: String,
    pub notes_markdown: String,
    pub published_at: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    pub checksums_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    Disabled,
    UpToDate {
        repo_slug: String,
        latest_version: String,
    },
    Available(LatestReleaseInfo),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_github_repo_formats_and_empty_disable() {
        assert_eq!(normalize_github_repo("").unwrap(), "");
        assert_eq!(normalize_github_repo("   ").unwrap(), "");
        assert_eq!(
            normalize_github_repo("sasha89sp/asrnoti").unwrap(),
            "sasha89sp/asrnoti"
        );
        assert_eq!(
            normalize_github_repo("https://github.com/sasha89sp/asrnoti/").unwrap(),
            "sasha89sp/asrnoti"
        );
        assert_eq!(
            normalize_github_repo("https://github.com/sasha89sp/asrnoti.git").unwrap(),
            "sasha89sp/asrnoti"
        );
        assert_eq!(
            normalize_github_repo("https://github.com/sasha89sp/asrnoti/releases/latest").unwrap(),
            "sasha89sp/asrnoti"
        );
        assert!(normalize_github_repo("https://gitlab.com/a/b").is_err());
        assert!(normalize_github_repo("just-owner").is_err());
    }

    #[test]
    fn compares_semver_versions_accurately() {
        assert!(is_newer_version("0.8.0", "v0.8.1"));
        assert!(is_newer_version("0.8.1", "0.9.0"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(!is_newer_version("0.8.1", "v0.8.1"));
        assert!(!is_newer_version("0.8.2", "0.8.1"));
    }

    #[test]
    fn parses_checksums_manifest() {
        let digest = "a".repeat(64);
        let sample = format!(
            "# release sha256\n\
             {digest}  dist/AsrQ-windows-x64.exe\n\
             {b_hash} *AsrQ-android.apk\r\n",
            b_hash = "B".repeat(64),
        );
        assert_eq!(
            parse_checksums_txt(&sample, "AsrQ-windows-x64.exe").as_deref(),
            Some(digest.as_str())
        );
        assert_eq!(
            parse_checksums_txt(&sample, "AsrQ-android.apk").as_deref(),
            Some("b".repeat(64).as_str())
        );
        assert_eq!(parse_checksums_txt(&sample, "AsrQ-macos.zip"), None);
    }
}
