use crate::archive_unpack::{detect_archive_kind_from_url, unpack_and_remove_archive};
use crate::stt::{validate_proxy_url, SttEngineKind, SttError};
use reqwest::blocking::Client;
use reqwest::Proxy;
use serde_json::Value;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Downloads and unpacks official Windows STT runtime binaries + DLLs into `UserData/models/bin/`.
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
    let (api_url, expected_exe) = match engine {
        SttEngineKind::WhisperLargeV3Turbo => (
            "https://api.github.com/repos/ggml-org/whisper.cpp/releases/latest",
            "whisper-cli.exe",
        ),
        SttEngineKind::SherpaOnnxGigaAm | SttEngineKind::SherpaOnnxParakeet => (
            "https://api.github.com/repos/k2-fsa/sherpa-onnx/releases/latest",
            "sherpa-onnx-offline.exe",
        ),
        SttEngineKind::Vosk => {
            return Err(SttError::EngineFailure(
                "Для Vosk на Windows установите Python (`pip install vosk`) либо скачайте бинарник для GigaAM/Whisper.".into(),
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
    let release_json: Value = client
        .get(api_url)
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Нет доступа к GitHub Releases: {e}")))?
        .json()
        .map_err(|e| SttError::EngineFailure(format!("Ошибка ответа GitHub Releases: {e}")))?;

    let asset_url = select_windows_asset(&release_json, engine).ok_or_else(|| {
        SttError::EngineFailure(format!(
            "Не найден Windows x64 архив для {expected_exe} в последнем релизе GitHub."
        ))
    })?;

    let bin_dir = models_dir.join("bin");
    let stage_dir = bin_dir.join("_stage_runtime");
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;

    let kind = detect_archive_kind_from_url(&asset_url);
    let archive_path = stage_dir.join("runtime_pkg.archive");
    let mut resp = client
        .get(&asset_url)
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Ошибка скачивания движка: {e}")))?;
    if !resp.status().is_success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(SttError::EngineFailure(format!(
            "HTTP {} при загрузке движка",
            resp.status().as_u16()
        )));
    }

    let total = resp.content_length().unwrap_or(0);
    let mut file = File::create(&archive_path).map_err(|e| SttError::EngineFailure(e.to_string()))?;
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
            let pct = ((downloaded.saturating_mul(85)) / total).clamp(10, 88) as u8;
            on_progress(pct);
        }
    }
    drop(file);

    on_progress(92);
    unpack_and_remove_archive(&archive_path, &stage_dir, kind)?;
    copy_runtime_binaries_flat(&stage_dir, &bin_dir)?;
    let _ = fs::remove_dir_all(&stage_dir);

    let exe_path = bin_dir.join(expected_exe);
    if !exe_path.is_file() {
        return Err(SttError::EngineFailure(format!(
            "Архив распакован, но {expected_exe} не найден. Проверьте UserData/models/bin/"
        )));
    }
    on_progress(100);
    Ok(exe_path)
}

fn select_windows_asset(release: &Value, engine: SttEngineKind) -> Option<String> {
    let assets = release.get("assets")?.as_array()?;
    let mut fallback: Option<String> = None;
    for asset in assets {
        let name = asset.get("name")?.as_str()?.to_ascii_lowercase();
        let url = asset.get("browser_download_url")?.as_str()?;
        let is_archive = name.ends_with(".zip") || name.ends_with(".tar.bz2");
        if !is_archive {
            continue;
        }
        match engine {
            SttEngineKind::WhisperLargeV3Turbo => {
                if name.contains("whisper-bin-x64.zip") {
                    return Some(url.to_string());
                }
                if name.contains("bin-x64") && !name.contains("cublas") && !name.contains("blas") {
                    fallback = Some(url.to_string());
                }
            }
            SttEngineKind::SherpaOnnxGigaAm | SttEngineKind::SherpaOnnxParakeet => {
                if name.contains("win-x64") && name.contains("static") {
                    return Some(url.to_string());
                }
                if name.contains("win-x64") && fallback.is_none() {
                    fallback = Some(url.to_string());
                }
            }
            _ => {}
        }
    }
    fallback
}

fn copy_runtime_binaries_flat(src: &Path, dst_bin: &Path) -> Result<(), SttError> {
    fs::create_dir_all(dst_bin).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    copy_recursive(src, dst_bin, 5)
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
