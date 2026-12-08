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
- `crates/core/src/models.rs` — модели Joplin (`Notebook`, `Note`, `Resource`, `NoteRevision`, `SttJob`, генератор 32-символьных ID, повторы `daily`/`weekly`/`monthly`/`yearly`).
- `crates/core/src/config.rs` — структура настроек `AppConfig` (дефолтный блокнот задач, уведомления, разделение задач, компактный вид ленты), пресеты Gemini/WebDAV/STT, темы, акцент и ширины панелей.
- `crates/core/src/config_sync.rs` — переносимые настройки `PortableSyncConfig`, привязка `config_rev` + `device_id` и детерминированное слияние при синхронизации.
- `crates/core/src/events.rs` — шина команд и событий (`AppCommand`, `AppEvent`, `ScopeFilter`, `SortOrder`).
- `crates/core/src/markdown.rs` — форматирование (`**`, `*`, `<u>`, `~~`), оглавление (TOC), автопродолжение списков, Undo/Redo, ссылки `:/<id>`, статистика слов.
- `crates/core/src/markdown_preview.rs` — чистый парсер встроенных стилей и блоков Markdown (`PreviewSpan`, `PreviewBlock`) для нативного предпросмотра.
- `crates/core/src/sync_merge.rs` — детерминированное слияние по `rev`/`seq`, детекция конфликтов и стратегии импорта Joplin.
- `crates/core/src/audio_policy.rs` — фильтры тишины, случайных нажатий (< 0.8 с), кодовой фразы, лимита длительности и метаданные потокового восстановления.
- `crates/core/src/integrity.rs` — детерминированный расчёт контрольной сводки базы (`IntegritySummary`: активные заметки/задачи/блокноты/вложения, нормализованные символы `\r\n` → `\n`, отпечаток `SHA-256` `#HASH`).
- `crates/core/src/action_history.rs` — многошаговый журнал отката/повтора действий над базой (`ActionRecord`, `ActionHistory`, до 40 шагов).
- `crates/core/src/editor_state.rs` — персистентная память прокрутки, курсора и выделения текста по заметкам (`PersistedEditorSelection`, `EditorViewMemory`, `find_closest_occurrence`).

## `crates/infra` — Хранилище, криптография, сеть, STT, обмен
- `crates/infra/Cargo.toml` — манифест крейта `voicenote-infra`.
- `crates/infra/src/lib.rs` — публичный API инфраструктурного слоя.
- `crates/infra/src/atomic_fs.rs` — атомарная запись конфигов, проверка границ путей, защита от даунгрейда версии.
- `crates/infra/src/crypto.rs` — KDF `Argon2id`, шифрование `AES-256-GCM`, генерация Recovery Key.
- `crates/infra/src/vault_manager.rs` — инициализация и разблокировка мастер-пароля (проверка тега AES-256-GCM), обёртывание ключа через Recovery Key и хранение контрольной сводки целостности (`integrity_enc_b64` / `integrity_plain` в `vault.meta`).
- `crates/infra/src/backup.rs` — создание зашифрованных архивов `.vnbak` (`VACUUM INTO` + `config.json` + `vault.meta`), ротация и проверенное восстановление.
- `crates/infra/src/webdav_client.rs` — HTTP/WebDAV-клиент (Basic Auth, HTTP/SOCKS5-прокси, повторы, `MKCOL`/`PROPFIND`/`GET`/`PUT`/`DELETE`, XML `<href>` парсер).
- `crates/infra/src/webdav_blobs.rs` — загрузка и выгрузка E2EE-блобов аудио, вложений (`audio_blobs/`, `resources/`) и заголовка `db/vault.meta` по WebDAV.
- `crates/infra/src/webdav_sync.rs` — двусторонняя синхронизация WebDAV с lock/lease (`locks/sync.lease`), E2EE-объектами `<uuid>.enc`, слиянием `rev`/`seq`, синхронизацией настроек `config_rev`, сверкой целостности `IntegritySummary` и фиксацией конфликтов.
- `crates/infra/src/joplin_format.rs` — 1-в-1 сериализатор и парсер Joplin RAW (`type_: 1/2/4/5/6`, 32-hex ID, HTML-заметки, таймстампы, `extra_meta`).
- `crates/infra/src/joplin_io.rs` — экспорт и импорт TAR-архивов Joplin `.jex` (защита от Zip-Slip/симлинков, вложения `resources/<id>`, 3 стратегии импорта) и опциональный `.md`-экспорт.
- `crates/infra/src/joplin_raw.rs` — экспорт и импорт каталогов Joplin RAW (`*.md` + `resources/<id>`) с проверкой границ путей и симлинков.
- `crates/infra/src/storage.rs` — трейт `NoteStore`, стартовые данные, версия схемы и структуры снимков/бэкапов `.vnbak`.
- `crates/infra/src/sqlite_schema.rs` — DDL миграции (`notes`, `notebooks`, `note_revisions`, `stt_jobs`, `notes_fts`, поля To-Do), санитайзер FTS5 и мапперы строк.
- `crates/infra/src/sqlite_notes.rs` — CRUD-операции над заметками/задачами, фильтрация, корзина и полнотекстовый поиск FTS5 для `SqliteNoteStore`.
- `crates/infra/src/sqlite_store.rs` — персистентное хранилище `SqliteNoteStore` (WAL, FTS5, параметризованные запросы, `VACUUM INTO`, опциональный `sqlcipher`).
- `crates/infra/src/audio_stream.rs` — потоковая запись PCM чанками, восстановление прерванных сессий, WAV-кодирование, импорт внешних аудиофайлов.
- `crates/infra/src/audio_capture.rs` — захват микрофона Windows WASAPI (`cpal`) с RMS-расчётом и приём внешнего PCM-потока (Android/тесты).
- `crates/infra/src/audio_playback.rs` — неблокирующее воспроизведение расшифрованного WAV-аудио в оперативной памяти (`cpal` на Windows с линейным ресемплингом, таймерный fallback на прочих ОС).
- `crates/infra/src/archive_unpack.rs` — распаковка `.tar.bz2`, `.zip` и `.tar` архивов моделей и бинарников офлайн-STT с защитой от Zip-Slip.
- `crates/infra/src/stt.rs` — трейт `SttEngine`, каталог офлайн-моделей (`Sherpa-ONNX`, `Whisper`, `Vosk`, системный) с URL загрузки, флагами готовности раннера, валидацией Base URL и прокси.
- `crates/infra/src/local_stt.rs` — локальный раннер офлайн-движков STT (`whisper-cli`, `sherpa-onnx-offline` с `--nemo-ctc-model`/Transducer, `vosk-transcriber` `.exe`/`.cmd`) с фоллбэком на системный STT ОС.
- `crates/infra/src/local_stt_install.rs` — автоматическая загрузка и распаковка исполняемых бинарников `whisper-cli` / `sherpa-onnx-offline` и делегирование установки Vosk Python-обёртки в `UserData/models/bin/`.
- `crates/infra/src/os_stt.rs` — нативный мост системного STT ОС (Windows SAPI `System.Speech` + Android JNI-хук) и 1-клик установщик `vosk-transcriber.cmd`/`.py`.
- `crates/infra/src/task_extractor.rs` — эвристическое выделение отдельных To-Do задач и заметок из голосовой расшифровки.
- `crates/infra/src/batch_tasks.rs` — детерминированный офлайн-парсер списков дат и описаний в черновики задач (`DraftTaskItem`), гибкий разбор дат и форматирование с годом.
- `crates/infra/src/ai_assistant.rs` — диалоговый ИИ-помощник поверх Gemini API (`run_ai_assistant_turn`) для разбора списков/заметки в структурированные черновики задач с предпросмотром.
- `crates/infra/src/gemini_client.rs` — реальный REST-клиент Gemini API (`gemini-3.5-flash-lite`, тест API, ИИ-сводки, текстовый промпт ИИ-помощника, HTTP/SOCKS5-прокси).
- `crates/infra/src/stt_manager.rs` — менеджер офлайн-моделей `UserData/models/` (сканирование, авто-распаковка при загрузке, удаление) и маршрутизация `QueueOnly`/`LocalEngine`/`Hybrid` с подробной диагностикой ошибок.

## `crates/platform` — Адаптеры ОС и диагностика
- `crates/platform/Cargo.toml` — манифест крейта `voicenote-platform` (с `windows-sys` для Windows).
- `crates/platform/src/lib.rs` — трейт `PlatformAdapter`, единая очередь системных событий `PlatformEvent`, санитайзер паник и `crash.log`.
- `crates/platform/src/diagnostics.rs` — живой мониторинг RAM/аптайма процесса, проверка прав записи `UserData/`, чтение `crash.log` и генерация безопасного отчёта без секретов.
- `crates/platform/src/windows.rs` — адаптер Windows (`UserData/` рядом с `.exe`, определение темы и акцента ОС).
- `crates/platform/src/windows_sys_ops.rs` — `SingleInstanceGuard` (Named Mutex), чтение темы/акцента Windows из реестра, автозапуск с автопочинкой пути и границы виртуального экрана.
- `crates/platform/src/windows_drop.rs` — Win32 Drag & Drop (`WM_DROPFILES`) на главном окне VoiceNote (аудио → диктовка, `.jex` → импорт, прочие файлы → вложения).
- `crates/platform/src/windows_ducking.rs` — системное WASAPI Core Audio автоприглушение сторонних приложений (`IAudioSessionManager2` / `ISimpleAudioVolume`) на выделенном COM MTA-потоке.
- `crates/platform/src/windows_secrets.rs` — шифрование секретов (`gemini_api_key`, `webdav_password`) через Windows DPAPI (`CryptProtectData`/`CryptUnprotectData`) с затиранием в памяти.
- `crates/platform/src/windows_hotkeys.rs` — настраиваемые глобальные хоткеи и настоящий Push-to-Talk (`GetAsyncKeyState`, горячая перерегистрация через `PostThreadMessageW`) с диагностикой конфликтов ОС.
- `crates/platform/src/windows_dialogs.rs` — нативные диалоги открытия/сохранения файлов (`GetOpenFileNameW`/`GetSaveFileNameW`), выбора папок (`SHBrowseForFolderW`) и открытия файлов/папок в оболочке ОС.
- `crates/platform/src/windows_notifications.rs` — маршрутизация уведомлений Windows (поверх окон / системный трей / оба) с настройками звука, длительности и липкости.
- `crates/platform/src/windows_overlay_toast.rs` — нативные Win32-уведомления поверх всех окон (`HWND_TOPMOST` + `WS_EX_NOACTIVATE`, GDI) с интерактивными кнопками «Выполнить / +15 мин / Открыть / ×».
- `crates/platform/src/windows_tray.rs` — нативная иконка системного трея (`Shell_NotifyIconW`) с контекстным меню и уведомлениями.
- `crates/platform/src/windows_paste.rs` — запоминание активного `HWND`, системный буфер обмена `CF_UNICODETEXT`, автовставка `Ctrl+V` и `send_shift_left_keys` (`SendInput`) для сохранения выделения после форматирования.
- `crates/platform/src/android.rs` — адаптер Android, атомарный статус записи для Quick Settings Tile и диспетчер JNI-действий.
- `crates/platform/src/unix_desktop.rs` — адаптер Linux (`XDG_DATA_HOME`) и macOS (`Application Support`).
- `crates/platform/src/fallback.rs` — модульный резервный адаптер для прочих платформ (iOS/тесты).

## `crates/ui` — Нативный интерфейс на Slint
- `crates/ui/Cargo.toml` — манифест крейта `voicenote-ui`.
- `crates/ui/build.rs` — компиляция Slint UI (`slint-build`).
- `crates/ui/src/lib.rs` — экспорт сгенерированных Slint-компонентов и встроенного `CHANGELOG.md`.
- `crates/ui/ui/theme.slint` — токены Windows 11 Fluent (тёмная/светлая тема, настраиваемый акцент, размеры шрифта S/M/L, флаги `PlatformCapabilities`).
- `crates/ui/ui/i18n.slint` — реактивный словарь локализации `I18n` (`ru` / `en`) для всех экранов Slint.
- `crates/ui/ui/types.slint` — общие структуры моделей данных Slint (`NoteCardItem`, `PreviewBlockItem`, `PreviewSpanItem`, `TagItem`, `TagRowItem`, `ConflictItem`, `BackupItem`, `ResourceItem`, `InternalLinkItem`, `RevisionItem`, `CmdPaletteItem`, `TocItem`, `OfflineModelItem`, `ActionHistoryItem`, `AiChatItem`, `DraftTaskUiItem`).
- `crates/ui/ui/components/widgets.slint` — переиспользуемые Fluent-кнопки (`flat: true` для второстепенных/иконочных кнопок), бейджи, селектор акцента, адаптивный `DesktopStatusBar` (с индикатором целостности `✓/⚠ #HASH`) и перетаскиваемый `PanelSplitter`.
- `crates/ui/ui/components/form_controls.slint` — кастомные стилизованные контролы вместо `std-widgets` (`StyledInput`, `SegmentedBar`/`SegmentedBtn`, `MiniCheckBox`, `ToggleSwitch`).
- `crates/ui/ui/components/tooltip_overlay.slint` — глобальное состояние `TooltipState` и верхний слой всплывающей подсказки `TooltipOverlay`.
- `crates/ui/ui/components/context_menu_overlay.slint` — глобальное состояние `ContextMenuState` и ПКМ-меню `ContextMenuOverlay`.
- `crates/ui/ui/components/sidebar.slint` — чистая 3-зонная боковая панель с режимами `Полная / Только значки / Скрыта`, всегда видимым разделом «Конфликты» (`0` / `N`), компактной сеткой тегов (`TagRowItem`) и деревом блокнотов.
- `crates/ui/ui/components/conflict_view.slint` — экран сравнения и разрешения конфликтов синхронизации WebDAV (`rev`/`seq`) с пустым состоянием и кнопками синхронизации / возврата ко всем заметкам.
- `crates/ui/ui/components/vault_modals.slint` — модальная настройка и смена E2EE мастер-пароля + Recovery Key и экран разблокировки (пароль / Recovery Key / OS Keystore).
- `crates/ui/ui/components/diagnostics_view.slint` — вкладка «Диагностика» (CPU%, RAM, аптайм, счётчик ошибок, статус хоткеев, проверка `UserData/`, `crash.log`, безопасный отчёт) и модальное окно разрешений Android.
- `crates/ui/ui/components/note_card.slint` — адаптивная и компактная карточка заметки с заголовком дня, кнопкой `✨` сводки за день, сниппетом FTS5 и ПКМ/меню `⋮`.
- `crates/ui/ui/components/note_preview.slint` — многосегментный нативный рендерер предпросмотра (`PreviewSpanItem`, клик для редактирования, кликабельные чекбоксы и ссылки `:/<id>`).
- `crates/ui/ui/components/note_text_area.slint` — собственный многострочный редактор (`Flickable + TextInput`) с точным чтением/восстановлением позиции прокрутки, курсора и выделения (`set-selection-offsets`).
- `crates/ui/ui/components/editor_bars.slint` — адаптивная мета-панель блокнота/тегов (`EditorMetaBar`) и компактный аудиоплеер со скраббером (`EditorAudioPlayerBar`).
- `crates/ui/ui/components/editor_toolbar.slint` — панель форматирования (`B`/`I`/`U`/`S`, заголовки, списки, цитаты) и действий буфера обмена.
- `crates/ui/ui/components/todo_meta_bar.slint` — панель управления To-Do задачей (статус, пресеты «Сегодня / Завтра / +1 нед. / +1 мес.», произвольная дата/время `ДД.ММ.ГГГГ` + `ЧЧ:ММ`, повтор включая `Ежегодно` и приоритет).
- `crates/ui/ui/components/quick_capture_bar.slint` — верхняя панель быстрой голосовой записи, `Walk Mode`, создания заметок/задач, кнопки «ИИ-задачи» и глобального отката `↶`/`↷`/Истории.
- `crates/ui/ui/components/notes_view.slint` — адаптивная центральная/правая рабочая область (глобальный/компактный режимы, разделитель и лента заметок).
- `crates/ui/ui/components/note_editor.slint` — адаптивный Markdown/HTML-редактор поверх `NoteTextArea` и предпросмотр, оглавление (TOC), поиск/замена, кнопка «Готово», Undo/Redo, ссылки `:/<id>`, экспорт `.md` и вложения.
- `crates/ui/ui/components/ai_assistant_modal.slint` — единое модальное окно «ИИ-помощник и пакетные задачи» (вкладки «Чат с ИИ» и «Быстрый список (офлайн)» + обязательный предпросмотр с чекбоксами).
- `crates/ui/ui/components/action_history_modal.slint` — модальное окно глобальной истории действий над базой (Undo/Redo + откат до выбранного шага в 1 клик).
- `crates/ui/ui/components/modals.slint` — модальные окна: Палитра команд (`Ctrl+K` с глобальным поиском), История версий, Управление блокнотом («Для задач» / родительская папка), Восстановление `.vnbak`, Пакетные действия.
- `crates/ui/ui/components/settings_notifications.slint` — карточка детальных настроек уведомлений (режим «Поверх окон / ОС / Оба», события задач/расшифровки/ошибок, звук, длительность, липкие задачи и кнопка «Тест»).
- `crates/ui/ui/components/settings_general.slint` — вкладка «Общие и ОС»: тема, акцент ОС, шрифт, язык `RU / EN`, понятные карточки хоткеев + Push-to-Talk, тест микрофона (`%`), буфер обмена, объединение заметок в Корзину и встроенная `SettingsNotificationsCard`.
- `crates/ui/ui/components/settings_stt.slint` — вкладка «Запись / STT»: Gemini API, пресеты, триггер задач в «Умном» режиме, длительность/тишина, словарь, офлайн-модели и автоскачивание бинарника `.exe`.
- `crates/ui/ui/components/settings_sync.slint` — вкладка «WebDAV и E2EE»: настройка сервера/интервала/автосинхронизации, карточка сверки целостности «Локально ↔ Облако», режим разблокировки, смена мастер-пароля и бэкапы `.vnbak`.
- `crates/ui/ui/components/settings_view.slint` — корневой экран 5 вкладок Настроек с автосохранением (`✓ Автосохранение`, без кнопки «Сохранить»).
- `crates/ui/ui/components/mobile_chrome.slint` — мобильный заголовок, выдвижное 3-зонное меню со свайпом (`MobileSwipeEdge` + `MobileDrawerOverlay`), нижняя панель из 5 действий и мобильный статус-бар.
- `crates/ui/ui/components/window_overlays.slint` — хост модальных окон (включая `AiAssistantModal` и `ActionHistoryModal`), блокировки, `QuickResultOverlay`, `ContextMenuOverlay`, `TooltipOverlay` и тостов с отменой.
- `crates/ui/ui/app_window.slint` — корневое окно `MainWindow` (`min-width: 640px`, авто-свёртывание меню `< 980px`, нисходящие ширины панелей, `Ctrl+K`/`Ctrl+F`/`Ctrl+Alt+Z`/`Ctrl+Shift+A`/`Esc`, Desktop + Mobile).

## `crates/app` — Координатор и точки входа
- `crates/app/Cargo.toml` — манифест крейта `voicenote-app` (`bin` + `cdylib` с `jni` для Android).
- `crates/app/build.rs` — встраивание `voicenote.ico` и `PerMonitorV2` DPI-манифеста `crates/app/assets/voicenote.manifest` в Windows `.exe` через `winresource`.
- `crates/app/assets/voicenote.manifest` — валидный SxS-манифест Windows (`asm.v1`/`asm.v3`, `PerMonitorV2`).
- `crates/app/src/android_jni.rs` — экспортируемые `#[no_mangle]` JNI-функции (`Java_app_voicenote_NativeBridge_*`) в `libvoicenote_app.so`.
- `crates/app/src/appearance_controller.rs` — применение темы и акцента ОС, сохранение геометрии окна, ширины/режима панелей (`save-panel-layout`, `set-sidebar-mode`), метода автозапуска и расписания бэкапов.
- `crates/app/src/boot_guard.rs` — проверка совместимости `version.meta`, создание автобэкапа `.vnbak` перед обновлением и защита от даунгрейда версии/схемы.
- `crates/app/src/platform_controller.rs` — 60ms/240ms-насос событий ОС (`PlatformEvent`), RMS-уровень микрофона, прогресс воспроизведения, живой CPU%/RAM/ошибки, плановый автобэкап + WebDAV-выгрузка и обработчики «Диагностики».
- `crates/app/src/audio_policy_pump.rs` — политический цикл записи (таймер, автостоп тишины, лимит длительности, кодовая фраза, режим прогулки `Walk Mode`).
- `crates/app/src/state.rs` — состояние приложения поверх `SqliteNoteStore`, `VaultManager`, `AudioPlaybackController`, `ActionHistory`, `EditorViewMemory` (`editor_state.json`), локальной/облачной сводки целостности, DPAPI-секретов, счётчика ошибок и живой диагностики.
- `crates/app/src/presenter_lists.rs` — проекция дерева блокнотов (`parent_id`), тегов, ленты заметок со сниппетами FTS5, конфликтов и палитры команд.
- `crates/app/src/presenter_editor.rs` — проекция редактора, метаданных/тегов, блоков нативного предпросмотра, TOC, вложений, ссылок `:/<id>` и плеера.
- `crates/app/src/presenter_extra.rs` — проекция сводки целостности базы (`✓/⚠ #HASH` и сравнение с WebDAV), истории действий `ActionHistory` и состояния панели «ИИ-помощник и пакетные задачи».
- `crates/app/src/presenter.rs` — сводная проекция состояния, настроек, готовности/прогресса офлайн-моделей, ширины панелей, CPU%/ошибок, темы/акцента и разрешений в Slint UI.
- `crates/app/src/controller.rs` — связывание колбэков навигации, переключения заметок с сохранением/восстановлением выделения и прокрутки, поиска, сортировки и буфера обмена.
- `crates/app/src/action_history_controller.rs` — обработчики глобального отката/повтора (`Undo`/`Redo`), 1-клик отката до выбранного шага и применения снимков `ActionRecord` с инкрементом `rev`/`seq`.
- `crates/app/src/ai_assistant_controller.rs` — обработчики панели «ИИ-помощник и пакетные задачи» (фоновый запрос Gemini API, офлайн-разбор списков, переключение чекбоксов и пакетное создание задач с записью в `ActionHistory`).
- `crates/app/src/editor_controller.rs` — связывание колбэков Markdown-редактора (с сохранением выделения через `apply-editor-selection`), предпросмотра (`toggle-todo-line`), тегов, переноса блокнота и экспорта `.md`.
- `crates/app/src/modal_controller.rs` — обработчики модальных окон (блокноты, ревизии, палитра команд `Ctrl+K`) и тостов с отменой.
- `crates/app/src/note_actions.rs` — пакетные операции (перенос, тег, объединение, 1-клик восстановление из корзины, быстрые действия карточки) с фиксацией в `ActionHistory` и прикрепление файлов `📎`.
- `crates/app/src/note_ai_actions.rs` — перетранскрибация аудиозаметок и генерация ИИ-сводок Gemini («Итоги дня», пакетная сводка).
- `crates/app/src/todo_controller.rs` — обработчики To-Do задач (выполнение с автопролонгацией повторов включая `yearly`, пресеты срока, произвольная дата/время, повтор, приоритет, разделение задач из речи).
- `crates/app/src/todo_scheduler.rs` — планировщик напоминаний To-Do и отправка локальных уведомлений Windows / Android.
- `crates/app/src/audio_controller.rs` — связывание потоковой записи (с извлечением задач из речи, `audio_blob_id`, E2EE, Auto-Ducking, запоминанием `HWND`) и воспроизведения со скраббингом `seek-audio`.
- `crates/app/src/settings_controller.rs` — связывание настроек, языка `RU / EN`, микрофона, горячих клавиш, уведомлений, загрузки моделей и авто-установки бинарников офлайн-STT.
- `crates/app/src/joplin_controller.rs` — обработчики импорта/экспорта Joplin `.jex` и плоского Markdown `.md` с нативными диалогами ОС.
- `crates/app/src/vault_controller.rs` — обработчики E2EE-ключа/смены пароля/разблокировки (пароль, Recovery Key, OS Keystore), WebDAV-теста/синхронизации, сверки целостности, конфликтов и `.vnbak`.
- `crates/app/src/stt_queue_worker.rs` — фоновый авто-повтор распознавания заметок в статусах `Queued` / `OfflineDraft` с интервалом и кулдауном.
- `crates/app/src/workers.rs` — фоновые потоки для Gemini API, STT (Gemini + `local_stt`), загрузки офлайн-моделей с прогрессом и автовставки результата в активное окно Windows.
- `crates/app/src/sync_workers.rs` — фоновые потоки для проверки WebDAV, двусторонней E2EE-синхронизации, сверки целостности с облаком и автовыгрузки `.vnbak` в облако.
- `crates/app/src/lib.rs` — общая функция запуска `run_app` (с восстановлением/сохранением геометрии окна и `editor_state.json`, темой/акцентом ОС, треем, хоткеями, сворачиванием по «X») и точка входа Android (`android_main`).
- `crates/app/src/main.rs` — точка входа Desktop с `SingleInstanceGuard`, CLI Drag & Drop и режимом `--minimized` (без консольного окна в release-сборке Windows).

## `android/` — Gradle + тонкий Kotlin-слой для `.apk`
- `android/settings.gradle.kts`, `android/build.gradle.kts`, `android/gradle.properties` — корневая конфигурация Gradle.
- `android/app/build.gradle.kts` — сборка `.apk` (`arm64-v8a`, `v0.7.0`) с подключением `jniLibs`.
- `android/app/src/main/AndroidManifest.xml` — манифест с `MainActivity`, `voicenote://toggle`, `voicenote://record`, Share-in, `Foreground Service`, `Quick Settings Tile`, `AppWidget`, `TaskReminderReceiver` и `BootCompletedReceiver`.
- `android/app/src/main/kotlin/app/voicenote/NativeBridge.kt` — JNI-мост из Kotlin-сервисов в Rust `libvoicenote_app.so`, журнал старта `voicenote_boot.log` и диалог критических ошибок `reportStartupError`.
- `android/app/src/main/kotlin/app/voicenote/AndroidKeystoreVault.kt` — аппаратное AES-256-GCM хранилище секретов поверх `AndroidKeyStore`.
- `android/app/src/main/kotlin/app/voicenote/AndroidBiometricHelper.kt` — нативная биометрическая разблокировка (`BiometricPrompt`, API 28+, совместима напрямую с `NativeActivity`).
- `android/app/src/main/kotlin/app/voicenote/AndroidOsStt.kt` — офлайн-распознавание аудиофайлов через встроенный `SpeechRecognizer` (Android 13+ API 33 `EXTRA_AUDIO_SOURCE` PCM-pipe).
- `android/app/src/main/kotlin/app/voicenote/PermissionOnboardingHelper.kt` — проверка и запрос разрешений (`RECORD_AUDIO`, `POST_NOTIFICATIONS`, `BLUETOOTH_CONNECT`, исключение батареи) и виброотклик (Haptics).
- `android/app/src/main/kotlin/app/voicenote/MainActivity.kt` — тонкий наследник `NativeActivity` (перехват необработанных исключений в `voicenote_boot.log`, отложенный запрос разрешений, deep links, Share-in/Share-out, SAF-пикеры, `PROXIMITY_SCREEN_OFF_WAKE_LOCK`, тёмная тема и акцент Material You, Haptics).
- `android/app/src/main/kotlin/app/voicenote/RecordingForegroundService.kt` — фоновая служба записи с `WakeLock`, Bluetooth-микрофоном, Haptics и уведомлением «Стоп/Отмена».
- `android/app/src/main/kotlin/app/voicenote/QuickRecordTileService.kt` — плитка шторки Quick Settings с отображением активной записи из Rust.
- `android/app/src/main/kotlin/app/voicenote/VoiceNoteWidgetProvider.kt` — виджет рабочего стола.
- `android/app/src/main/kotlin/app/voicenote/TaskReminderScheduler.kt` — планировщик будильников `AlarmManager` для напоминаний To-Do.
- `android/app/src/main/kotlin/app/voicenote/TaskReminderReceiver.kt` — приёмник будильников и показ уведомлений задач с переходом в заметку.
- `android/app/src/main/kotlin/app/voicenote/BootCompletedReceiver.kt` — восстановление напоминаний задач после перезагрузки устройства.
- `android/app/src/main/res/mipmap-anydpi-v26/ic_launcher.xml`, `ic_launcher_round.xml`, `android/app/src/main/res/values/colors.xml`, `android/app/src/main/res/xml/voicenote_widget_info.xml`, `android/app/src/main/res/layout/widget_voicenote.xml`, `android/app/src/main/res/values/strings.xml` — векторные иконки лаунчера и ресурсы Android.

## Среда предпросмотра AI Studio (не входит в бинарники Rust/Android)
- `package.json`, `index.html`, `vite.config.ts`, `src/App.tsx`, `public/assets/aistudio/voicenote_rust_slint_ui_simulator_cfd1eaed.html`, `metadata.json` — веб-обвязка среды Google AI Studio Build с встраиванием оригинального интерактивного HTML-симулятора (исключена из сборок Cargo и Gradle).
