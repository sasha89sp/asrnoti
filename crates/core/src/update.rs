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

/// Short git commit SHA embedded by CI (`ASRQ_BUILD_SHA`), or empty for local builds.
pub fn current_build_sha() -> &'static str {
    option_env!("ASRQ_BUILD_SHA").unwrap_or("").trim()
}

/// Monotonic CI build number (`ASRQ_BUILD_NUM`), or `0` for local builds.
pub fn current_build_num() -> u64 {
    option_env!("ASRQ_BUILD_NUM").and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0)
}

/// Returns `true` when this binary was built as an intermediate dev build in CI.
pub fn current_is_dev_build() -> bool {
    match option_env!("ASRQ_IS_RELEASE_TAG").map(str::trim) {
        Some("true") => false,
        Some("false") => current_build_num() > 0 || !current_build_sha().is_empty(),
        _ => false,
    }
}

/// Formats the current running binary version cleanly (`v0.8.1` or `v0.8.1-dev.45`).
pub fn current_version_display(base_version: &str) -> String {
    let base = base_version.trim().trim_start_matches(['v', 'V']);
    if current_is_dev_build() && current_build_num() > 0 {
        format!("v{base}-dev.{}", current_build_num())
    } else if current_is_dev_build() && !current_build_sha().is_empty() {
        let short: String = current_build_sha().chars().take(7).collect();
        format!("v{base}-dev.{short}")
    } else {
        format!("v{base}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentBuildInfo {
    pub version: String,
    pub build_sha: String,
    pub build_num: u64,
    pub is_dev_build: bool,
    pub last_installed_id: String,
}

impl CurrentBuildInfo {
    pub fn from_compile_env(base_version: &str, last_installed_id: &str) -> Self {
        Self {
            version: base_version.trim().to_string(),
            build_sha: current_build_sha().to_string(),
            build_num: current_build_num(),
            is_dev_build: current_is_dev_build(),
            last_installed_id: last_installed_id.trim().to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCandidateMeta {
    pub semver: Option<(u32, u32, u32)>,
    pub dev_num: Option<u64>,
    pub short_sha: Option<String>,
    pub display_version: String,
}

fn find_semver_in_text(text: &str) -> Option<(u32, u32, u32)> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-')))
        .map(|raw| raw.trim_start_matches(['v', 'V']))
        .filter(|tok| tok.contains('.'))
        .find_map(parse_semver_tuple)
}

fn find_dev_num_in_text(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    for needle in ["-dev.", "dev."] {
        if let Some(idx) = lower.find(needle) {
            let digits: String = lower[idx + needle.len()..].chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u64>() {
                if n > 0 { return Some(n); }
            }
        }
    }
    None
}

fn find_paren_sha_in_text(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(open) = rest.find('(') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(')') else { break; };
        let inside = after[..close].trim();
        if (7..=40).contains(&inside.len()) && inside.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(inside.to_ascii_lowercase());
        }
        rest = &after[close + 1..];
    }
    None
}

/// Extracts semver, optional dev build number, short commit SHA, and display label from a release.
pub fn parse_release_candidate_meta(tag_name: &str, release_name: &str, is_prerelease: bool) -> ParsedCandidateMeta {
    let semver = parse_semver_tuple(tag_name).or_else(|| find_semver_in_text(release_name));
    let dev_num = find_dev_num_in_text(tag_name).or_else(|| find_dev_num_in_text(release_name));
    let short_sha = find_paren_sha_in_text(release_name);
    let display_version = if !is_prerelease {
        semver.map(|(a, b, c)| format!("v{a}.{b}.{c}")).unwrap_or_else(|| tag_name.trim().to_string())
    } else {
        match (semver, dev_num) {
            (Some((a, b, c)), Some(n)) => format!("v{a}.{b}.{c}-dev.{n}"),
            (Some((a, b, c)), None) => format!("v{a}.{b}.{c}-dev"),
            (None, Some(n)) => format!("dev.{n}"),
            (None, None) => tag_name.trim().to_string(),
        }
    };
    ParsedCandidateMeta { semver, dev_num, short_sha, display_version }
}

fn sha_matches(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim().to_ascii_lowercase(), b.trim().to_ascii_lowercase());
    a.len() >= 7 && b.len() >= 7 && (a.starts_with(&b) || b.starts_with(&a))
}

/// Decides whether a GitHub release (stable or prerelease) is newer than `current`
/// without causing infinite re-install loops on rolling `dev-latest` releases.
pub fn is_candidate_newer(
    current: &CurrentBuildInfo,
    cand: &ParsedCandidateMeta,
    is_prerelease: bool,
    release_identity: &str,
) -> bool {
    if !release_identity.is_empty() && current.last_installed_id == release_identity {
        return false;
    }
    if cand.short_sha.as_deref().is_some_and(|sha| sha_matches(&current.build_sha, sha)) {
        return false;
    }
    match (parse_semver_tuple(&current.version), cand.semver) {
        (Some(cur), Some(c)) if c > cur => true,
        (Some(cur), Some(c)) if c < cur => false,
        (Some(_), Some(_)) if !is_prerelease => current.is_dev_build,
        (Some(_), Some(_)) => cand.dev_num.map_or(true, |n| current.build_num == 0 || n > current.build_num),
        _ => is_prerelease,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestReleaseInfo {
    pub repo_slug: String,
    pub tag_name: String,
    pub version: String,
    pub is_prerelease: bool,
    pub release_identity: String,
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
    UpToDate { repo_slug: String, latest_version: String },
    Available(LatestReleaseInfo),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_github_repo_formats_and_empty_disable() {
        assert_eq!(normalize_github_repo("").unwrap(), "");
        assert_eq!(normalize_github_repo("   ").unwrap(), "");
        assert_eq!(normalize_github_repo("sasha89sp/asrnoti").unwrap(), "sasha89sp/asrnoti");
        assert_eq!(normalize_github_repo("https://github.com/sasha89sp/asrnoti/").unwrap(), "sasha89sp/asrnoti");
        assert_eq!(normalize_github_repo("https://github.com/sasha89sp/asrnoti.git").unwrap(), "sasha89sp/asrnoti");
        assert_eq!(normalize_github_repo("https://github.com/sasha89sp/asrnoti/releases/latest").unwrap(), "sasha89sp/asrnoti");
        assert!(normalize_github_repo("https://gitlab.com/a/b").is_err());
        assert!(normalize_github_repo("just-owner").is_err());
    }

    #[test]
    fn compares_semver_and_dev_prereleases_without_loops() {
        assert!(is_newer_version("0.8.0", "v0.8.1"));
        assert!(!is_newer_version("0.8.1", "v0.8.1"));

        let meta_46 = parse_release_candidate_meta("dev-latest", "AsrQ v0.8.1-dev.46 (a1b2c3d)", true);
        assert_eq!(meta_46.display_version, "v0.8.1-dev.46");
        assert_eq!(meta_46.dev_num, Some(46));
        assert_eq!(meta_46.short_sha.as_deref(), Some("a1b2c3d"));

        let cur_old = CurrentBuildInfo {
            version: "0.8.1".into(), build_sha: String::new(), build_num: 0,
            is_dev_build: false, last_installed_id: String::new(),
        };
        assert!(is_candidate_newer(&cur_old, &meta_46, true, "dev-latest@t1"));

        let cur_same = CurrentBuildInfo {
            version: "0.8.1".into(), build_sha: "a1b2c3d4e5f6".into(), build_num: 46,
            is_dev_build: true, last_installed_id: String::new(),
        };
        assert!(!is_candidate_newer(&cur_same, &meta_46, true, "dev-latest@t1"));

        let meta_47 = parse_release_candidate_meta("dev-latest", "AsrQ v0.8.1-dev.47 (f9e8d7c)", true);
        assert!(is_candidate_newer(&cur_same, &meta_47, true, "dev-latest@t2"));

        let stable = parse_release_candidate_meta("v0.8.1", "AsrQ v0.8.1", false);
        assert!(is_candidate_newer(&cur_same, &stable, false, "v0.8.1@t3"));
        assert!(!is_candidate_newer(&cur_old, &stable, false, "v0.8.1@t3"));
    }

    #[test]
    fn parses_checksums_manifest() {
        let digest = "a".repeat(64);
        let sample = format!("# sha256\n{digest}  dist/AsrQ-windows-x64.exe\n{} *AsrQ-android.apk\r\n", "B".repeat(64));
        assert_eq!(parse_checksums_txt(&sample, "AsrQ-windows-x64.exe").as_deref(), Some(digest.as_str()));
        assert_eq!(parse_checksums_txt(&sample, "AsrQ-android.apk").as_deref(), Some("b".repeat(64).as_str()));
        assert_eq!(parse_checksums_txt(&sample, "AsrQ-macos.zip"), None);
    }
}
