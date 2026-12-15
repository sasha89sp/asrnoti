use crate::archive_unpack::{detect_archive_kind_from_url, unpack_and_remove_archive};
use crate::atomic_fs::resolve_confined_path;
use crate::local_llm_catalog::{llm_models_root, sanitize_llm_model_id};
use crate::stt::{validate_proxy_url, SttError};
use crate::stt_manager::DownloadProgress;
use reqwest::blocking::Client;
use reqwest::Proxy;
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::local_llm_devices::{probe_llama_devices, select_best_llama_device};
use crate::local_llm_gpu::{
    cache_llama_devices_in_memory, cleanup_old_llama_files, has_cuda_runtime_dlls,
    invalidate_gpu_probe_cache, save_installed_backend_meta, select_install_plans_for_release,
    LlamaInstallPlan,
};
use voicenote_core::LocalLlmGpuBackend;

const LLAMA_RELEASE_LATEST: &str = "https://api.github.com/repos/ggml-org/llama.cpp/releases/latest";
const LLAMA_RELEASE_LIST: &str =
    "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=8";

/// Installs official Windows `llama-server.exe` + DLLs into `UserData/models/bin/` (Auto GPU preference).
pub fn install_windows_llama_server<F>(
    models_dir: &Path,
    proxy_url: &str,
    on_progress: F,
) -> Result<PathBuf, SttError>
where
    F: FnMut(u8),
{
    let (exe, _) = install_windows_llama_server_for_backend(
        models_dir,
        proxy_url,
        LocalLlmGpuBackend::Auto,
        on_progress,
    )?;
    Ok(exe)
}

/// Installs Windows `llama-server.exe` (+ `cudart` DLLs for CUDA) for the requested GPU/CPU backend.
pub fn install_windows_llama_server_for_backend<F>(
    models_dir: &Path,
    proxy_url: &str,
    backend: LocalLlmGpuBackend,
    mut on_progress: F,
) -> Result<(PathBuf, String), SttError>
where
    F: FnMut(u8),
{
    if !cfg!(target_os = "windows") {
        return Err(SttError::EngineFailure(
            "Автоустановка llama-server.exe доступна только на Windows.".into(),
        ));
    }
    let client = build_download_client(proxy_url, 900)?;
    on_progress(5);

    let mut candidates = fetch_llama_candidates(&client, LLAMA_RELEASE_LATEST, false, backend)?;
    if candidates.is_empty() {
        candidates = fetch_llama_candidates(&client, LLAMA_RELEASE_LIST, true, backend)?;
    }
    if candidates.is_empty() {
        return Err(SttError::EngineFailure(format!(
            "Не найден Windows x64 архив llama.cpp для режима «{}» в GitHub Releases.",
            backend.label_ru()
        )));
    }

    let bin_dir = models_dir.join("bin");
    let stage_dir = bin_dir.join("_stage_llama_server");
    let mut seen_urls = HashSet::new();

    let mut last_probe_err: Option<String> = None;

    for plan in candidates.into_iter().take(4) {
        if !seen_urls.insert(plan.main_url.clone()) {
            continue;
        }
        let _ = fs::remove_dir_all(&stage_dir);
        fs::create_dir_all(&stage_dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;

        let has_extra = plan.extra_url.is_some();
        let main_kind = detect_archive_kind_from_url(&plan.main_url);
        let main_archive = stage_dir.join("llama_pkg.zip");
        stream_download_range(
            &client,
            &plan.main_url,
            &main_archive,
            10,
            if has_extra { 56 } else { 88 },
            &mut on_progress,
        )?;
        on_progress(if has_extra { 58 } else { 90 });
        unpack_and_remove_archive(&main_archive, &stage_dir, main_kind)?;

        if let Some(extra_url) = &plan.extra_url {
            let extra_kind = detect_archive_kind_from_url(extra_url);
            let extra_archive = stage_dir.join("llama_cudart.zip");
            stream_download_range(&client, extra_url, &extra_archive, 60, 88, &mut on_progress)?;
            on_progress(91);
            unpack_and_remove_archive(&extra_archive, &stage_dir, extra_kind)?;
        }

        on_progress(94);
        fs::create_dir_all(&bin_dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;
        cleanup_old_llama_files(&bin_dir);
        invalidate_gpu_probe_cache();
        if copy_llama_server_flat(&stage_dir, &bin_dir)? {
            let _ = fs::remove_dir_all(&stage_dir);
            let final_exe = bin_dir.join("llama-server.exe");
            if final_exe.is_file() {
                if plan.backend_tag == "cuda" && !has_cuda_runtime_dlls(&bin_dir) {
                    last_probe_err = Some(
                        "В CUDA-сборке не обнаружены cudart/cublas DLL.".into(),
                    );
                    continue;
                }
                match probe_llama_devices(models_dir) {
                    Ok(devs) => {
                        let best = select_best_llama_device(&devs, plan.backend_tag, backend);
                        save_installed_backend_meta(&bin_dir, &plan, &devs, best.as_ref());
                        cache_llama_devices_in_memory(models_dir, devs);
                        on_progress(100);
                        return Ok((final_exe, plan.backend_tag.to_string()));
                    }
                    Err(e) => {
                        last_probe_err = Some(e);
                        continue;
                    }
                }
            }
        }
        let _ = fs::remove_dir_all(&stage_dir);
    }

    if let Some(err) = last_probe_err {
        return Err(SttError::EngineFailure(err));
    }
    Err(SttError::EngineFailure(
        "В архивах llama.cpp не найден llama-server.exe. Положите его вручную в UserData/models/bin/."
            .into(),
    ))
}

/// Downloads a `.gguf` model file into `UserData/models/llm/<model_id>/` and validates its GGUF header.
pub fn download_gguf_model<F>(
    models_dir: &Path,
    model_id: &str,
    download_url: &str,
    expected_size_mb: u32,
    proxy_url: &str,
    on_progress: F,
) -> Result<(PathBuf, u64), SttError>
where
    F: FnMut(DownloadProgress),
{
    download_gguf_with_mmproj(
        models_dir,
        model_id,
        download_url,
        "",
        expected_size_mb,
        proxy_url,
        on_progress,
    )
}

/// Downloads a `.gguf` model and optional Vision `--mmproj` `.gguf` file into `UserData/models/llm/<model_id>/`.
pub fn download_gguf_with_mmproj<F>(
    models_dir: &Path,
    model_id: &str,
    download_url: &str,
    mmproj_url: &str,
    expected_size_mb: u32,
    proxy_url: &str,
    mut on_progress: F,
) -> Result<(PathBuf, u64), SttError>
where
    F: FnMut(DownloadProgress),
{
    let safe_id = sanitize_llm_model_id(model_id);
    let llm_root = llm_models_root(models_dir);
    fs::create_dir_all(&llm_root).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    let target_dir = resolve_confined_path(&llm_root, Path::new(&safe_id))
        .map_err(|e| SttError::EngineFailure(e.to_string()))?;
    fs::create_dir_all(&target_dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;

    let has_mmproj = !mmproj_url.trim().is_empty();
    let (main_path, main_bytes) = download_single_gguf_into(
        &target_dir,
        &safe_id,
        download_url,
        expected_size_mb,
        proxy_url,
        |p| {
            let scaled = if has_mmproj { ((u16::from(p.pct) * 82) / 100) as u8 } else { p.pct };
            on_progress(DownloadProgress { pct: scaled.max(1), ..p });
        },
    )?;

    let mut total_bytes = main_bytes;
    if has_mmproj {
        let (_, mp_bytes) = download_single_gguf_into(
            &target_dir,
            &format!("mmproj-{safe_id}"),
            mmproj_url,
            400,
            proxy_url,
            |p| {
                let scaled = 82 + ((u16::from(p.pct) * 17) / 100) as u8;
                on_progress(DownloadProgress {
                    pct: scaled.clamp(82, 99),
                    downloaded_bytes: main_bytes.saturating_add(p.downloaded_bytes),
                    total_bytes: main_bytes.saturating_add(p.total_bytes),
                });
            },
        )?;
        total_bytes = total_bytes.saturating_add(mp_bytes);
    }

    on_progress(DownloadProgress {
        pct: 100,
        downloaded_bytes: total_bytes,
        total_bytes,
    });
    Ok((main_path, total_bytes))
}

fn download_single_gguf_into<F>(
    target_dir: &Path,
    fallback_stem: &str,
    download_url: &str,
    expected_size_mb: u32,
    proxy_url: &str,
    mut on_progress: F,
) -> Result<(PathBuf, u64), SttError>
where
    F: FnMut(DownloadProgress),
{
    let trimmed_url = download_url.trim();
    if !(trimmed_url.starts_with("https://") || trimmed_url.starts_with("http://")) {
        return Err(SttError::InvalidUrl(download_url.to_string()));
    }
    let client = build_download_client(proxy_url, 3600)?;

    let mut resp = client
        .get(trimmed_url)
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Нет связи с сервером модели: {e}")))?;
    if !resp.status().is_success() {
        return Err(SttError::EngineFailure(format!(
            "Сервер вернул HTTP {} при скачивании GGUF.",
            resp.status().as_u16()
        )));
    }

    let gguf_name = infer_gguf_filename(trimmed_url, fallback_stem);
    let part_path = target_dir.join(format!("{gguf_name}.part"));
    let final_path = target_dir.join(&gguf_name);

    let header_len = resp.content_length().unwrap_or(0);
    let fallback_len = u64::from(expected_size_mb).saturating_mul(1024 * 1024);
    let effective_total = if header_len > 0 { header_len } else { fallback_len };

    let mut out = File::create(&part_path).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    on_progress(DownloadProgress {
        pct: 1,
        downloaded_bytes: 0,
        total_bytes: effective_total,
    });

    let mut downloaded = 0u64;
    let mut header_magic = [0u8; 4];
    let mut magic_len = 0usize;
    let mut buf = [0u8; 64 * 1024];

    loop {
        let read = match resp.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                drop(out);
                let _ = fs::remove_file(&part_path);
                return Err(SttError::EngineFailure(format!("Обрыв загрузки GGUF: {e}")));
            }
        };
        if read == 0 {
            break;
        }
        if magic_len < 4 {
            let take = (4 - magic_len).min(read);
            header_magic[magic_len..magic_len + take].copy_from_slice(&buf[..take]);
            magic_len += take;
            if magic_len == 4 && &header_magic != b"GGUF" {
                drop(out);
                let _ = fs::remove_file(&part_path);
                return Err(SttError::EngineFailure(
                    "Ссылка не отдаёт файл формата GGUF (получен HTML или повреждённый заголовок)."
                        .into(),
                ));
            }
        }
        if let Err(e) = out.write_all(&buf[..read]) {
            drop(out);
            let _ = fs::remove_file(&part_path);
            return Err(SttError::EngineFailure(format!("Ошибка записи GGUF: {e}")));
        }
        downloaded = downloaded.saturating_add(read as u64);
        let pct = if effective_total > 0 {
            ((downloaded.saturating_mul(99)) / effective_total).clamp(1, 99) as u8
        } else {
            50
        };
        on_progress(DownloadProgress {
            pct,
            downloaded_bytes: downloaded,
            total_bytes: effective_total,
        });
    }

    if downloaded < 1024 * 1024 {
        drop(out);
        let _ = fs::remove_file(&part_path);
        return Err(SttError::EngineFailure(
            "Скачанный файл меньше 1 МБ — проверьте ссылку или доступ к HuggingFace.".into(),
        ));
    }

    out.sync_all()
        .map_err(|e| SttError::EngineFailure(e.to_string()))?;
    drop(out);
    fs::rename(&part_path, &final_path).map_err(|e| SttError::EngineFailure(e.to_string()))?;

    on_progress(DownloadProgress {
        pct: 100,
        downloaded_bytes: downloaded,
        total_bytes: downloaded,
    });
    Ok((final_path, downloaded))
}

pub fn delete_gguf_model(models_dir: &Path, model_id: &str) -> Result<(), SttError> {
    let llm_root = llm_models_root(models_dir);
    let safe_id = sanitize_llm_model_id(model_id);
    let target = resolve_confined_path(&llm_root, Path::new(&safe_id))
        .map_err(|e| SttError::EngineFailure(e.to_string()))?;
    if target.exists() {
        fs::remove_dir_all(&target).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    }
    Ok(())
}

fn build_download_client(proxy_url: &str, timeout_secs: u64) -> Result<Client, SttError> {
    validate_proxy_url(proxy_url)?;
    let mut builder = Client::builder()
        .user_agent("VoiceNote/0.7 (Windows; Rust)")
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(timeout_secs));
    if !proxy_url.trim().is_empty() {
        let proxy =
            Proxy::all(proxy_url.trim()).map_err(|e| SttError::InvalidProxy(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|e| SttError::EngineFailure(e.to_string()))
}

fn infer_gguf_filename(url: &str, safe_id: &str) -> String {
    let without_query = url.split('?').next().unwrap_or(url);
    if let Some(last) = without_query.rsplit('/').next() {
        let clean = sanitize_llm_model_id(last);
        if clean.to_ascii_lowercase().ends_with(".gguf") {
            return clean;
        }
    }
    format!("{safe_id}.gguf")
}

fn fetch_llama_candidates(
    client: &Client,
    api_url: &str,
    is_array: bool,
    backend: LocalLlmGpuBackend,
) -> Result<Vec<LlamaInstallPlan>, SttError> {
    let val: Value = client
        .get(api_url)
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Нет доступа к GitHub Releases: {e}")))?
        .json()
        .map_err(|e| SttError::EngineFailure(format!("Ошибка ответа GitHub Releases: {e}")))?;
    if !is_array {
        return Ok(select_install_plans_for_release(&val, backend));
    }
    let mut out = Vec::new();
    if let Some(arr) = val.as_array() {
        for rel in arr {
            if rel.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            out.extend(select_install_plans_for_release(rel, backend));
        }
    }
    Ok(out)
}

fn stream_download_range<F>(
    client: &Client,
    url: &str,
    dest: &Path,
    start_pct: u8,
    end_pct: u8,
    on_progress: &mut F,
) -> Result<(), SttError>
where
    F: FnMut(u8),
{
    let mut resp = client
        .get(url)
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Ошибка скачивания llama-server: {e}")))?;
    if !resp.status().is_success() {
        return Err(SttError::EngineFailure(format!(
            "HTTP {} при скачивании llama-server",
            resp.status().as_u16()
        )));
    }
    let total = resp.content_length().unwrap_or(0);
    let mut file = File::create(dest).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    let mut downloaded = 0u64;
    let mut buf = [0u8; 64 * 1024];
    let span = u64::from(end_pct.saturating_sub(start_pct)).max(1);
    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|e| SttError::EngineFailure(format!("Обрыв загрузки llama-server: {e}")))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        downloaded = downloaded.saturating_add(n as u64);
        if total > 0 {
            let pct = u64::from(start_pct) + (downloaded.saturating_mul(span) / total);
            on_progress(pct.clamp(u64::from(start_pct), u64::from(end_pct)) as u8);
        }
    }
    file.sync_all()
        .map_err(|e| SttError::EngineFailure(e.to_string()))?;
    Ok(())
}

fn copy_llama_server_flat(src: &Path, dst_bin: &Path) -> Result<bool, SttError> {
    fs::create_dir_all(dst_bin).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    let mut has_server = false;
    copy_llama_recursive(src, dst_bin, 8, &mut has_server)?;
    Ok(has_server)
}

fn copy_llama_recursive(
    dir: &Path,
    dst_bin: &Path,
    depth: usize,
    has_server: &mut bool,
) -> Result<(), SttError> {
    if depth == 0 {
        return Ok(());
    }
    let entries = fs::read_dir(dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            copy_llama_recursive(&p, dst_bin, depth - 1, has_server)?;
        } else if p.is_file() {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if fname.eq_ignore_ascii_case("llama-server.exe") {
                *has_server = true;
            }
            if ext == "dll" || fname.eq_ignore_ascii_case("llama-server.exe") {
                let _ = fs::copy(&p, dst_bin.join(fname));
            }
        }
    }
    Ok(())
}
