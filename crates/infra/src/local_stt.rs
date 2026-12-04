use crate::stt::{SttError, SttRequest};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use voicenote_core::strip_codeword_suffix;

#[derive(Debug, Clone)]
pub struct LocalTranscript {
    pub text: String,
    pub engine_name: String,
}

/// Runs installed offline STT runtimes stored under `UserData/models/` without requiring
/// cloud connectivity. Supports bundled local sidecar executables (`whisper-cli`,
/// `sherpa-onnx-offline`, `vosk-transcriber`) placed alongside downloaded model weights.
pub fn run_local_offline_stt(
    models_dir: &Path,
    request: &SttRequest,
    codeword: Option<&str>,
) -> Result<Option<LocalTranscript>, SttError> {
    if !models_dir.exists() {
        return Ok(None);
    }

    let candidates = [
        ("whisper-large-v3-turbo-q5", "whisper-cli", "whisper.cpp"),
        ("sherpa-gigaam-v2-ru", "sherpa-onnx-offline", "Sherpa-ONNX GigaAM"),
        ("sherpa-parakeet-zipformer", "sherpa-onnx-offline", "Sherpa-ONNX Parakeet"),
        ("vosk-model-small-ru", "vosk-transcriber", "Vosk"),
    ];

    for (model_id, bin_base, label) in candidates {
        let model_dir = models_dir.join(model_id);
        let model_file = model_dir.join("model.bin");
        if !model_file.is_file() {
            continue;
        }
        let Some(runner) = find_runtime_binary(&model_dir, models_dir, bin_base) else {
            continue;
        };

        let tmp_wav = model_dir.join(format!("_stt_tmp_{}.wav", std::process::id()));
        fs::write(&tmp_wav, &request.audio_bytes)
            .map_err(|e| SttError::EngineFailure(format!("Ошибка подготовки WAV: {e}")))?;

        let output = match bin_base {
            "whisper-cli" => Command::new(&runner)
                .arg("-m")
                .arg(&model_file)
                .arg("-f")
                .arg(&tmp_wav)
                .arg("-nt")
                .output(),
            "vosk-transcriber" => Command::new(&runner)
                .arg("-m")
                .arg(&model_dir)
                .arg("-i")
                .arg(&tmp_wav)
                .output(),
            _ => Command::new(&runner)
                .arg(format!("--model={}", model_file.display()))
                .arg(&tmp_wav)
                .output(),
        };

        // Always wipe temporary WAV immediately after local inference finishes.
        let _ = fs::remove_file(&tmp_wav);

        let out = output.map_err(|e| {
            SttError::EngineFailure(format!("Не удалось запустить локальный движок {label}: {e}"))
        })?;
        if !out.status.success() {
            continue;
        }
        let raw_text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if raw_text.is_empty() {
            continue;
        }
        let clean = match codeword {
            Some(cw) => strip_codeword_suffix(&raw_text, cw).0,
            None => raw_text,
        };
        return Ok(Some(LocalTranscript {
            text: clean,
            engine_name: label.to_string(),
        }));
    }

    Ok(None)
}

fn find_runtime_binary(model_dir: &Path, models_dir: &Path, base: &str) -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        format!("{base}.exe")
    } else {
        base.to_string()
    };
    let in_model = model_dir.join(&exe_name);
    if in_model.is_file() {
        return Some(in_model);
    }
    let in_root = models_dir.join("bin").join(&exe_name);
    if in_root.is_file() {
        return Some(in_root);
    }
    None
}
