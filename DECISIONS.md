# DECISIONS.md — Принятые архитектурные решения и зависимости

## ADR-001: 5-крейтовый Cargo Workspace (`core`, `infra`, `platform`, `app`, `ui`)
- **Решение**: разделить проект на 5 изолированных крейтов с однонаправленными зависимостями (`app` → `ui`, `core`, `infra`, `platform`; `infra` → `core`; `platform` → `core`; `ui` независим от бизнес-логики).
- **Почему**: гарантирует 0% привязки бизнес-логики к ОС, ускоряет инкрементальную компиляцию, удерживает файлы строго в лимите до 400–500 строк и упрощает добавление Linux/macOS/iOS.

## ADR-002: Нативный UI на Slint (`slint = "1.9"`, `slint-build = "1.9"`) без веб-технологий
- **Решение**: использовать Slint с компиляцией `.slint` на этапе сборки (`build.rs`) и нативными бэкендами (`winit` на Windows, `backend-android-activity-06` на Android).
- **Почему**: минимальный размер `.exe`/`.apk`, низкое потребление RAM (~20–35 MB), нативный FPS, отсутствие WebView/HTML/JS внутри приложения.

## ADR-003: Тонкий Kotlin/Gradle-слой для Android поверх Rust `cdylib`
- **Решение**: собирать `crates/app` как `cdylib` (`libvoicenote_app.so`) через `cargo-ndk` для `arm64-v8a` и упаковывать в стандартный Gradle-проект в `android/` с `MainActivity : NativeActivity`, `RecordingForegroundService`, `QuickRecordTileService` и `VoiceNoteWidgetProvider`.
- **Почему**: чистый `cargo-apk` не позволяет полноценно реализовать виджет, плитку шторки, `Foreground Service` + `WakeLock`, перехват `voicenote://toggle` / Share-in и аппаратный `Android Keystore + биометрия`.

## ADR-004: Поэтапное подключение нативных C/C++-зависимостей (SQLCipher, офлайн-STT)
- **Решение**: на Шаге 1 закрепить контракты (`StoragePort`, `SttEngine`, `CryptoVault` на чистом Rust `argon2` + `aes-gcm`) и проверяемую кросс-сборку в GitHub Actions для Windows и Android; тяжёлые C/C++-биндинги (`rusqlite` с `bundled-sqlcipher-vendored-openssl`, `whisper-rs`, `sherpa-rs`, `vosk`) подключать на Шагах 2–3 под отдельными Cargo features с проверкой кросс-компиляции в CI.
- **Почему**: гарантирует «зелёную» сборку `.exe` и `.apk` с первого коммита и исключает поломку CI из-за конфликтов NDK/OpenSSL на старте.

## ADR-005: Модели Gemini API по умолчанию и авто-фоллбэк
- **Решение**: по умолчанию для аудио-транскрибации и ИИ-сводок («Итоги дня» и пакетной сводки) используется актуальная мультимодальная модель `gemini-3.5-flash-lite` (с быстрым переключением на `gemini-3.5-flash` или произвольный ID); при запуске устаревшие имена (`gemini-2.5-flash`, `gemini-3.5-transcribe`, `gemini-4-hydrogen`) автоматически мигрируются, а при HTTP 404 клиент извлекает рекомендованную модель из ответа Google (`use models/<name>`) и повторяет запрос, не скрывая реальную ошибку API.
- **Почему**: Google закрыл доступ новых пользователей к `gemini-2.5-flash`; переход на `gemini-3.5-flash-lite` и динамический фоллбэк по тексту 404 гарантируют стабильную работу с актуальными ключами Google AI Studio.

## ADR-006: Служебная обвязка Google AI Studio Build
- **Решение**: оставить в корне минимальный `package.json` / `src/App.tsx` (не участвуют в сборке Cargo и Gradle) только для корректной работы контейнера Google AI Studio, где установлен Node.js и отсутствует `rustc`/Android NDK.
- **Почему**: реальная сборка `.exe` и `.apk` выполняется в GitHub Actions, а минимальная страница статуса в AI Studio не нарушает чистоту нативных бинарников.

## ADR-007: Персистентная БД на `rusqlite` (bundled + FTS5) с опциональной фичей `sqlcipher`
- **Решение**: использовать `rusqlite = { version = "0.32", features = ["bundled"] }` по умолчанию с явным флагом `LIBSQLITE3_FLAGS = "-DSQLITE_ENABLE_FTS5"` в `.cargo/config.toml` и дополнительной Cargo-фичей `sqlcipher = ["rusqlite/bundled-sqlcipher-vendored-openssl"]`.
- **Почему**: гарантирует работающий полнотекстовый поиск FTS5 (`unicode61`) и безопасные снимки (`VACUUM INTO`) одновременно на Windows MSVC и Android NDK (`cargo-ndk`), не ломая кросс-сборку зависимостью от OpenSSL до явного включения `sqlcipher`.

## ADR-008: HTTP/TLS-клиент `reqwest` (`blocking` + `rustls-tls-webpki-roots` + `socks`)
- **Решение**: использовать `reqwest` 0.12 с `default-features = false`, `blocking`, `rustls-tls-webpki-roots`, `socks`, `json` на фоновых потоках (`std::thread::spawn` + `slint::invoke_from_event_loop`).
- **Почему**: на Android `rustls-platform-verifier` требует отдельной JNI-инициализации и паникует без неё, а OpenSSL усложняет кросс-компиляцию; `webpki-roots` даёт предсказуемый HTTPS + HTTP/SOCKS5-прокси на обеих ОС без блокировки UI и без тяжеловесного рантайма `tokio`.

## ADR-009: Чистый Rust-крейт `tar` (`0.4`) для архивов Joplin `.jex`
- **Решение**: использовать `tar = "0.4"` для экспорта и импорта Joplin `.jex` с собственной проверкой всех путей записей (отклонение абсолютных путей, `..`, симлинков и записей > 100 МБ).
- **Почему**: формат `.jex` в Joplin — это стандартный несжатый TAR-архив; крейт `tar` написан полностью на чистом Rust без C-библиотек, не усложняет кросс-компиляцию Windows MSVC и Android NDK и даёт полный контроль над безопасностью распаковки.

## ADR-010: Криптографическая проверка мастер-пароля и Recovery Key (`vault.meta`) + WebDAV lock/lease
- **Решение**: хранить в `UserData/db/vault.meta` только соли Argon2id, аутентифицированный проверочный блок AES-256-GCM и мастер-ключ, завёрнутый ключом восстановления (`VN26-...`); синхронизацию WebDAV защищать временным файлом аренды `locks/sync.lease` (TTL 120 с) и объектами `<uuid>.enc`.
- **Почему**: исключает хранение паролей в открытом виде, гарантирует криптографический отказ при неверном пароле и предотвращает гонки записи при одновременной синхронизации Windows и Android.

## ADR-011: Прямые Win32-интеграции Windows через официальный `windows-sys` (`0.59`)
- **Решение**: использовать легковесный `windows-sys = "0.59"` (под `target_os = "windows"`) для Single Instance (`CreateMutexW`), DPAPI (`CryptProtectData`), системного трея (`Shell_NotifyIconW`), глобальных хоткеев (`RegisterHotKey`), автовставки (`SendInput` + `CF_UNICODETEXT`), автозапуска (реестр `HKCU\...\Run` с автопочинкой пути), автоприглушения (`waveOutSetVolume`) и мониторинга RAM (`K32GetProcessMemoryInfo`).
- **Почему**: исключает тяжёлые сторонние обёртки, гарантирует минимальный размер портативного `.exe`, быструю компиляцию на `windows-latest` и точный контроль над диагностикой конфликтов хоткеев и фокусом окон.

## ADR-012: Экспорт JNI-символов из `voicenote-app` (`cdylib`) через `jni` (`0.21`)
- **Решение**: разместить функции `#[no_mangle] pub extern "system" fn Java_app_voicenote_NativeBridge_*` непосредственно в крейте `voicenote-app` (`cdylib`) с пересылкой в общую потокобезопасную очередь `PlatformEvent`.
- **Почему**: исключает удаление JNI-символов компоновщиком при сборке `libvoicenote_app.so` и объединяет обработку системных событий Windows (трей/хоткеи/Drag & Drop) и Android (`voicenote://toggle`, Widget, Quick Tile, Share-in, Proximity, разрешения) в едином неблокирующем насосе событий.

## ADR-013: Слияние настроек по счётчику `config_rev`, словарь `I18n` в Slint и манифест `PerMonitorV2`
- **Решение**: синхронизировать переносимые настройки (`PortableSyncConfig`) через WebDAV по монотонному счётчику `config_rev` (с `device_id` tie-breaker), выделить перевод UI в реактивный Slint `global I18n` и вшивать `PerMonitorV2` DPI-манифест в `voicenote.exe` через `crates/app/build.rs`.
- **Почему**: исключает поломку слияния настроек при рассинхроне часов устройств и изолирует машинно-локальные поля (пути, геометрию окна, автозапуск, микрофон, секреты), обеспечивает мгновенное переключение `RU/EN` без перезапуска и гарантирует чёткий HiDPI-рендеринг Windows.

## ADR-014: Полноценный нативный рендерер предпросмотра и модульное разделение контроллеров (`v0.6.0`)
- **Решение**: реализовать разбор Markdown-блоков (`parse_preview_blocks` в `presenter_editor.rs`) с интерактивными чекбоксами и ссылками `:/<id>` через нативный `note_preview.slint` без использования HTML/WebView; вынести WebDAV-блобы в `webdav_blobs.rs`, политики записи в `audio_policy_pump.rs`, а крупные контроллеры и UI-компоненты разбить на специализированные модули (`modal_controller.rs`, `editor_controller.rs`, `joplin_controller.rs`, `presenter_lists.rs`, `note_card.slint`, `editor_bars.slint`, `settings_stt.slint`, `window_overlays.slint`).
- **Почему**: гарантирует 100% нативность без веб-движка внутри бинарников, удерживает все исходные файлы в строгом лимите `< 500` строк (`AGENTS.md`) и завершает визуальный и функциональный паритет с эталонным симулятором.

## ADR-015: Чистые Rust-декомпрессоры `bzip2-rs` / `zip` и локальная геометрия панелей (`PanelSplitter`)
- **Решение**: добавить чистые Rust-крейты `bzip2-rs = "0.1"` и `zip = { version = "2.2", default-features = false, features = ["deflate"] }` в `crates/infra/Cargo.toml` для безопасной авто-распаковки архивов моделей офлайн-STT (`archive_unpack.rs`) без нативных C-зависимостей `libbz2`/`zlib`; ширину левой панели и пропорцию списка/редактора (`sidebar_width`, `notes_list_ratio_pct`) хранить локально в `WindowsConfig` (исключены из `PortableSyncConfig`) и обновлять через перетаскиваемый `PanelSplitter` без циклических привязок в Slint.
- **Почему**: ранее загружаемые `.tar.bz2` и `.zip` модели сохранялись как сжатый `model.bin`, из-за чего `sherpa-onnx-offline` и `vosk-transcriber` не находили веса; чистый Rust исключает сбои кросс-сборки Windows/Android, а нисходящий расчёт ширин от `MainWindow` гарантирует отсутствие обрезания элементов и циклов вёрстки Slint 1.9.

## ADR-016: Многосегментный предпросмотр, глобальные оверлеи Slint 1.9, напоминания To-Do и авто-установка `.exe` STT (`v0.7.0`)
- **Решение**: реализовать разметку внутристрочных стилей Markdown (`markdown_preview.rs` → `PreviewSpanItem[]`) с нативными линиями `1px` для underline/strikethrough, вынести ПКМ-меню и подсказки в глобальные верхние слои `ContextMenuOverlay` и `TooltipOverlay` на базе стандартных `TouchArea`, добавить планировщик уведомлений задач (`todo_scheduler.rs`, Win32/Toast уведомления и Android `AlarmManager` + `BootCompletedReceiver`) и 1-клик загрузчик бинарников `whisper-cli`/`sherpa-onnx-offline` (`local_stt_install.rs`) без добавления новых внешних Cargo-крейтов.
- **Почему**: Slint 1.9 не предоставляет встроенных `ContextMenuArea` и атрибута `text-decoration` для `Text`; предложенный подход сохраняет 100% нативность Rust + Slint без WebView, а встроенный установщик бинарников снимает ручную настройку локального STT на Windows при использовании существующего `reqwest` + `archive_unpack`.

## ADR-017: WASAPI Auto-Ducking (`Win32_System_Com`), системный STT ОС, Android BiometricPrompt и Joplin RAW
- **Решение**: добавить фичу `"Win32_System_Com"` к уже используемому `windows-sys = "0.59"` для Core Audio WASAPI-приглушения (`windows_ducking.rs` на выделенном COM MTA-потоке) и диалога выбора папки (`SHBrowseForFolderW` + `CoTaskMemFree`); реализовать системный STT без сторонних C-библиотек (`os_stt.rs` через Windows `System.Speech` и `AndroidOsStt.kt` на API 33+ `EXTRA_AUDIO_SOURCE`); использовать системный `android.hardware.biometrics.BiometricPrompt` (`AndroidBiometricHelper.kt`) напрямую совместимый с `NativeActivity` без добавления AndroidX Fragment/Biometric-зависимостей; вынести импорт/экспорт каталогов Joplin RAW в `joplin_raw.rs`.
- **Почему**: ноль новых внешних Cargo- или Gradle-зависимостей, полная совместимость с `NativeActivity` и `winit` STA-потоком, реальное системное приглушение чужих приложений в Windows 10/11 и полноценный обмен с Joplin RAW/Android SAF.

## ADR-018: Уведомления поверх окон (Win32 GDI), автосохранение Настроек и стабильный старт Android (16 КБ + рендереры Slint)
- **Решение**: реализовать всплывающие уведомления поверх всех окон Windows напрямую на Win32 GDI (`windows_overlay_toast.rs`: `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) без новых крейтов; заменить ручную кнопку «Сохранить» в Настройках на немедленное автосохранение тумблеров и 450мс-дебаунс текстовых полей с гарантированным сбросом при смене вкладки или выходе; для Android APK явно включить фичи Slint `renderer-femtovg` и `renderer-software`, выравнивание сегментов ELF на 16 КБ (`-Wl,-z,max-page-size=16384` + `useLegacyPackaging = false`), `strip = "debuginfo"` вместо полного `strip = true`, отложенный запрос разрешений, защиту `catch_unwind`/`AlreadySet` в `android_main` и запись фатальных сбоев в `voicenote_boot.log` + `AlertDialog`.
- **Почему**: системные уведомления Windows часто подавляются режимом «Не беспокоить» и не позволяют нажимать «Выполнить / +15 мин» без регистрации AUMID; на Android 14–15 отсутствие 16 КБ выравнивания `.so`, агрессивный `strip = true`, конфликт системного диалога разрешений с инициализацией EGL-поверхности и отсутствие резервного software-рендерера приводили к мгновенному закрытию приложения без видимой ошибки.

## ADR-019: `sha2 = "0.10"` для сверки целостности базы, свой редактор `NoteTextArea`, глобальная история `ActionHistory` и единый ИИ-помощник с предпросмотром
- **Решение**: добавить чистый Rust-крейт `sha2 = "0.10"` в `voicenote-core` для детерминированного расчёта отпечатка базы `IntegritySummary` (`#HASH`, нормализация `\r\n` → `\n`) с хранением зашифрованной сводки (`AES-256-GCM`) в `db/vault.meta` при WebDAV-синхронизации; заменить `std-widgets::TextEdit` на собственный компонент `NoteTextArea` (`Flickable + TextInput { single-line: false; wrap: word-wrap; }`) с прямым `set-selection-offsets` и сохранением прокрутки/выделения в `UserData/editor_state.json`; реализовать глобальный 40-шаговый журнал отката/повтора `ActionHistory` (`Ctrl+Alt+Z`) с инкрементом `rev`/`seq` при откате; объединить Gemini-чат (с опциональным чтением текущей заметки) и детерминированный офлайн-парсер списков дат в единой панели `AiAssistantModal` с обязательным предпросмотром и чекбоксами.
- **Почему**: `std-widgets::TextEdit` в Slint 1.9 не экспортирует API чтения/установки выделения и прокрутки, поэтому переход на `Flickable + TextInput` даёт кроссплатформенную память выделения на Windows и Android даже после перезапуска; `sha2` (чистый Rust, без C-зависимостей) гарантирует идентичный хэш на всех архитектурах; обязательный предпросмотр перед пакетным созданием и 40-шаговый `ActionHistory` защищают пользователя от случайного удаления или массовых ошибок.

## ADR-020: Кастомные стилизованные контролы `form_controls.slint`, сегментные группы и паритет с симулятором
- **Решение**: заменить стандартные виджеты `std-widgets` (`LineEdit`, `CheckBox`, `Switch`) на единый набор кастомных Fluent-компонентов в `crates/ui/ui/components/form_controls.slint` (`StyledInput`, `SegmentedBar` + `SegmentedBtn`, `MiniCheckBox`, `ToggleSwitch`) и режим `flat: true` в `FluentButton`; упаковать теги сайдбара в 2–3 колоночные строки `TagRowItem` и сделать раздел «Конфликты» всегда доступным в сайдбаре с информативным пустым состоянием в `ConflictResolutionPane`.
- **Почему**: стандартные виджеты `std-widgets` в Slint 1.9 на Windows выглядят светло-серыми/угловатыми поверх тёмной темы и визуально конфликтуют с дизайном симулятора, а обилие окантованных кнопок создавало эффект «кирпичной сетки»; единый набор кастомных контролов без новых внешних зависимостей обеспечивает визуальную чистоту и одинаковый вид на Windows и Android.

## ADR-021: Изолированная диктовка в буфер обмена (`dictation_history.json`) и фикс `MouseCursor.text` (Slint 1.9)
- **Решение**: выделить отдельную глобальную комбинацию Windows (`dictate_clipboard`, по умолчанию `Ctrl + Alt + D`) с собственным режимом Push-to-Talk (`HK_DICTATE_CLIPBOARD = 4`), при срабатывании которой аудиопоток завершается через `StreamingRecorder::finish_with_blob_option(..., false)` без создания заметки в SQLite и без сохранения `.enc`-файла на диск; результат всегда копируется в системный буфер обмена `CF_UNICODETEXT` (с опциональной автовставкой `Ctrl+V` при `clipboard_dictation_auto_paste = true` и `protect_clipboard = false`), а текст сохраняется в локальный файл `UserData/dictation_history.json` с настраиваемой автоочисткой (`7 / 30 / 90 / 365 / 0 = ∞`) и отдельным экраном `DictationHistoryPane` (кнопка «В заметку» переносит запись в БД с фиксацией в `ActionHistory`); в `form_controls.slint` и `note_text_area.slint` свойство курсора приведено к строгому enum Slint 1.9 `MouseCursor.text`.
- **Почему**: пользователь не хочет засорять основную базу заметок и синхронизацию WebDAV быстрыми одноразовыми диктовками для сторонних программ, но нуждается в надёжном локальном журнале на случай перезаписи буфера обмена и возможности превратить любую диктовку в полноценную заметку; Slint 1.9 требует квалифицированного значения `MouseCursor.text` вместо нетипизированного идентификатора `text`.

## ADR-022: `gemini-3.5-transcribe` для STT и гибридная «Локальная STT + лёгкая LLM» (sidecar `llama-server.exe` + LAN IP)
- **Решение**: разделить выбор моделей Gemini на специализированный `stt_model` (с поддержкой `gemini-3.5-transcribe` без автосброса, проверкой `/v1beta/models/<id>` в `test_connection` и двухшаговой передачей JSON-задач в `summary_model`) и универсальный `summary_model` (`gemini-3.5-flash-lite` по умолчанию); для локальной постобработки STT и офлайн-ИИ реализовать `LocalLlmConfig` без новых Rust/C++-крейтов поверх уже используемого `reqwest` (`/v1/chat/completions`) с двумя бэкендами: (1) управляемый на Windows sidecar `llama-server.exe` (`CREATE_NO_WINDOW`, автопорт, автоустановка из `ggml-org/llama.cpp` GitHub Releases, скачиваемый/пользовательский каталог `.gguf` с проверкой magic-заголовка `"GGUF"`, автовыгрузка по таймауту простоя и остановка при выходе), и (2) внешний OpenAI-совместимый URL/LAN IP (`Ollama` / `LM Studio`) как единственный режим на Android; все 4 сценария и режим работы (`Выкл` / `Офлайн-резерв` / `Всегда (офлайн и онлайн)`) управляются пользователем в UI.
- **Почему**: специализированная `gemini-3.5-transcribe` оптимизирована для речи, но требует универсальной модели для JSON-логики и сводок; запуск `llama-server.exe` как внешнего безконсольного процесса вместо встраивания C++/Vulkan/CUDA-биндингов `llama-cpp-rs` в Cargo гарантирует стабильную кросс-сборку Windows `.exe` и Android `.apk` в CI без раздувания бинарников, а подключение по LAN IP на Android даёт доступ к настольной LLM без перегрева и расхода батареи смартфона.

## ADR-023: Таблицы (20 листов × 5 000 строк), чистый Rust Excel/PDF (`calamine`, `rust_xlsxwriter`, `flate2`), Универсальная ИИ-панель (`✦ ИИ`) и Глобальный поиск (`v0.8.0`)
- **Решение**: реализовать полноценный табличный модуль внутри 5-крейтовой архитектуры без графиков/Pivot/макросов: в `core` — разрежённое хранение `BTreeMap<(u32, u16), TableCell>`, формульный движок с русскими алиасами (`СУММ`, `СРЗНАЧ`, `МИН`, `МАКС`, `СЧЁТ`, `СУММЕСЛИ`, `ЕСЛИ`, `ОКРУГЛ`), межстраничными ссылками и кэшем сложных формул Excel; в `infra` — постраничное хранение листов с `zlib`-сжатием (`flate2`), отдельный FTS5-индекс `table_cells_fts`, постраничную WebDAV-синхронизацию (`tables/<sheet_id>.enc`/`.zlib`), фоновый импорт/экспорт Excel `.xlsx`/`.csv` (`calamine` + `rust_xlsxwriter`), чистый Rust-экспорт многостраничного `.pdf` (`table_pdf.rs`), мультимодальную универсальную ИИ-панель (`ai_panel.rs`) с сохранёнными профилями парсинга (`ai_parsing_profiles`) и исправлением пустых/служебных ответов парсера задач, а также единый глобальный FTS5-поиск (`sqlite_global_search.rs`) и расширение `vault.meta` (`IntegritySummary`) учётом книг, листов и ячеек.
- **Почему**: `calamine`, `rust_xlsxwriter` и `flate2` (с чистым Rust-бэкендом `rust_backend`) не требуют нативных C/C++-библиотек, стабильно кросс-компилируются в Windows MSVC и Android NDK (`cargo-ndk`), а постраничное сжатие + виртуализация в Slint обеспечивают плавную работу на больших книгах (20 листов × 5 000 строк) и минимальный трафик WebDAV.

## Журнал внешних Rust-зависимостей (Шаги 1–26)
- `slint` / `slint-build` (`1.9`) — декларативный нативный UI для Windows и Android.
- `serde` / `serde_json` (`1`) — сериализация моделей Joplin, таблиц, конфигурации `AppConfig` и метаданных синхронизации.
- `chrono` (`0.4`) — работа с метками времени (`user_created_time` / `user_updated_time`) и группировка по дням.
- `thiserror` (`2`) — типизированная обработка ошибок без паник.
- `argon2` (`0.5`), `aes-gcm` (`0.10`), `rand` (`0.8`), `zeroize` (`1`) — реальная криптография `Argon2id` + `AES-256-GCM` и безопасное затирание ключей в памяти.
- `sha2` (`0.10`) — детерминированный криптографический отпечаток целостности базы `SHA-256` (`#HASH`, включая таблицы) для сверки между Windows, WebDAV и Android.
- `hex` (`0.4`) — кодирование 32-символьных Joplin ID, хэшей и ключей восстановления.
- `rusqlite` (`0.32`, `bundled` + опционально `sqlcipher`) — локальная БД SQLite, WAL, FTS5 (`notes_fts` + `table_cells_fts`), миграции и `VACUUM INTO`.
- `flate2` (`1`, `rust_backend`) — чистый Rust-компрессор `zlib` для компактного постраничного хранения листов таблиц в SQLite/SQLCipher и чанках WebDAV.
- `calamine` (`0.26`) — чистый Rust-ридер Excel `.xlsx`/`.xls`/`.ods` с чтением формул, кэшированных значений и листов.
- `rust_xlsxwriter` (`0.79`) — чистый Rust-экспортёр `.xlsx` с сохранением формул, числовых форматов, цветов, рамок, ширин столбцов и закреплённых шапок.
- `reqwest` (`0.12`, `blocking`, `rustls-tls-webpki-roots`, `socks`, `json`) — клиент Gemini API (аудио, мультимодальные чеки/PDF, текст), WebDAV (`MKCOL`/`PROPFIND`/`GET`/`PUT`/`DELETE`) и загрузка офлайн-моделей через HTTP/SOCKS5-прокси.
- `base64` (`0.22`) — кодирование аудиофайлов, изображений/PDF для Gemini API и зашифрованных полей `vault.meta`.
- `tar` (`0.4`) — чистый Rust TAR-движок для экспорта и импорта Joplin `.jex` и моделей Sherpa-ONNX.
- `bzip2-rs` (`0.1`) — чистый Rust-декомпрессор `.tar.bz2` архивов моделей Sherpa-ONNX.
- `zip` (`>=2.2, <2.6`, `default-features = false`, `deflate`) — чистый Rust-распаковщик `.zip` архивов моделей Vosk с проверкой путей `enclosed_name()` (верхняя граница `<2.6` фиксирует совместимость `ZipFile<'a>` с `calamine 0.26`).
- `cpal` (`0.15`, только `target_os = "windows"`) — нативный захват звука с микрофона через Windows WASAPI и перечисление устройств.
- `windows-sys` (`0.59`, только `target_os = "windows"`, включая `Win32_System_Com`) — нативные Win32 API (трей, глобальные хоткеи + Push-to-Talk, Drag & Drop `WM_DROPFILES`, WASAPI Auto-Ducking, DPAPI, автовставка, Single Instance, автозапуск, диалоги файлов/папок, RAM).
- `jni` (`0.21`, только `target_os = "android"`) — безопасный JNI-мост между Kotlin-сервисами Android и `libvoicenote_app.so`.
- `winresource` (`0.1`, build-dependency только `target_os = "windows"`) — вшивание multi-DPI иконки `voicenote.ico` и метаданных в `voicenote.exe` (панель задач, заголовок окна, системный трей).
