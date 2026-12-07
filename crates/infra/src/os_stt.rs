use std::sync::OnceLock;

#[cfg(target_os = "windows")]
use std::fs;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
use std::process::Command;

/// Platform hook signature for native OS speech-to-text (e.g. Android SpeechRecognizer via JNI).
pub type ExternalOsSttFn = fn(&[u8], &str) -> Result<String, String>;

static EXTERNAL_OS_STT_HOOK: OnceLock<ExternalOsSttFn> = OnceLock::new();

/// Registers a platform-native OS speech recognizer hook (used by Android JNI).
pub fn register_external_os_stt_hook(cb: ExternalOsSttFn) {
    let _ = EXTERNAL_OS_STT_HOOK.set(cb);
}

/// Returns `true` when the current OS provides a usable system speech-to-text bridge.
pub fn has_os_system_stt() -> bool {
    if EXTERNAL_OS_STT_HOOK.get().is_some() {
        return true;
    }
    cfg!(target_os = "windows")
}

/// Runs native OS speech recognition on WAV PCM16 audio bytes.
/// - Android: delegates to registered JNI `SpeechRecognizer` bridge (`AndroidOsStt.kt`).
/// - Windows: invokes `System.Speech.Recognition.SpeechRecognitionEngine` via hidden PowerShell.
pub fn run_os_system_stt(wav_bytes: &[u8], lang_hint: &str) -> Result<String, String> {
    if let Some(hook) = EXTERNAL_OS_STT_HOOK.get() {
        return hook(wav_bytes, lang_hint);
    }

    #[cfg(target_os = "windows")]
    {
        run_windows_sapi_stt(wav_bytes, lang_hint)
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (wav_bytes, lang_hint);
        Err("Системный движок распознавания речи ОС недоступен на этой платформе.".into())
    }
}

#[cfg(target_os = "windows")]
fn run_windows_sapi_stt(wav_bytes: &[u8], lang_hint: &str) -> Result<String, String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_wav = std::env::temp_dir().join(format!(
        "voicenote_sapi_{}_{nanos}.wav",
        std::process::id()
    ));
    fs::write(&tmp_wav, wav_bytes).map_err(|e| format!("Не удалось записать временный WAV: {e}"))?;

    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Speech
$wav = $env:VOICENOTE_WAV_PATH
$hint = $env:VOICENOTE_STT_LANG
$installed = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers()
if (-not $installed -or $installed.Count -eq 0) {
    [Console]::Error.WriteLine('NO_SPEECH_PACK')
    exit 2
}
$recInfo = $null
if ($hint) {
    $recInfo = $installed | Where-Object { $_.Culture.Name -like "$hint*" } | Select-Object -First 1
}
if (-not $recInfo) {
    $recInfo = $installed | Select-Object -First 1
}
$engine = New-Object System.Speech.Recognition.SpeechRecognitionEngine($recInfo.Culture)
$engine.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))
$engine.SetInputToWaveFile($wav)
$sb = New-Object System.Text.StringBuilder
while ($true) {
    $res = $engine.Recognize()
    if ($null -eq $res) { break }
    if ($res.Text) {
        if ($sb.Length -gt 0) { [void]$sb.Append(' ') }
        [void]$sb.Append($res.Text)
    }
}
$engine.Dispose()
Write-Output $sb.ToString().Trim()
"#;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("powershell.exe");
    cmd.creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .env("VOICENOTE_WAV_PATH", &tmp_wav)
        .env("VOICENOTE_STT_LANG", lang_hint);

    let out = cmd.output();
    let _ = fs::remove_file(&tmp_wav);

    let output = out.map_err(|e| format!("Не удалось запустить Windows SAPI: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if !output.status.success() {
        if stderr.contains("NO_SPEECH_PACK") || output.status.code() == Some(2) {
            return Err(
                "В Windows не установлен языковой пакет распознавания речи (Параметры → Время и язык → Речь) или скачайте локальную модель GigaAM / Whisper."
                    .into(),
            );
        }
        let detail = stderr.lines().take(2).collect::<Vec<_>>().join(" | ");
        return Err(if detail.is_empty() {
            format!("Windows SAPI завершился с кодом {:?}", output.status.code())
        } else {
            format!("Windows SAPI: {detail}")
        });
    }

    if stdout.is_empty() {
        return Err(
            "Windows SAPI не распознал речь (проверьте язык диктовки Windows или скачайте GigaAM / Whisper)."
                .into(),
        );
    }
    Ok(stdout)
}

/// Installs Python `vosk` module and generates a Windows `.cmd` + `.py` runner under `models_dir/bin/`.
pub(crate) fn install_vosk_python_runtime<F>(
    models_dir: &std::path::Path,
    on_progress: &mut F,
) -> Result<std::path::PathBuf, crate::stt::SttError>
where
    F: FnMut(u8),
{
    use crate::stt::SttError;
    on_progress(15);
    let mut found_py: Option<(&str, &[&str])> = None;
    for (prog, prefix) in [
        ("py", &["-3"][..]),
        ("python", &[][..]),
        ("python3", &[][..]),
    ] {
        let mut cmd = std::process::Command::new(prog);
        #[cfg(target_os = "windows")]
        cmd.creation_flags(0x0800_0000);
        if cmd
            .args(prefix)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            found_py = Some((prog, prefix));
            break;
        }
    }
    let Some((py_prog, py_prefix)) = found_py else {
        return Err(SttError::EngineFailure(
            "Python 3 не найден в PATH. Установите Python 3 с python.org (или используйте GigaAM / Whisper).".into(),
        ));
    };

    on_progress(40);
    let mut pip = std::process::Command::new(py_prog);
    #[cfg(target_os = "windows")]
    pip.creation_flags(0x0800_0000);
    let out = pip
        .args(py_prefix)
        .args(["-m", "pip", "install", "--user", "--quiet", "vosk"])
        .output()
        .map_err(|e| SttError::EngineFailure(format!("Ошибка запуска pip: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(SttError::EngineFailure(format!(
            "pip install vosk не удался: {err}"
        )));
    }

    on_progress(85);
    let bin_dir = models_dir.join("bin");
    std::fs::create_dir_all(&bin_dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    let py_script = bin_dir.join("vosk-transcriber.py");
    let script_body = "import argparse,json,wave,vosk\n\
vosk.SetLogLevel(-1)\n\
p=argparse.ArgumentParser()\n\
p.add_argument('-m',required=True);p.add_argument('-i',required=True);p.add_argument('-o',required=True)\n\
a=p.parse_args()\n\
wf=wave.open(a.i,'rb')\n\
rec=vosk.KaldiRecognizer(vosk.Model(a.m),wf.getframerate())\n\
parts=[]\n\
while True:\n\
 d=wf.readframes(4000)\n\
 if not d: break\n\
 if rec.AcceptWaveform(d):\n\
  t=json.loads(rec.Result()).get('text','').strip()\n\
  if t: parts.append(t)\n\
t=json.loads(rec.FinalResult()).get('text','').strip()\n\
if t: parts.append(t)\n\
open(a.o,'w',encoding='utf-8').write(' '.join(parts))\n";
    std::fs::write(&py_script, script_body).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    let cmd_path = bin_dir.join("vosk-transcriber.cmd");
    let py_call = if py_prefix.is_empty() {
        py_prog.to_string()
    } else {
        format!("{py_prog} {}", py_prefix.join(" "))
    };
    let cmd_body = format!("@echo off\r\n{py_call} \"%~dp0vosk-transcriber.py\" %*\r\n");
    std::fs::write(&cmd_path, cmd_body).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    on_progress(100);
    Ok(cmd_path)
}
