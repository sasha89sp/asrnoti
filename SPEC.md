# SPEC.md — Функциональная спецификация и контракты модулей VoiceNote

## 1. Общие требования
- Быстрый запуск, минимальное потребление CPU/RAM, компактный размер бинарника.
- Единый источник состояния; UI-поток никогда не блокируется дисковыми, криптографическими или сетевыми операциями.
- Строгое разделение настроек ОС внутри «Настройки → Общие и ОС»: опции Windows скрыты на Android, опции Android скрыты на Windows.

## 2. Контракт `voicenote-core` (0% привязки к ОС)
- **Модели Joplin-совместимой базы**:
  - `Notebook`: 32-символьный hex ID, `parent_id`, `title`, `is_default_voice`, `user_created_time`, `user_updated_time`, `rev`, `seq`.
  - `Note`: 32-символьный hex ID, `folder_id`, `title`, `body_smart`, `body_verbatim`, `markup_language` (1 = Markdown, 2 = HTML), `is_todo`, `todo_completed`, `todo_due`, `is_starred`, `is_trashed`, `trashed_at`, `is_conflict`, `sync_state` (`Synced | PendingUpload | Conflict`), `stt_state` (`Ready | Queued | Processing | OfflineDraft`), `audio_duration_secs`, `source_note_ids` (для ИИ-сводок), `tags`, `resources`, `user_created_time`, `user_updated_time`, `extra_meta`, `rev`, `seq`.
  - `Resource`: 32-символьный hex ID, `note_id`, `title`, `mime`, `size_bytes`, `is_audio`, `encrypted_blob_name`.
  - `NoteRevision`: `id`, `note_id`, `title`, `body`, `created_at`, `origin`.
- **Бизнес-логика**:
  - Генератор 32-символьных Joplin ID и парсер внутренних ссылок `[Название](:/<id>)`.
  - Фильтрация (`All`, `Starred`, `Todo`, `Conflicts`, `Trash`, папка с вложенностью, тег, поиск), сортировка (`Updated`, `Created`, `Alpha`; избранное сверху), группировка по дням.
  - Undo/Redo стек на заметку, память позиции курсора и прокрутки, автопродолжение списков (`- `, `- [ ] `, `1. `) по `Enter`, извлечение оглавления (TOC) по заголовкам `#..###`, статистика слов/символов.
  - Логика аудио-политик: фильтр случайных нажатий (< 0.8 с), детекция тишины, вырезание кодовой фразы («стоп запись») из конца, лимит длительности (15/30/60 мин), учёт потоковых чанков восстановления.
  - Детерминированное слияние по версиям/счётчикам (`rev`/`seq`) с явным выделением конфликтов.
  - Политики импорта Joplin (`SkipExisting`, `UpdateIfNewer`, `ImportIntoFolder`).
  - Шина событий (`AppEvent` / `AppCommand`) и единая конфигурация `AppConfig`.

## 3. Контракт `voicenote-infra`
- **Хранилище**: SQLite + `SQLCipher` (feature `sqlcipher`) с версионными миграциями, защитой от даунгрейда схемы (`schema_version`), полнотекстовым индексом `FTS5`, безопасным снимком БД (`VACUUM INTO` / Backup API) и атомарным сохранением `config.json`.
- **Криптография**: `Argon2id` (KDF) + `AES-256-GCM` для вложений, аудио (расшифровка в памяти), конфига, WebDAV-объектов (`<uuid>.enc`, `vault.meta`) и архивов бэкапов `.vnbak`; генерация и проверка Recovery Key.
- **Сеть и AI**: клиент Gemini API (REST `generateContent`, по умолчанию `gemini-3.5-transcribe` для аудио и `gemini-4-hydrogen` для ИИ-сводки «Итоги дня» / очистки текста; поддержка `gemini-3.8-flash` и произвольного имени модели, «Свой словарь», HTTP/SOCKS5-прокси, кастомный Base URL, проверка ключа).
- **STT-движки**: единый трейт `SttEngine` + менеджер моделей `UserData/models/` (загрузка с прогрессом, удаление) для `Sherpa-ONNX` (`GigaAM` RU, `Parakeet/Zipformer`), `Whisper` (`whisper.cpp` `large-v3-turbo`), `Vosk`, системного движка ОС и режимов без сети (`QueueOnly`, `LocalOnly`, `Hybrid`).
- **Синхронизация и обмен**: WebDAV-клиент (пресеты Яндекс Диск, Mail.ru, свой URL), lock/lease, 4 автотриггера + ручная синхронизация; импорт/экспорт Joplin `.jex` и `RAW`; экспорт одной заметки `.md`/`.txt`; бэкапы `.vnbak` с ротацией.

## 4. Контракт `voicenote-platform`
- Трейт `PlatformAdapter`: пути данных (`UserData/` рядом с `.exe` на Windows; системные каталоги на Android), секреты (`DPAPI` / `Android Keystore`), тема и акцент ОС, Single Instance, запись `crash.log`, системные возможности (трей, автозапуск, глобальные хоткеи, вставка в активное окно без потери фокуса, Auto-Ducking, выбор микрофона, Drag & Drop на Windows; разрешения, Foreground Service + WakeLock, Bluetooth-микрофон, датчик приближения, Haptics, Widget, Quick Settings Tile, `voicenote://toggle`, `voicenote://record`, Share-in, системный Share на Android).

## 5. Контракт `voicenote-app` и `voicenote-ui`
- `voicenote-app` координирует `core`, `infra`, `platform` и проецирует состояние в Slint-модели `voicenote-ui` без блокировки UI.
- `voicenote-ui` реализует нативный Windows 11 Fluent интерфейс по эталону `voicenote_simulator.html`: 3-зонную навигацию (Desktop режимы Полное/Значки/Скрыто + Mobile выдвижное меню и нижняя панель из 5 кнопок с центральной кнопкой записи), редактор Markdown, 5 вкладок Настроек, модальные окна, контекстные меню, переводы `ru`/`en` и вшитую историю версий из `CHANGELOG.md`.
