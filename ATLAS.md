# ATLAS.md — Актуальная карта файлов проекта VoiceNote

## Корень репозитория (документация и сборка)
- `AGENTS.md` — регламент работы ИИ и правила кодовой базы.
- `SPEC.md` — функциональная спецификация и контракты модулей.
- `ARCHITECTURE.md` — устройство слоёв и потоков данных.
- `ATLAS.md` — актуальная карта файлов (этот файл).
- `DECISIONS.md` — журнал архитектурных решений и обоснований зависимостей.
- `HANDOFF.yaml` — текущий статус этапов и следующий шаг.
- `BUGS.md` — известные ограничения ОС и открытые баги.
- `CHANGELOG.md` — единая история версий (вшивается в бинарник).
- `Cargo.toml` — корневой манифест Cargo Workspace (5 крейтов).
- `.cargo/config.toml` — флаги сборки SQLite (`LIBSQLITE3_FLAGS = "-DSQLITE_ENABLE_FTS5"`) для Windows и Android NDK.
- `.github/workflows/build-windows.yml` — CI-сборка портативного Windows `.exe` (`x86_64`).
- `.github/workflows/build-android.yml` — CI-сборка Android `.apk` (`arm64-v8a`).

## `crates/core` — Чистая бизнес-логика (0% ОС)
- `crates/core/Cargo.toml` — манифест крейта `voicenote-core`.
- `crates/core/src/lib.rs` — публичный API модуля.
- `crates/core/src/models.rs` — модели Joplin (`Notebook`, `Note`, `Resource`, `NoteRevision`, `SttJob`, генератор 32-символьных ID).
- `crates/core/src/config.rs` — структура настроек `AppConfig`, пресеты Gemini/WebDAV/STT, темы и акцент.
- `crates/core/src/events.rs` — шина команд и событий (`AppCommand`, `AppEvent`, `ScopeFilter`, `SortOrder`).
- `crates/core/src/markdown.rs` — форматирование, оглавление (TOC), автопродолжение списков, Undo/Redo, ссылки `:/<id>`, статистика слов.
- `crates/core/src/sync_merge.rs` — детерминированное слияние по `rev`/`seq`, детекция конфликтов и стратегии импорта Joplin.
- `crates/core/src/audio_policy.rs` — фильтры тишины, случайных нажатий (< 0.8 с), кодовой фразы, лимита длительности и метаданные потокового восстановления.

## `crates/infra` — Хранилище, криптография, сеть, STT, обмен
- `crates/infra/Cargo.toml` — манифест крейта `voicenote-infra`.
- `crates/infra/src/lib.rs` — публичный API инфраструктурного слоя.
- `crates/infra/src/atomic_fs.rs` — атомарная запись конфигов, проверка границ путей, защита от даунгрейда версии.
- `crates/infra/src/crypto.rs` — KDF `Argon2id`, шифрование `AES-256-GCM`, генерация Recovery Key.
- `crates/infra/src/vault_manager.rs` — инициализация и разблокировка мастер-пароля (проверка тега AES-256-GCM), обёртывание ключа через Recovery Key (`vault.meta`).
- `crates/infra/src/backup.rs` — создание зашифрованных архивов `.vnbak` (`VACUUM INTO` + `config.json` + `vault.meta`), ротация и проверенное восстановление.
- `crates/infra/src/webdav_client.rs` — HTTP/WebDAV-клиент (Basic Auth, HTTP/SOCKS5-прокси, повторы, `MKCOL`/`PROPFIND`/`GET`/`PUT`/`DELETE`, XML `<href>` парсер).
- `crates/infra/src/webdav_blobs.rs` — загрузка и выгрузка E2EE-блобов аудио и вложений (`audio_blobs/`, `resources/`) по WebDAV.
- `crates/infra/src/webdav_sync.rs` — двусторонняя синхронизация WebDAV с lock/lease (`locks/sync.lease`), E2EE-объектами `<uuid>.enc`, слиянием `rev`/`seq`, синхронизацией настроек `config_rev` и фиксацией конфликтов.
- `crates/infra/src/joplin_format.rs` — 1-в-1 сериализатор и парсер Joplin RAW (`type_: 1/2/4/5/6`, 32-hex ID, HTML-заметки, таймстампы, `extra_meta`).
- `crates/infra/src/joplin_io.rs` — экспорт и импорт TAR-архивов Joplin `.jex` (защита от Zip-Slip/симлинков, вложения `resources/<id>`, 3 стратегии импорта) и опциональный `.md`-экспорт.
- `crates/infra/src/storage.rs` — трейт `NoteStore`, стартовые данные, версия схемы и структуры снимков/бэкапов `.vnbak`.
- `crates/infra/src/sqlite_schema.rs` — DDL миграции v1 (`notes`, `notebooks`, `note_revisions`, `stt_jobs`, `notes_fts`), санитайзер FTS5 и мапперы строк.
- `crates/infra/src/sqlite_store.rs` — персистентное хранилище `SqliteNoteStore` (WAL, FTS5, параметризованные запросы, `VACUUM INTO`, опциональный `sqlcipher`).
- `crates/infra/src/audio_stream.rs` — потоковая запись PCM чанками, восстановление прерванных сессий, WAV-кодирование, импорт внешних аудиофайлов.
- `crates/infra/src/audio_capture.rs` — захват микрофона Windows WASAPI (`cpal`) и приём внешнего PCM-потока (Android/тесты).
- `crates/infra/src/audio_playback.rs` — неблокирующее воспроизведение расшифрованного WAV-аудио в оперативной памяти (`cpal` на Windows с линейным ресемплингом, таймерный fallback на прочих ОС).
- `crates/infra/src/stt.rs` — трейт `SttEngine`, каталог офлайн-моделей (`Sherpa-ONNX`, `Whisper`, `Vosk`, системный) с URL загрузки, валидация Base URL и прокси.
- `crates/infra/src/local_stt.rs` — локальный раннер офлайн-движков STT (`whisper-cli`, `sherpa-onnx-offline`, `vosk-transcriber`) поверх установленных моделей `UserData/models/`.
- `crates/infra/src/gemini_client.rs` — реальный REST-клиент Gemini API (`gemini-3.5-transcribe`, `gemini-4-hydrogen`, тест API, ИИ-сводки, HTTP/SOCKS5-прокси).
- `crates/infra/src/stt_manager.rs` — менеджер офлайн-моделей `UserData/models/` (сканирование, скачивание с прогрессом, удаление) и маршрутизация `QueueOnly`/`LocalEngine`/`Hybrid` с вызовом `local_stt`.

## `crates/platform` — Адаптеры ОС и диагностика
- `crates/platform/Cargo.toml` — манифест крейта `voicenote-platform` (с `windows-sys` для Windows).
- `crates/platform/src/lib.rs` — трейт `PlatformAdapter`, единая очередь системных событий `PlatformEvent`, санитайзер паник и `crash.log`.
- `crates/platform/src/diagnostics.rs` — живой мониторинг RAM/аптайма процесса, проверка прав записи `UserData/`, чтение `crash.log` и генерация безопасного отчёта без секретов.
- `crates/platform/src/windows.rs` — адаптер Windows (`UserData/` рядом с `.exe`, определение темы и акцента ОС).
- `crates/platform/src/windows_sys_ops.rs` — `SingleInstanceGuard` (Named Mutex), чтение темы/акцента Windows из реестра, автозапуск с автопочинкой пути и `WindowsAutoDucker`.
- `crates/platform/src/windows_secrets.rs` — шифрование секретов (`gemini_api_key`, `webdav_password`) через Windows DPAPI (`CryptProtectData`/`CryptUnprotectData`) с затиранием в памяти.
- `crates/platform/src/windows_hotkeys.rs` — настраиваемые глобальные хоткеи (`parse_hotkey_chord`, горячая перерегистрация через `PostThreadMessageW`) с диагностикой конфликтов ОС.
- `crates/platform/src/windows_dialogs.rs` — нативные диалоги открытия/сохранения файлов Win32 (`GetOpenFileNameW`/`GetSaveFileNameW`) и открытие `UserData/` (`ShellExecuteW`/`xdg-open`/`open`).
- `crates/platform/src/windows_tray.rs` — нативная иконка системного трея (`Shell_NotifyIconW`) с контекстным меню.
- `crates/platform/src/windows_paste.rs` — запоминание активного `HWND`, системный буфер обмена `CF_UNICODETEXT` и автовставка `Ctrl+V` (`SendInput`) без потери фокуса.
- `crates/platform/src/android.rs` — адаптер Android, атомарный статус записи для Quick Settings Tile и диспетчер JNI-действий.
- `crates/platform/src/unix_desktop.rs` — адаптер Linux (`XDG_DATA_HOME`) и macOS (`Application Support`).
- `crates/platform/src/fallback.rs` — модульный резервный адаптер для прочих платформ (iOS/тесты).

## `crates/ui` — Нативный интерфейс на Slint
- `crates/ui/Cargo.toml` — манифест крейта `voicenote-ui`.
- `crates/ui/build.rs` — компиляция Slint UI (`slint-build`).
- `crates/ui/src/lib.rs` — экспорт сгенерированных Slint-компонентов и встроенного `CHANGELOG.md`.
- `crates/ui/ui/theme.slint` — токены Windows 11 Fluent (тёмная/светлая тема, настраиваемый акцент, размеры шрифта S/M/L, флаги `PlatformCapabilities`).
- `crates/ui/ui/i18n.slint` — реактивный словарь локализации `I18n` (`ru` / `en`) для всех экранов Slint.
- `crates/ui/ui/types.slint` — общие структуры моделей данных Slint (`NoteCardItem`, `ConflictItem`, `BackupItem`, `ResourceItem`, `InternalLinkItem`, `RevisionItem`, `CmdPaletteItem`, `TocItem`, `OfflineModelItem`).
- `crates/ui/ui/components/widgets.slint` — переиспользуемые Fluent-кнопки, бейджи и селектор акцента.
- `crates/ui/ui/components/sidebar.slint` — чистая 3-зонная боковая панель и дерево блокнотов/тегов.
- `crates/ui/ui/components/conflict_view.slint` — экран сравнения и разрешения конфликтов синхронизации WebDAV (`rev`/`seq`).
- `crates/ui/ui/components/vault_modals.slint` — модальная настройка и смена E2EE мастер-пароля + Recovery Key и экран разблокировки (пароль / Recovery Key / OS Keystore).
- `crates/ui/ui/components/diagnostics_view.slint` — вкладка «Диагностика» (CPU%, RAM, аптайм, счётчик ошибок, статус хоткеев, проверка `UserData/`, `crash.log`, безопасный отчёт) и модальное окно разрешений Android.
- `crates/ui/ui/components/note_card.slint` — карточка заметки с заголовком дня, кнопкой `✨` сводки за день, сниппетом FTS5 и выпадающим меню `⋮` быстрых действий.
- `crates/ui/ui/components/note_preview.slint` — нативный рендерер Markdown-предпросмотра (заголовки, кликабельные чекбоксы, списки, цитаты, разделители и `:/<id>` ссылки).
- `crates/ui/ui/components/editor_bars.slint` — панель блокнота/тегов (`EditorMetaBar`) и интерактивный аудиоплеер со скраббером и перетранскрибацией (`EditorAudioPlayerBar`).
- `crates/ui/ui/components/notes_view.slint` — панель быстрой записи (включая `Walk Mode`), баннер восстановления, экран конфликтов, пакетная панель и лента заметок.
- `crates/ui/ui/components/note_editor.slint` — Markdown/HTML-редактор и предпросмотр, оглавление (TOC), поиск/замена, Undo/Redo, ссылки `:/<id>`, экспорт `.md` и вложения.
- `crates/ui/ui/components/modals.slint` — модальные окна: Палитра команд (`Ctrl+K`), История версий (`Note Revisions`), Управление блокнотом (с выбором родительского), Подтверждение восстановления `.vnbak`, Пакетные действия.
- `crates/ui/ui/components/settings_general.slint` — вкладка «Общие и ОС»: тема, акцент ОС/пресеты, шрифт, язык `RU / EN`, живой захват хоткеев, выбор/тест микрофона, защита буфера обмена и настройки Windows/Android.
- `crates/ui/ui/components/settings_stt.slint` — вкладка «Запись / STT»: Gemini API, пресеты транскрибации, длительность/тишина/сжатие, словарь и офлайн-движки с прогресс-баром.
- `crates/ui/ui/components/settings_sync.slint` — вкладка «WebDAV и E2EE»: настройка сервера/интервала/автосинхронизации, режим разблокировки, смена мастер-пароля и бэкапы `.vnbak`.
- `crates/ui/ui/components/settings_view.slint` — корневой экран 5 вкладок Настроек (Общие/ОС, Запись/STT, WebDAV/E2EE/Бэкапы, Joplin `.jex`/`.md`, Диагностика).
- `crates/ui/ui/components/mobile_chrome.slint` — мобильный заголовок, выдвижное 3-зонное меню со свайпом (`MobileSwipeEdge` + `MobileDrawerOverlay`), нижняя панель из 5 действий и мобильный статус-бар.
- `crates/ui/ui/components/window_overlays.slint` — хост модальных окон, экрана блокировки, `QuickResultOverlay` и тостов с кнопкой «Отменить».
- `crates/ui/ui/app_window.slint` — корневое окно `MainWindow` (`min-width: 640px`, горячие клавиши `Ctrl+K`/`Ctrl+F`/`Esc`, Desktop + Mobile адаптивность, свайп-меню и статус-бар).

## `crates/app` — Координатор и точки входа
- `crates/app/Cargo.toml` — манифест крейта `voicenote-app` (`bin` + `cdylib` с `jni` для Android).
- `crates/app/build.rs` — встраивание `voicenote.ico` и `PerMonitorV2` DPI-манифеста `crates/app/assets/voicenote.manifest` в Windows `.exe` через `winresource`.
- `crates/app/assets/voicenote.manifest` — валидный SxS-манифест Windows (`asm.v1`/`asm.v3`, `PerMonitorV2`).
- `crates/app/src/android_jni.rs` — экспортируемые `#[no_mangle]` JNI-функции (`Java_app_voicenote_NativeBridge_*`) в `libvoicenote_app.so`.
- `crates/app/src/appearance_controller.rs` — применение системной/светлой/тёмной темы и акцента ОС, сохранение/восстановление геометрии окна Windows, обработчики метода автозапуска и расписания бэкапов.
- `crates/app/src/boot_guard.rs` — проверка совместимости `version.meta`, создание автобэкапа `.vnbak` перед обновлением и защита от даунгрейда версии/схемы.
- `crates/app/src/platform_controller.rs` — 60ms/240ms-насос событий ОС (`PlatformEvent`), RMS-уровень микрофона, прогресс воспроизведения, живой CPU%/RAM/ошибки, плановый автобэкап + WebDAV-выгрузка и обработчики «Диагностики».
- `crates/app/src/audio_policy_pump.rs` — политический цикл записи (таймер, автостоп тишины, лимит длительности, кодовая фраза, режим прогулки `Walk Mode`).
- `crates/app/src/state.rs` — состояние приложения поверх `SqliteNoteStore`, `VaultManager`, `AudioPlaybackController`, DPAPI-секретов, счётчика ошибок и живой диагностики.
- `crates/app/src/presenter_lists.rs` — проекция дерева блокнотов (`parent_id`), тегов, ленты заметок со сниппетами FTS5, конфликтов и палитры команд.
- `crates/app/src/presenter_editor.rs` — проекция редактора, метаданных/тегов, блоков нативного предпросмотра, TOC, вложений, ссылок `:/<id>` и плеера.
- `crates/app/src/presenter.rs` — сводная проекция состояния, настроек, прогресса моделей, CPU%/ошибок, темы/акцента и разрешений в Slint UI.
- `crates/app/src/controller.rs` — связывание колбэков навигации, поиска, сортировки и буфера обмена.
- `crates/app/src/editor_controller.rs` — связывание колбэков Markdown-редактора, предпросмотра (`toggle-todo-line`), тегов, переноса блокнота и экспорта `.md`.
- `crates/app/src/modal_controller.rs` — обработчики модальных окон (блокноты, ревизии, палитра команд `Ctrl+K`) и тостов с отменой.
- `crates/app/src/note_actions.rs` — пакетные операции (перенос в папку, массовый тег, объединение, корзина, быстрые действия карточки) и прикрепление файлов `📎`.
- `crates/app/src/audio_controller.rs` — связывание потоковой записи (с сохранением `audio_blob_id`, E2EE, Auto-Ducking, запоминанием `HWND`), воспроизведения в памяти со скраббингом `seek-audio`, перетранскрибации и ИИ-сводок Gemini.
- `crates/app/src/settings_controller.rs` — связывание настроек, языка `RU / EN`, переключения микрофона, горячих клавиш, открытия `UserData/`, загрузки офлайн-моделей и сохранения `config.json` + DPAPI.
- `crates/app/src/joplin_controller.rs` — обработчики импорта/экспорта Joplin `.jex` и плоского Markdown `.md` с нативными диалогами ОС.
- `crates/app/src/vault_controller.rs` — обработчики E2EE-ключа/смены пароля/разблокировки (пароль, Recovery Key, OS Keystore), WebDAV-теста/синхронизации, конфликтов и `.vnbak`.
- `crates/app/src/workers.rs` — фоновые потоки для Gemini API, STT (Gemini + `local_stt`), загрузки офлайн-моделей с прогрессом и автовставки результата в активное окно Windows.
- `crates/app/src/sync_workers.rs` — фоновые потоки для проверки WebDAV, двусторонней E2EE-синхронизации и автовыгрузки `.vnbak` в облако.
- `crates/app/src/lib.rs` — общая функция запуска `run_app` (с восстановлением/сохранением геометрии окна, темой/акцентом ОС, треем, хоткеями, сворачиванием по «X») и точка входа Android (`android_main`).
- `crates/app/src/main.rs` — точка входа Desktop с `SingleInstanceGuard`, CLI Drag & Drop и режимом `--minimized` (без консольного окна в release-сборке Windows).

## `android/` — Gradle + тонкий Kotlin-слой для `.apk`
- `android/settings.gradle.kts`, `android/build.gradle.kts`, `android/gradle.properties` — корневая конфигурация Gradle.
- `android/app/build.gradle.kts` — сборка `.apk` (`arm64-v8a`, `v0.4.0`) с подключением `jniLibs`.
- `android/app/src/main/AndroidManifest.xml` — манифест с `MainActivity`, `voicenote://toggle`, `voicenote://record`, Share-in, `Foreground Service`, `Quick Settings Tile`, `AppWidget`.
- `android/app/src/main/kotlin/app/voicenote/NativeBridge.kt` — JNI-мост из Kotlin-сервисов в Rust `libvoicenote_app.so`.
- `android/app/src/main/kotlin/app/voicenote/AndroidKeystoreVault.kt` — аппаратное AES-256-GCM хранилище секретов поверх `AndroidKeyStore`.
- `android/app/src/main/kotlin/app/voicenote/PermissionOnboardingHelper.kt` — проверка и запрос разрешений (`RECORD_AUDIO`, `POST_NOTIFICATIONS`, `BLUETOOTH_CONNECT`, исключение батареи) и виброотклик (Haptics).
- `android/app/src/main/kotlin/app/voicenote/MainActivity.kt` — тонкий наследник `NativeActivity` (deep links, Share-in аудио/текста с лимитом 50 МБ, датчик приближения, Haptics и синхронизация разрешений).
- `android/app/src/main/kotlin/app/voicenote/RecordingForegroundService.kt` — фоновая служба записи с `WakeLock`, Bluetooth-микрофоном, Haptics и уведомлением «Стоп/Отмена».
- `android/app/src/main/kotlin/app/voicenote/QuickRecordTileService.kt` — плитка шторки Quick Settings с отображением активной записи из Rust.
- `android/app/src/main/kotlin/app/voicenote/VoiceNoteWidgetProvider.kt` — виджет рабочего стола.
- `android/app/src/main/res/xml/voicenote_widget_info.xml`, `android/app/src/main/res/layout/widget_voicenote.xml`, `android/app/src/main/res/values/strings.xml` — ресурсы Android.

## Среда предпросмотра AI Studio (не входит в бинарники Rust/Android)
- `package.json`, `index.html`, `vite.config.ts`, `src/App.tsx`, `public/assets/aistudio/voicenote_rust_slint_ui_simulator_cfd1eaed.html`, `metadata.json` — веб-обвязка среды Google AI Studio Build с встраиванием оригинального интерактивного HTML-симулятора (исключена из сборок Cargo и Gradle).
