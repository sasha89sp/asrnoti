# BUGS.md — Известные ограничения ОС и открытые баги

## Ограничения среды разработки (не баги приложения)
- **[ENV-001]** В контейнере Google AI Studio Build отсутствуют `cargo`, `rustc` и Android SDK/NDK. Компиляция и прогон Rust-тестов, а также сборка `.exe` и `.apk` выполняются через GitHub Actions (`.github/workflows/build-windows.yml` и `.github/workflows/build-android.yml`).

## Известные ограничения ОС и платформенные заметки
- **[WIN-001]** Регистрация глобальных хоткеев (`Ctrl+Alt+Space`, `Ctrl+Alt+H`, `Ctrl+Alt+V`) может конфликтовать с другими системными утилитами; приложение диагностирует конфликт при запуске и отображает статус в «Настройки → Общие и ОС» и «Диагностика».
- **[WIN-002]** Для портативного режима `UserData/` нельзя размещать `voicenote.exe` внутри защищённой от записи папки `C:\Program Files\`; приложение автоматически проверяет права записи и выводит предупреждение в «Диагностика».
- **[AND-001]** На Android 13+ (API 33+) для показа уведомления `Foreground Service` требуется явное разрешение `POST_NOTIFICATIONS`, а для стабильной записи в кармане — отключение оптимизации батареи; оба статуса отслеживаются через `PermissionOnboardingHelper` и отображаются в модальном окне разрешений.
- **[AND-002]** На части прошивок Android (MIUI/HyperOS, OneUI, ColorOS) агрессивное энергосбережение может приостанавливать фоновую синхронизацию WebDAV; синхронизация по возврату в приложение, таймер и ручной Pull-to-Refresh компенсируют это поведение.
- **[STT-001]** Веса офлайн-моделей (`Sherpa-ONNX`, `Whisper`, `Vosk`) скачиваются и распаковываются автоматически, а движки `whisper-cli`, `sherpa-onnx-offline` и Python-обёртка `vosk-transcriber` на Windows устанавливаются в 1 клик через «Настройки → Запись и STT» в `UserData/models/bin/`. На Android 13+ (API 33+) доступно встроенное on-device распознавание через `Android SpeechRecognizer`, а на Windows — системный `System.Speech` (при наличии установленного языкового пакета речи Windows).

## Открытые баги
- После завершения всех доработок `v0.7.0` (офлайн-STT/авто-повтор очереди, Windows PTT/Drag & Drop/WASAPI Auto-Ducking, Android BiometricPrompt/Share-out/Material You/Proximity WakeLock/SAF/On-Device STT, умный редактор/интерактивные вложения/HTML/Joplin RAW) открытых дефектов в кодовой базе не зафиксировано; финальная сборка и прогон Rust-тестов выполняются в GitHub Actions.
