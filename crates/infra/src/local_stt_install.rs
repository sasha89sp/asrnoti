use crate::archive_unpack::{detect_archive_kind_from_url, unpack_and_remove_archive};
use crate::stt::{validate_proxy_url, SttEngineKind, SttError};
use reqwest::blocking::Client;
use reqwest::Proxy;
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone)]
struct AssetCandidate {
    score: i32,
    name: String,
    url: String,
}

/// Downloads and unpacks official Windows STT runtime binaries + DLLs into `UserData/models/bin/`.
/// Ranks Windows x64 CLI archives ahead of C/C++ library-only SDK packages and automatically
/// falls back across top candidates and recent releases if an archive lacks the CLI executable.
pub fn install_windows_runtime_binary<F>(
    models_dir: &Path,
    engine: SttEngineKind,
    proxy_url: &str,
    mut on_progress: F,
) -> Result<PathBuf, SttError>
where
    F: FnMut(u8),
{
    if !cfg!(target_os = "windows") {
        return Err(SttError::EngineFailure(
            "Автоустановка .exe движка доступна только на Windows.".into(),
        ));
    }
    let (latest_url, list_url, expected_exes): (&str, &str, &[&str]) = match engine {
        SttEngineKind::WhisperLargeV3Turbo => (
            "https://api.github.com/repos/ggml-org/whisper.cpp/releases/latest",
            "https://api.github.com/repos/ggml-org/whisper.cpp/releases?per_page=5",
            &["whisper-cli.exe", "main.exe"],
        ),
        SttEngineKind::SherpaOnnxGigaAm | SttEngineKind::SherpaOnnxParakeet => (
            "https://api.github.com/repos/k2-fsa/sherpa-onnx/releases/latest",
            "https://api.github.com/repos/k2-fsa/sherpa-onnx/releases?per_page=5",
            &["sherpa-onnx-offline.exe"],
        ),
        SttEngineKind::Vosk => {
            return Err(SttError::EngineFailure(
                "Для Vosk на Windows нет готового .exe: установите `pip install vosk` либо используйте GigaAM / Whisper.".into(),
            ));
        }
        _ => {
            return Err(SttError::EngineFailure(
                "Для выбранного типа движка установка бинарника не требуется.".into(),
            ));
        }
    };

    validate_proxy_url(proxy_url)?;
    let mut builder = Client::builder()
        .user_agent("VoiceNote/0.7 (Windows; Rust)")
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(600));
    if !proxy_url.trim().is_empty() {
        let proxy =
            Proxy::all(proxy_url.trim()).map_err(|e| SttError::InvalidProxy(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    let client = builder
        .build()
        .map_err(|e| SttError::EngineFailure(e.to_string()))?;

    on_progress(5);
    let mut candidates = fetch_latest_candidates(&client, latest_url, engine)?;
    if candidates.is_empty() {
        candidates = fetch_recent_releases_candidates(&client, list_url, engine)?;
    }
    if candidates.is_empty() {
        return Err(SttError::EngineFailure(format!(
            "Не найден Windows x64 архив для {} в релизах GitHub.",
            expected_exes[0]
        )));
    }

    let bin_dir = models_dir.join("bin");
    let stage_dir = bin_dir.join("_stage_runtime");
    let mut tried_names: Vec<String> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();

    if let Some(found) = try_install_from_candidates(
        &client,
        &candidates,
        3,
        expected_exes,
        &stage_dir,
        &bin_dir,
        &mut tried_names,
        &mut seen_urls,
        &mut on_progress,
    )? {
        on_progress(100);
        return Ok(found);
    }

    // Fallback: inspect previous releases in case the latest release omitted a Windows CLI job.
    if let Ok(extra) = fetch_recent_releases_candidates(&client, list_url, engine) {
        if let Some(found) = try_install_from_candidates(
            &client,
            &extra,
            2,
            expected_exes,
            &stage_dir,
            &bin_dir,
            &mut tried_names,
            &mut seen_urls,
            &mut on_progress,
        )? {
            on_progress(100);
            return Ok(found);
        }
    }

    let checked = if tried_names.is_empty() {
        "нет подходящих архивов".to_string()
    } else {
        tried_names.join(", ")
    };
    Err(SttError::EngineFailure(format!(
        "В архивах GitHub ({checked}) не найден {}. Вы можете положить его вручную в UserData/models/bin/.",
        expected_exes[0]
    )))
}

#[allow(clippy::too_many_arguments)]
fn try_install_from_candidates<F>(
    client: &Client,
    candidates: &[AssetCandidate],
    max_attempts: usize,
    expected_exes: &[&str],
    stage_dir: &Path,
    bin_dir: &Path,
    tried_names: &mut Vec<String>,
    seen_urls: &mut HashSet<String>,
    on_progress: &mut F,
) -> Result<Option<PathBuf>, SttError>
where
    F: FnMut(u8),
{
    let mut attempts = 0usize;
    for cand in candidates {
        if attempts >= max_attempts {
            break;
        }
        if !seen_urls.insert(cand.url.clone()) {
            continue;
        }
        attempts += 1;
        let _ = fs::remove_dir_all(stage_dir);
        fs::create_dir_all(stage_dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;

        let kind = detect_archive_kind_from_url(&cand.url);
        let archive_path = stage_dir.join("runtime_pkg.archive");
        download_to_file(client, &cand.url, &archive_path, on_progress)?;

        on_progress(92);
        unpack_and_remove_archive(&archive_path, stage_dir, kind)?;

        let mut found_exes = Vec::new();
        collect_exe_names(stage_dir, 8, &mut found_exes);
        let matched = expected_exes.iter().find(|target| {
            found_exes
                .iter()
                .any(|f| f.eq_ignore_ascii_case(target))
        });

        if let Some(exe_name) = matched {
            copy_runtime_binaries_flat(stage_dir, bin_dir)?;
            let _ = fs::remove_dir_all(stage_dir);
            let final_path = bin_dir.join(exe_name);
            if final_path.is_file() {
                return Ok(Some(final_path));
            }
        }

        let _ = fs::remove_dir_all(stage_dir);
        let summary = if found_exes.is_empty() {
            format!("{} (нет .exe)", cand.name)
        } else {
            let sample: Vec<&str> = found_exes.iter().take(3).map(String::as_str).collect();
            format!("{} (найд.: {})", cand.name, sample.join(", "))
        };
        tried_names.push(summary);
    }
    Ok(None)
}

fn fetch_latest_candidates(
    client: &Client,
    api_url: &str,
    engine: SttEngineKind,
) -> Result<Vec<AssetCandidate>, SttError> {
    let release_json: Value = client
        .get(api_url)
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Нет доступа к GitHub Releases: {e}")))?
        .json()
        .map_err(|e| SttError::EngineFailure(format!("Ошибка ответа GitHub Releases: {e}")))?;
    Ok(rank_windows_assets(&release_json, engine))
}

fn fetch_recent_releases_candidates(
    client: &Client,
    api_url: &str,
    engine: SttEngineKind,
) -> Result<Vec<AssetCandidate>, SttError> {
    let releases: Value = client
        .get(api_url)
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Нет доступа к списку релизов GitHub: {e}")))?
        .json()
        .map_err(|e| SttError::EngineFailure(format!("Ошибка списка релизов GitHub: {e}")))?;
    let mut all = Vec::new();
    if let Some(arr) = releases.as_array() {
        for rel in arr {
            if rel.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            let ranked = rank_windows_assets(rel, engine);
            if let Some(best) = ranked.into_iter().next() {
                all.push(best);
            }
        }
    }
    Ok(all)
}

fn download_to_file<F>(
    client: &Client,
    asset_url: &str,
    archive_path: &Path,
    on_progress: &mut F,
) -> Result<(), SttError>
where
    F: FnMut(u8),
{
    let mut resp = client
        .get(asset_url)
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Ошибка скачивания движка: {e}")))?;
    if !resp.status().is_success() {
        return Err(SttError::EngineFailure(format!(
            "HTTP {} при загрузке движка",
            resp.status().as_u16()
        )));
    }

    let total = resp.content_length().unwrap_or(0);
    let mut file = File::create(archive_path).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    let mut downloaded = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|e| SttError::EngineFailure(format!("Обрыв загрузки движка: {e}")))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        downloaded = downloaded.saturating_add(n as u64);
        if total > 0 {
            let pct = ((downloaded.saturating_mul(80)) / total).clamp(10, 88) as u8;
            on_progress(pct);
        }
    }
    file.sync_all()
        .map_err(|e| SttError::EngineFailure(e.to_string()))?;
    Ok(())
}

fn rank_windows_assets(release: &Value, engine: SttEngineKind) -> Vec<AssetCandidate> {
    let Some(assets) = release.get("assets").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut ranked = Vec::new();
    for asset in assets {
        let Some(orig_name) = asset.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(url) = asset.get("browser_download_url").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = orig_name.to_ascii_lowercase();
        let is_archive = name.ends_with(".zip") || name.ends_with(".tar.bz2");
        if !is_archive {
            continue;
        }
        if let Some(score) = score_windows_asset(&name, engine) {
            ranked.push(AssetCandidate {
                score,
                name: orig_name.to_string(),
                url: url.to_string(),
            });
        }
    }
    ranked.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
    ranked
}

fn score_windows_asset(name: &str, engine: SttEngineKind) -> Option<i32> {
    match engine {
        SttEngineKind::WhisperLargeV3Turbo => {
            if name == "whisper-bin-x64.zip" || name.ends_with("whisper-bin-x64.zip") {
                return Some(100);
            }
            if name.contains("bin-x64")
                && !name.contains("cublas")
                && !name.contains("blas")
                && !name.contains("cuda")
                && !name.contains("vulkan")
            {
                return Some(80);
            }
            if name.contains("x64")
                && name.contains("win")
                && !name.contains("cublas")
                && !name.contains("cuda")
            {
                return Some(50);
            }
            None
        }
        SttEngineKind::SherpaOnnxGigaAm | SttEngineKind::SherpaOnnxParakeet => {
            if !name.contains("win-x64") {
                return None;
            }
            let excluded = [
                "cuda", "directml", "vulkan", "rknn", "qnn", "arm64", "win-x86", "jni", "csharp",
                "dotnet", "swift", "dart", "golang", "java", "nodejs", "python", "debug", "-lib.",
                "-c-api", "mtd", "mdd",
            ];
            if excluded.iter().any(|bad| name.contains(bad)) {
                return None;
            }
            // Official sherpa-onnx CLI bundles end cleanly with -win-x64-shared.tar.bz2 or -win-x64-static.tar.bz2.
            // SDK-only library archives include -mt-release-no-tts / -md-release-no-tts and may omit bin/*.exe.
            if name.ends_with("-win-x64-shared.tar.bz2") || name.ends_with("-win-x64-shared.zip") {
                return Some(100);
            }
            if name.ends_with("-win-x64-static.tar.bz2") || name.ends_with("-win-x64-static.zip") {
                return Some(96);
            }
            if name.ends_with("-win-x64.tar.bz2") || name.ends_with("-win-x64.zip") {
                return Some(92);
            }
            if name.ends_with("-win-x64-shared-no-tts.tar.bz2")
                || name.ends_with("-win-x64-shared-no-tts.zip")
            {
                return Some(86);
            }
            if name.ends_with("-win-x64-static-no-tts.tar.bz2")
                || name.ends_with("-win-x64-static-no-tts.zip")
            {
                return Some(82);
            }
            if name.contains("win-x64-shared") {
                let bonus = if name.contains("-mt-") { 5 } else { 0 };
                return Some(65 + bonus);
            }
            if name.contains("win-x64-static") {
                let bonus = if name.contains("-mt-") { 5 } else { 0 };
                return Some(40 + bonus);
            }
            Some(25)
        }
        _ => None,
    }
}

fn collect_exe_names(dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_exe_names(&p, depth - 1, out);
        } else if p.is_file() {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext == "exe" {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    out.push(name.to_string());
                }
            }
        }
    }
}

fn copy_runtime_binaries_flat(src: &Path, dst_bin: &Path) -> Result<(), SttError> {
    fs::create_dir_all(dst_bin).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    copy_recursive(src, dst_bin, 8)
}

fn copy_recursive(dir: &Path, dst_bin: &Path, depth: usize) -> Result<(), SttError> {
    if depth == 0 {
        return Ok(());
    }
    let entries = fs::read_dir(dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            copy_recursive(&p, dst_bin, depth - 1)?;
        } else if p.is_file() {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext == "exe" || ext == "dll" {
                if let Some(name) = p.file_name() {
                    let target = dst_bin.join(name);
                    let _ = fs::copy(&p, &target);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prefers_sherpa_cli_bundle_over_sdk_library_archives() {
        let rel = json!({
            "assets": [
                { "name": "sherpa-onnx-v1.12.0-win-x64-cuda.tar.bz2", "browser_download_url": "https://example/cuda.tar.bz2" },
                { "name": "sherpa-onnx-v1.12.0-win-x64-static-MD-Release-no-tts.tar.bz2", "browser_download_url": "https://example/sdk-md.tar.bz2" },
                { "name": "sherpa-onnx-v1.12.0-win-x64-static-MT-Release-no-tts.tar.bz2", "browser_download_url": "https://example/sdk-mt.tar.bz2" },
                { "name": "sherpa-onnx-v1.12.0-win-x64-shared.tar.bz2", "browser_download_url": "https://example/shared.tar.bz2" },
                { "name": "sherpa-onnx-v1.12.0-win-x64-static.tar.bz2", "browser_download_url": "https://example/static.tar.bz2" }
            ]
        });
        let ranked = rank_windows_assets(&rel, SttEngineKind::SherpaOnnxGigaAm);
        assert_eq!(ranked[0].name, "sherpa-onnx-v1.12.0-win-x64-shared.tar.bz2");
        assert_eq!(ranked[1].name, "sherpa-onnx-v1.12.0-win-x64-static.tar.bz2");
    }
}
