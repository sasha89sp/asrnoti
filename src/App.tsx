/**
 * @license
 * SPDX-License-Identifier: Apache-2.0
 */

const CRATES = [
  {
    name: 'voicenote-core',
    path: 'crates/core',
    summary:
      '0% привязки к ОС: модели Joplin (32-hex ID), Undo/Redo, оглавление, автопродолжение списков, слияние rev/seq и аудио-политики.',
  },
  {
    name: 'voicenote-infra',
    path: 'crates/infra',
    summary:
      'Атомарная запись, защита от даунгрейда схемы, Argon2id + AES-256-GCM + Recovery Key, каталог офлайн-STT, Gemini API и хранилище.',
  },
  {
    name: 'voicenote-platform',
    path: 'crates/platform',
    summary:
      'Изолированные адаптеры Windows (UserData/ portable), Android (системные пути, voicenote://toggle) и задел под Linux/macOS/iOS.',
  },
  {
    name: 'voicenote-ui',
    path: 'crates/ui',
    summary:
      '100% нативный Slint UI (Fluent тёмная/светлая тема, 3-зонная навигация, редактор, 5 вкладок Настроек, вшитый CHANGELOG.md).',
  },
  {
    name: 'voicenote-app',
    path: 'crates/app',
    summary:
      'Координатор состояния, Desktop .exe (без консоли на Windows) и Android cdylib (android_main) с тонкой Kotlin/Gradle-оболочкой.',
  },
];

const DOCS = [
  'AGENTS.md',
  'SPEC.md',
  'ARCHITECTURE.md',
  'ATLAS.md',
  'DECISIONS.md',
  'HANDOFF.yaml',
  'BUGS.md',
  'CHANGELOG.md',
];

export default function App() {
  return (
    <div className="min-h-screen bg-[#111113] text-[#fafafa] antialiased">
      <div className="mx-auto max-w-4xl px-6 py-10">
        <header className="border-b border-[#2b2b31] pb-6">
          <div className="flex items-center gap-3">
            <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-[#2563eb] text-base font-bold text-white">
              V
            </div>
            <div>
              <h1 className="text-xl font-bold tracking-tight">
                VoiceNote — Нативный репозиторий Rust + Slint
              </h1>
              <p className="text-sm text-[#a1a1aa]">
                Все 6 этапов завершены (v0.4.0) · Windows portable (.exe) и Android (.apk arm64-v8a)
              </p>
            </div>
          </div>
          <p className="mt-4 rounded-lg border border-[#2b2b31] bg-[#17171a] px-4 py-3 text-xs leading-relaxed text-[#a1a1aa]">
            Нативное приложение собирается строго без веб-технологий в{' '}
            <span className="font-mono text-[#fafafa]">crates/</span> и{' '}
            <span className="font-mono text-[#fafafa]">android/</span> через GitHub Actions (
            <span className="font-mono text-[#fafafa]">.github/workflows/build-windows.yml</span> и{' '}
            <span className="font-mono text-[#fafafa]">build-android.yml</span>). Эта страница служит
            только картой репозитория в среде предпросмотра.
          </p>
        </header>

        <section className="mt-6">
          <h2 className="text-xs font-bold uppercase tracking-wider text-[#71717a]">
            Модули Cargo Workspace
          </h2>
          <div className="mt-3 grid gap-3 sm:grid-cols-2">
            {CRATES.map((crate) => (
              <div
                key={crate.name}
                className="rounded-lg border border-[#2b2b31] bg-[#1d1d21] p-4"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="font-mono text-sm font-semibold text-[#fafafa]">
                    {crate.name}
                  </span>
                  <span className="font-mono text-xs text-[#71717a]">{crate.path}</span>
                </div>
                <p className="mt-2 text-xs leading-relaxed text-[#a1a1aa]">{crate.summary}</p>
              </div>
            ))}
          </div>
        </section>

        <section className="mt-6 grid gap-3 sm:grid-cols-2">
          <div className="rounded-lg border border-[#2b2b31] bg-[#1d1d21] p-4">
            <h2 className="text-xs font-bold uppercase tracking-wider text-[#71717a]">
              Обязательные документы
            </h2>
            <div className="mt-3 flex flex-wrap gap-2">
              {DOCS.map((doc) => (
                <span
                  key={doc}
                  className="rounded border border-[#2b2b31] bg-[#131316] px-2.5 py-1 font-mono text-xs text-[#fafafa]"
                >
                  {doc}
                </span>
              ))}
            </div>
          </div>

          <div className="rounded-lg border border-[#2b2b31] bg-[#1d1d21] p-4">
            <h2 className="text-xs font-bold uppercase tracking-wider text-[#71717a]">
              Статус проекта (HANDOFF.yaml)
            </h2>
            <p className="mt-2 text-xs leading-relaxed text-[#a1a1aa]">
              Все 6 шагов плана выполнены (v0.4.0): SQLite+FTS5, Markdown-редактор, потоковое аудио,
              Gemini API, офлайн-STT, E2EE, WebDAV, .vnbak, Joplin .jex/RAW, системные интеграции
              Windows Win32 и Android Kotlin+JNI, а также живая «Диагностика». Готово к сборке в
              GitHub Actions.
            </p>
          </div>
        </section>
      </div>
    </div>
  );
}
