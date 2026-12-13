use reqwest::blocking::Client;
use reqwest::Proxy;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use thiserror::Error;
use voicenote_core::{
    is_newer_version, normalize_github_repo, parse_checksums_txt, LatestReleaseInfo,
    UpdateCheckOutcome, UpdatePlatform,
};

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("Некорректный адрес репозитория: {0}")]
    InvalidRepo(String),
    #[error("Обновление не поддерживается на текущей платформе")]
    UnsupportedPlatform,
    #[error("Некорректный URL прокси: {0}")]
    InvalidProxy(String),
    #[error("Ошибка сети GitHub Releases: {0}")]
    Http(String),
    #[error("GitHub API вернул HTTP {status}: {detail}")]
    ApiStatus { status: u16, detail: String },
    #[error("В релизе {tag} отсутствует файл {asset}")]
    MissingAsset { tag: String, asset: String },
    #[error("В релизе {tag} отсутствует файл checksums.txt для проверки SHA-256")]
    MissingChecksums { tag: String },
    #[error("Не пройдена проверка целостности SHA-256 для {asset}")]
    ChecksumMismatch { asset: String },
    #[error("Загрузка обновления отменена")]
    Cancelled,
    #[error("Ошибка записи файла обновления: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Deserialize)]
struct GhReleaseDto {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAssetDto>,
}

#[derive(Debug, Deserialize)]
struct GhAssetDto {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn build_http_client(proxy_url: &str, timeout_secs: u64) -> Result<Client, UpdateError> {
    let mut builder = Client::builder()
        .user_agent("AsrQ/0.8 (SelfUpdater)")
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(timeout_secs));
    let trimmed = proxy_url.trim();
    if !trimmed.is_empty() {
        let proxy = Proxy::all(trimmed).map_err(|e| UpdateError::InvalidProxy(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|e| UpdateError::Http(e.to_string()))
}

pub fn check_latest_github_release(
    raw_repo: &str,
    current_version: &str,
    proxy_url: &str,
    platform: UpdatePlatform,
) -> Result<UpdateCheckOutcome, UpdateError> {
    let repo_slug = normalize_github_repo(raw_repo).map_err(UpdateError::InvalidRepo)?;
    if repo_slug.is_empty() {
        return Ok(UpdateCheckOutcome::Disabled);
    }
    let expected_asset = platform
        .expected_asset_name()
        .ok_or(UpdateError::UnsupportedPlatform)?;

    let client = build_http_client(proxy_url, 20)?;
    let api_url = format!("https://api.github.com/repos/{repo_slug}/releases/latest");
    let resp = client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .map_err(|e| UpdateError::Http(e.to_string()))?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().unwrap_or_default();
        let detail = if status.as_u16() == 404 {
            "релизы ещё не опубликованы или репозиторий не найден".into()
        } else if status.as_u16() == 403 && body.to_lowercase().contains("rate limit") {
            "превышен лимит запросов GitHub API (попробуйте позже)".into()
        } else {
            body.chars().take(180).collect()
        };
        return Err(UpdateError::ApiStatus {
            status: status.as_u16(),
            detail,
        });
    }

    let dto: GhReleaseDto = resp
        .json()
        .map_err(|e| UpdateError::Http(format!("Некорректный JSON GitHub API: {e}")))?;

    if dto.draft || dto.prerelease {
        return Ok(UpdateCheckOutcome::UpToDate {
            repo_slug,
            latest_version: current_version.to_string(),
        });
    }

    let latest_version = dto
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();

    if !is_newer_version(current_version, &dto.tag_name) {
        return Ok(UpdateCheckOutcome::UpToDate {
            repo_slug,
            latest_version,
        });
    }

    let asset = dto
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(expected_asset))
        .ok_or_else(|| UpdateError::MissingAsset {
            tag: dto.tag_name.clone(),
            asset: expected_asset.to_string(),
        })?;

    let checksums = dto
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("checksums.txt"))
        .ok_or_else(|| UpdateError::MissingChecksums {
            tag: dto.tag_name.clone(),
        })?;

    Ok(UpdateCheckOutcome::Available(LatestReleaseInfo {
        repo_slug,
        tag_name: dto.tag_name,
        version: latest_version,
        release_url: dto.html_url,
        notes_markdown: dto.body.unwrap_or_default(),
        published_at: dto.published_at.unwrap_or_default(),
        asset_name: asset.name.clone(),
        asset_url: asset.browser_download_url.clone(),
        asset_size: asset.size,
        checksums_url: checksums.browser_download_url.clone(),
    }))
}

/// Downloads `checksums.txt` and the target platform artifact into `staging_dir`,
/// validates its SHA-256 digest before renaming into place, and emits `(downloaded, total)` progress.
pub fn download_and_verify_update<F>(
    release: &LatestReleaseInfo,
    staging_dir: &Path,
    proxy_url: &str,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, UpdateError>
where
    F: FnMut(u64, u64),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(UpdateError::Cancelled);
    }
    if !release.asset_url.starts_with("https://") || !release.checksums_url.starts_with("https://")
    {
        return Err(UpdateError::Http(
            "Разрешена загрузка обновлений только по HTTPS".into(),
        ));
    }

    fs::create_dir_all(staging_dir)?;
    let client = build_http_client(proxy_url, 600)?;

    // 1. Fetch & parse checksums.txt first.
    let cs_resp = client
        .get(&release.checksums_url)
        .send()
        .map_err(|e| UpdateError::Http(e.to_string()))?;
    if !cs_resp.status().is_success() {
        return Err(UpdateError::ApiStatus {
            status: cs_resp.status().as_u16(),
            detail: "Не удалось скачать checksums.txt".into(),
        });
    }
    let checksums_body = cs_resp
        .text()
        .map_err(|e| UpdateError::Http(e.to_string()))?;
    let expected_sha = parse_checksums_txt(&checksums_body, &release.asset_name)
        .ok_or_else(|| UpdateError::MissingChecksums {
            tag: release.tag_name.clone(),
        })?;
    if cancel.load(Ordering::Relaxed) {
        return Err(UpdateError::Cancelled);
    }

    // 2. Stream release binary into `.part` while computing SHA-256.
    let safe_name = Path::new(&release.asset_name)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(UpdateError::UnsupportedPlatform)?;
    let part_path = staging_dir.join(format!("{safe_name}.part"));
    let final_path = staging_dir.join(safe_name);
    let _ = fs::remove_file(&part_path);
    let _ = fs::remove_file(&final_path);

    let mut resp = client
        .get(&release.asset_url)
        .send()
        .map_err(|e| UpdateError::Http(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(UpdateError::ApiStatus {
            status: resp.status().as_u16(),
            detail: format!("Не удалось скачать {}", release.asset_name),
        });
    }

    let total_bytes = resp.content_length().unwrap_or(release.asset_size);
    let mut file = File::create(&part_path)?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut buf = [0u8; 32 * 1024];
    let mut last_tick = Instant::now();
    on_progress(0, total_bytes);

    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(UpdateError::Cancelled);
        }
        let n = resp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        if last_tick.elapsed() >= Duration::from_millis(120) {
            on_progress(downloaded, total_bytes);
            last_tick = Instant::now();
        }
    }
    file.sync_all()?;
    drop(file);
    on_progress(downloaded, total_bytes.max(downloaded));

    let actual_sha = hex::encode(hasher.finalize());
    if actual_sha != expected_sha {
        let _ = fs::remove_file(&part_path);
        return Err(UpdateError::ChecksumMismatch {
            asset: release.asset_name.clone(),
        });
    }

    fs::rename(&part_path, &final_path)?;
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_release_dto_and_verifies_sha256_logic() {
        let sample = r##"{
            "tag_name": "v0.9.0",
            "html_url": "https://github.com/sasha89sp/asrnoti/releases/tag/v0.9.0",
            "body": "Что нового\n- Самообновление",
            "published_at": "2026-12-13T10:00:00Z",
            "draft": false,
            "prerelease": false,
            "assets": [
                {"name": "AsrQ-windows-x64.exe", "browser_download_url": "https://example.com/AsrQ-windows-x64.exe", "size": 12345},
                {"name": "checksums.txt", "browser_download_url": "https://example.com/checksums.txt", "size": 256}
            ]
        }"##;
        let dto: GhReleaseDto = serde_json::from_str(sample).unwrap();
        assert_eq!(dto.tag_name, "v0.9.0");
        assert_eq!(dto.assets.len(), 2);

        let payload = b"asrq-binary-payload";
        let digest = hex::encode(Sha256::digest(payload));
        let manifest = format!("{digest}  AsrQ-windows-x64.exe\n");
        assert_eq!(
            parse_checksums_txt(&manifest, "AsrQ-windows-x64.exe").as_deref(),
            Some(digest.as_str())
        );
    }
}
