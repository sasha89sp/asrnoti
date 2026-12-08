use crate::archive_unpack::repair_unextracted_model_bin;
use crate::stt::{SttEngineKind, SttError, SttRequest};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use voicenote_core::strip_codeword_suffix;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone)]
pub struct LocalTranscript {
    pub text: String,
    pub engine_name: String,
}

#[derive(Debug, Default)]
struct SherpaFiles {
    tokens: Option<PathBuf>,
    encoder: Option<PathBuf>,
    decoder: Option<PathBuf>,
    joiner: Option<PathBuf>,
    single_onnx: Option<PathBuf>,
}

/// Checks whether a sidecar binary for the given STT engine is present in `model_dir`,
/// `UserData/models/bin/`, `UserData/models/`, or system `PATH`.
pub fn has_runtime_binary_for_engine(
    model_dir: &Path,
    models_dir: &Path,
    engine: SttEngineKind,
) -> bool {
    let bases: &[&str] = match engine {
        SttEngineKind::WhisperLargeV3Turbo => &["whisper-cli", "main"],
        SttEngineKind::SherpaOnnxGigaAm | SttEngineKind::SherpaOnnxParakeet => {
            &["sherpa-onnx-offline"]
        }
        SttEngineKind::Vosk => &["vosk-transcriber"],
        SttEngineKind::OsSystem => return crate::os_stt::has_os_system_stt(),
        SttEngineKind::GeminiApi => return false,
    };
    find_runtime_binary(model_dir, models_dir, bases).is_some()
}

/// Checks whether extracted or packaged weights exist inside `model_dir`.
pub fn has_installed_weights(model_dir: &Path, engine: SttEngineKind) -> bool {
    if !model_dir.is_dir() {
        return false;
    }
    if model_dir
        .join("model.bin")
        .metadata()
        .map(|m| m.is_file() && m.len() >= 1024)
        .unwrap_or(false)
    {
        return true;
    }
    match engine {
        SttEngineKind::WhisperLargeV3Turbo => find_largest_file_by_ext(model_dir, &["bin", "gguf"]).is_some(),
        SttEngineKind::SherpaOnnxGigaAm | SttEngineKind::SherpaOnnxParakeet => {
            let files = collect_sherpa_files(model_dir);
            files.single_onnx.is_some()
                || (files.encoder.is_some() && files.decoder.is_some() && files.joiner.is_some())
        }
        SttEngineKind::Vosk => find_vosk_model_dir(model_dir).is_some(),
        SttEngineKind::GeminiApi | SttEngineKind::OsSystem => false,
    }
}

/// Runs installed offline STT runtimes stored under `UserData/models/`.
/// When `preferred_model_id` is provided, tries that engine first, then falls back through
/// remaining installed engines by priority. Returns `Ok(None)` if no models are installed.
pub fn run_local_offline_stt(
    models_dir: &Path,
    request: &SttRequest,
    codeword: Option<&str>,
    preferred_model_id: Option<&str>,
) -> Result<Option<LocalTranscript>, SttError> {
    let mut installed_any = false;
    let mut diagnostics: Vec<String> = Vec::new();
    let models_exist = models_dir.exists();
    let pref = preferred_model_id.map(str::trim).filter(|s| !s.is_empty());

    if pref == Some("os-system-stt") {
        if let Some(res) = try_os_system_stt(request, codeword, &mut diagnostics) {
            return Ok(Some(res));
        }
    }

    let mut candidates = vec![
        ("sherpa-gigaam-v2-ru", SttEngineKind::SherpaOnnxGigaAm, &["sherpa-onnx-offline"][..], "Sherpa-ONNX GigaAM"),
        ("sherpa-parakeet-zipformer", SttEngineKind::SherpaOnnxParakeet, &["sherpa-onnx-offline"][..], "Sherpa-ONNX Parakeet"),
        ("whisper-large-v3-turbo-q5", SttEngineKind::WhisperLargeV3Turbo, &["whisper-cli", "main"][..], "whisper.cpp"),
        ("vosk-model-small-ru", SttEngineKind::Vosk, &["vosk-transcriber"][..], "Vosk"),
    ];
    if let Some(pref_id) = pref {
        if let Some(idx) = candidates.iter().position(|(id, _, _, _)| *id == pref_id) {
            let chosen = candidates.remove(idx);
            candidates.insert(0, chosen);
        }
    }

    for (model_id, kind, bin_bases, label) in candidates {
        if !models_exist { break; }
        let model_dir = models_dir.join(model_id);
        if !has_installed_weights(&model_dir, kind) { continue; }
        installed_any = true;

        if matches!(kind, SttEngineKind::SherpaOnnxGigaAm | SttEngineKind::SherpaOnnxParakeet | SttEngineKind::Vosk) {
            if let Err(err) = repair_unextracted_model_bin(&model_dir) {
                diagnostics.push(format!("{label}: {err}"));
                continue;
            }
        }
        let Some(runner) = find_runtime_binary(&model_dir, models_dir, bin_bases) else {
            let ext = if cfg!(target_os = "windows") { ".exe" } else { "" };
            diagnostics.push(format!("{label}: веса скачаны, но не установлен движок {}{ext} (нажмите «Скачать движок» в Настройки → Запись и STT)", bin_bases[0]));
            continue;
        };

        let tmp_wav = model_dir.join(format!("_stt_tmp_{}.wav", std::process::id()));
        fs::write(&tmp_wav, &request.audio_bytes)
            .map_err(|e| SttError::EngineFailure(format!("Ошибка подготовки WAV: {e}")))?;

        let run_res = match kind {
            SttEngineKind::WhisperLargeV3Turbo => run_whisper(&runner, &model_dir, &tmp_wav),
            SttEngineKind::SherpaOnnxGigaAm | SttEngineKind::SherpaOnnxParakeet => run_sherpa(&runner, &model_dir, &tmp_wav, kind),
            SttEngineKind::Vosk => run_vosk(&runner, &model_dir, &tmp_wav),
            _ => Err("Неподдерживаемый тип локального движка".into()),
        };
        let _ = fs::remove_file(&tmp_wav);

        match run_res {
            Ok(raw_text) => {
                let text = codeword.map(|cw| strip_codeword_suffix(&raw_text, cw).0).unwrap_or(raw_text);
                return Ok(Some(LocalTranscript { text, engine_name: label.to_string() }));
            }
            Err(reason) => diagnostics.push(format!("{label}: {reason}")),
        }
    }

    if pref != Some("os-system-stt") {
        if let Some(res) = try_os_system_stt(request, codeword, &mut diagnostics) {
            return Ok(Some(res));
        }
    }

    if installed_any || !diagnostics.is_empty() {
        return Err(SttError::EngineFailure(diagnostics.join("; ")));
    }
    Ok(None)
}

fn try_os_system_stt(request: &SttRequest, codeword: Option<&str>, diagnostics: &mut Vec<String>) -> Option<LocalTranscript> {
    if !crate::os_stt::has_os_system_stt() { return None; }
    match crate::os_stt::run_os_system_stt(&request.audio_bytes, "ru") {
        Ok(raw_text) => {
            let text = codeword.map(|cw| strip_codeword_suffix(&raw_text, cw).0).unwrap_or(raw_text);
            let engine_name = if cfg!(target_os = "android") { "Android Speech" } else { "Windows SAPI" };
            Some(LocalTranscript { text, engine_name: engine_name.to_string() })
        }
        Err(os_err) => { diagnostics.push(os_err); None }
    }
}

fn rel_arg(base_dir: &Path, path: &Path) -> String {
    path.strip_prefix(base_dir)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn run_whisper(runner: &Path, model_dir: &Path, wav_path: &Path) -> Result<String, String> {
    let model_file = find_largest_file_by_ext(model_dir, &["bin", "gguf"])
        .ok_or_else(|| "не найден файл весов .bin/.gguf".to_string())?;
    let model_arg = rel_arg(model_dir, &model_file);
    let wav_arg = rel_arg(model_dir, wav_path);
    let mut cmd = new_silent_cmd(runner);
    cmd.current_dir(model_dir)
        .arg("-m")
        .arg(&model_arg)
        .arg("-f")
        .arg(&wav_arg)
        .arg("-l")
        .arg("auto")
        .arg("-nt")
        .arg("--no-prints");
    let mut out = cmd
        .output()
        .map_err(|e| format!("ошибка запуска {}: {e}", runner.display()))?;
    if !out.status.success() {
        let mut retry = new_silent_cmd(runner);
        retry
            .current_dir(model_dir)
            .arg("-m")
            .arg(&model_arg)
            .arg("-f")
            .arg(&wav_arg)
            .arg("-nt");
        out = retry
            .output()
            .map_err(|e| format!("ошибка запуска {}: {e}", runner.display()))?;
    }
    if !out.status.success() {
        return Err(format_cmd_failure(&out.stderr, out.status.code()));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Err("пустой вывод распознавания".into());
    }
    Ok(text)
}

fn run_sherpa(
    runner: &Path,
    model_dir: &Path,
    wav_path: &Path,
    kind: SttEngineKind,
) -> Result<String, String> {
    let files = collect_sherpa_files(model_dir);
    let tokens = files
        .tokens
        .ok_or_else(|| "не найден tokens.txt (попробуйте удалить и перекачать модель)".to_string())?;
    let mut cmd = new_silent_cmd(runner);
    cmd.current_dir(model_dir)
        .arg("--num-threads=4")
        .arg(format!("--tokens={}", rel_arg(model_dir, &tokens)));
    if let (Some(enc), Some(dec), Some(join)) = (files.encoder, files.decoder, files.joiner) {
        let enc_arg = rel_arg(model_dir, &enc);
        cmd.arg(format!("--encoder={enc_arg}"))
            .arg(format!("--decoder={}", rel_arg(model_dir, &dec)))
            .arg(format!("--joiner={}", rel_arg(model_dir, &join)));
        if kind == SttEngineKind::SherpaOnnxParakeet
            || enc_arg.to_ascii_lowercase().contains("parakeet")
        {
            cmd.arg("--model-type=nemo_transducer");
        }
    } else if let Some(ctc) = files.single_onnx {
        cmd.arg(format!("--nemo-ctc-model={}", rel_arg(model_dir, &ctc)));
    } else {
        return Err("не найдены файлы .onnx модели".into());
    }
    cmd.arg(rel_arg(model_dir, wav_path));
    let out = cmd
        .output()
        .map_err(|e| format!("ошибка запуска {}: {e}", runner.display()))?;
    if !out.status.success() {
        return Err(format_cmd_failure(&out.stderr, out.status.code()));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let parsed = parse_sherpa_output(&stdout, &stderr);
    if parsed.is_empty() {
        return Err("пустой результат sherpa-onnx-offline".into());
    }
    Ok(parsed)
}

fn run_vosk(runner: &Path, model_dir: &Path, wav_path: &Path) -> Result<String, String> {
    let vosk_dir = find_vosk_model_dir(model_dir)
        .ok_or_else(|| "не найдена распакованная папка модели Vosk (am/final.mdl)".to_string())?;
    let out_txt = model_dir.join(format!("_stt_out_{}.txt", std::process::id()));
    let mut cmd = new_silent_cmd(runner);
    cmd.current_dir(model_dir)
        .arg("-m")
        .arg(rel_arg(model_dir, &vosk_dir))
        .arg("-i")
        .arg(rel_arg(model_dir, wav_path))
        .arg("-o")
        .arg(rel_arg(model_dir, &out_txt));
    let out = cmd
        .output()
        .map_err(|e| format!("ошибка запуска {}: {e}", runner.display()))?;
    let file_text = fs::read_to_string(&out_txt).unwrap_or_default();
    let _ = fs::remove_file(&out_txt);
    if !file_text.trim().is_empty() {
        return Ok(file_text.trim().to_string());
    }
    if !out.status.success() {
        return Err(format_cmd_failure(&out.stderr, out.status.code()));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Err("пустой вывод vosk-transcriber".into());
    }
    Ok(text)
}

fn parse_sherpa_output(stdout: &str, stderr: &str) -> String {
    for raw in stdout.lines().chain(stderr.lines()) {
        let trimmed = raw.trim();
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                if let Some(txt) = val.get("text").and_then(|v| v.as_str()) {
                    let clean = txt.trim();
                    if !clean.is_empty() {
                        return clean.to_string();
                    }
                }
            }
        }
    }
    let lines: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("----")
                && !l.ends_with(".wav")
                && !l.starts_with("Elapsed")
                && !l.starts_with("Real time")
                && !l.starts_with("num_threads")
        })
        .collect();
    lines.join(" ").trim().to_string()
}

fn new_silent_cmd(program: &Path) -> Command {
    #[cfg(target_os = "windows")]
    let cmd = {
        let is_batch = program
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
            .unwrap_or(false);
        let mut c = if is_batch {
            let mut sh = Command::new("cmd.exe");
            sh.arg("/C").arg(program);
            sh
        } else {
            Command::new(program)
        };
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let cmd = Command::new(program);
    cmd
}

fn format_cmd_failure(stderr: &[u8], code: Option<i32>) -> String {
    let err = String::from_utf8_lossy(stderr).trim().to_string();
    if err.is_empty() {
        format!("код выхода {:?}", code.unwrap_or(-1))
    } else {
        err.lines().take(2).collect::<Vec<_>>().join(" | ")
    }
}

fn find_runtime_binary(model_dir: &Path, models_dir: &Path, bases: &[&str]) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(target_os = "windows") {
        &[".exe", ".cmd"]
    } else {
        &[""]
    };
    for base in bases {
        for ext in exts {
            let exe_name = format!("{base}{ext}");
            for candidate in [
                model_dir.join(&exe_name),
                models_dir.join("bin").join(&exe_name),
                models_dir.join(&exe_name),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            if let Some(in_path) = find_on_path(&exe_name) {
                return Some(in_path);
            }
        }
    }
    None
}

fn find_on_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let p = dir.join(exe_name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn find_largest_file_by_ext(root: &Path, exts: &[&str]) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    for path in walk_files(root, 4) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if exts.contains(&ext.as_str()) {
            let len = path.metadata().map(|m| m.len()).unwrap_or(0);
            if len >= 1024 && best.as_ref().map(|(b, _)| len > *b).unwrap_or(true) {
                best = Some((len, path));
            }
        }
    }
    best.map(|(_, p)| p)
}

fn collect_sherpa_files(root: &Path) -> SherpaFiles {
    let mut out = SherpaFiles::default();
    let mut fallback_tokens: Option<PathBuf> = None;
    for path in walk_files(root, 6) {
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if fname == "tokens.txt" && out.tokens.is_none() {
            out.tokens = Some(path);
        } else if fname.contains("tokens") && fname.ends_with(".txt") && fallback_tokens.is_none() {
            fallback_tokens = Some(path);
        } else if fname.ends_with(".onnx") {
            let is_int8 = fname.contains("int8");
            if fname.contains("encoder") {
                if out.encoder.is_none() || is_int8 {
                    out.encoder = Some(path);
                }
            } else if fname.contains("decoder") {
                if out.decoder.is_none() || is_int8 {
                    out.decoder = Some(path);
                }
            } else if fname.contains("joiner") {
                if out.joiner.is_none() || is_int8 {
                    out.joiner = Some(path);
                }
            } else if out.single_onnx.is_none() || is_int8 {
                out.single_onnx = Some(path);
            }
        }
    }
    if out.tokens.is_none() {
        out.tokens = fallback_tokens;
    }
    out
}

fn find_vosk_model_dir(root: &Path) -> Option<PathBuf> {
    if root.join("am").join("final.mdl").is_file() || root.join("final.mdl").is_file() {
        return Some(root.to_path_buf());
    }
    for path in walk_files(root, 4) {
        if path.file_name().and_then(|n| n.to_str()) == Some("final.mdl") {
            if let Some(parent) = path.parent() {
                if parent.file_name().and_then(|n| n.to_str()) == Some("am") {
                    return parent.parent().map(Path::to_path_buf);
                }
                return Some(parent.to_path_buf());
            }
        }
    }
    None
}

fn walk_files(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if depth == 0 {
        return files;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return files;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            files.push(p);
        } else if p.is_dir() {
            files.extend(walk_files(&p, depth - 1));
        }
    }
    files
}
