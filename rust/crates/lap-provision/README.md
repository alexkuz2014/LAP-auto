# lap-provision — managed SDK bootstrap (Windows x64)

Provisioning is implemented as a blocking Rust worker, not a bundled Android
emulator or system image. `detect` is read-only and reuses an eligible existing
SDK with a uniquely identified Google Play AVD, without starting it. If the managed LAP_Auto registration or data directory already
exists, discovery never switches to an external AVD. Missing managed SDK components
can be repaired while retaining the profile. A partial or conflicting registration
stops setup before downloads or license prompts; restore from a known-good backup,
rather than deleting the AVD or starting another account. `provision`
installs only into `%LOCALAPPDATA%/LAP-auto` when the user explicitly chooses
setup and reviews the applicable terms. The portrait desktop wizard now calls this worker.

- Google official command-line tools build 15859902, pinned archive SHA-256
  `90ae805d20434428bffcb699c290860f19bb5f66a67e6b330067e3de801fb04a` (official
  [Android Studio downloads](https://developer.android.com/studio)).
- Reuse an existing compatible Java 17+ JDK, or install official Amazon Corretto
  17.0.21.1.2 in the app-owned directory. Pinned ZIP SHA-256
  `2c8f079d861a42574718085186dccd0a15376dd6922f6abd395b4be436d780c2`
  ([vendor release](https://github.com/corretto/corretto-17/releases/tag/17.0.21.1.2),
  [Corretto downloads](https://docs.aws.amazon.com/corretto/latest/corretto-17-ug/downloads-list.html)).
- Fixed HTTPS URLs, no arbitrary redirects, archive size bounds, SHA-256 before
  extraction, path/entry validation and staging directories. Downloads can be
  cancelled; verified tools and existing AVDs are reused, not wiped. Retrying
  an incomplete download starts that archive again; no partial-resume promise.
- Windows creates a real visible console without inherited redirected handles and confines its process to an owned kill-on-close job. Additional Android SDK licenses appear in the official tool's console for
  the user to read and choose. No scripted acceptance. The official SDK manager
  obtains emulator and Android 15 Google Play x86_64 image; AVD manager creates
  a dedicated `LAP_Auto` profile. Hardware acceleration is checked before use.
- Nothing changes global PATH or installs a system JDK. Several gigabytes of free
  storage and working internet may be required. BIOS virtualization, Windows
  Hypervisor Platform or a restart can still require the owner. Google sign-in
  and app installation are not automated. The installation cannot guarantee the
  game will run on this emulator; do not bypass platform protections.

Six offline unit tests on Linux exercise pins, Java metadata, synthetic SDK/AVD
read-only discovery, Windows-safe path validation, archive extraction (including rootless Corretto), mixed-root/symlink rejection and cancel.
The earlier Windows core provisioning tests passed in CI; this native console hardening is tested by a new Windows CI run. The actual
vendor download, official installer, acceleration check and Android boot have not
been tested on Windows. The source does not include Google or Corretto binaries.

## Несколько отдельных AVD (ядро, ещё не UI)

`plan_managed_avds` и `provision_managed_avds` принимают 1–5 явно выбранных
уникальных имён. Проверяют всю группу заранее; существующие точные совместимые
регистрации используются без изменения, конфликт блокирует группу. Каждый новый
AVD создаёт официальный AVdManager в отдельном каталоге `name.avd` из общего
образа Google Play API 35. Никакого клонирования userdata, логинов, force/wipe,
автоматического принятия лицензий. Частично завершённые профили не удаляются.

Индивидуальные launch-параметры: 3072–8192 MiB RAM с шагом 256 MiB, 1–4 vCPU.
Оценка планирования для пяти профилей по 3072 MiB: минимум 15 GiB гостевой RAM
плюс запас для процессов и хоста; рекомендуемые диск/память/ядра являются
эвристикой, а не измеренной производительностью или гарантией работы игры.
Добавлены 4 fixture tests проверки ресурсов, метаданных, конфликтов и лицензий;
реальное создание нескольких AVD и запуск не тестировались.
