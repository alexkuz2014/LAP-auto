# Portable Windows OCR (EN + RU)

The Windows release job builds a standalone Tesseract executable from source. It doesn't run or redistribute a Windows installer, depend on the machine's PATH, edit the registry, ask the player to install packages, or upload screenshots. Keep the adjacent `ocr` folder when extracting the LAP-auto ZIP.

**Why not the prebuilt installer?** The official installer is useful upstream, but it contains many optional shared libraries, additional codecs, network clients, and training tools LAP does not need. This release's static, PNG-capable command-line reader has no libcurl, libarchive, training programs, UI renderer, or third-party DLLs. It accepts the local crop supplied by LAP; the two language models are available offline.

## Release recipe

1. On a clean x64 Windows release runner with CMake, MSVC and the Windows SDK, run `rust/scripts/stage-field-ocr.ps1 -Build` before compiling Rust. It checks SHA-256 on all inputs, builds four upstream sources, audits PE imports against the Windows-only allowlist, and checks that both language models load. Only a successful build exports the OCR executable hash for the next job **step**, not another job.
2. Build the release executable in that same job with the compile-time value `LAP_BUNDLED_OCR_SHA256`. The app does not read a user-provided hash or trust a writable manifest at runtime.
3. After preparing the fresh Windows package, run `rust/scripts/stage-field-ocr.ps1 -OutputDirectory <package-directory>`. It will not overwrite an existing OCR folder. Native packaging smoke tests, not compilation of this script alone, determine whether a given archive is ready.
4. Distribute the complete ZIP, including `docs/field-ocr`: notices, authors, exact source URLs and hashes, OS DLL inventory and the hash of the built binary.

| Component | Pinned source |
| --- | --- |
| [Tesseract 5.5.6](https://github.com/tesseract-ocr/tesseract/tree/fd17c671c51d6f752f5497345b8cd789297042a6) | `fd17c671c51d6f752f5497345b8cd789297042a6` |
| [Leptonica 1.87.0](https://github.com/DanBloomberg/leptonica/tree/13275a278eb55b5746e33f95fbf5a2c8f604b3ab) | `13275a278eb55b5746e33f95fbf5a2c8f604b3ab` |
| [libpng 1.6.59](https://github.com/pnggroup/libpng/tree/v1.6.59) | Archive digest pinned in script |
| [zlib 1.4](https://github.com/madler/zlib/tree/99623ef7097352da7993ba614161fd6a311e046e) | `99623ef7097352da7993ba614161fd6a311e046e` |
| [English & Russian models](https://github.com/tesseract-ocr/tessdata_fast/tree/65727574dfcd264acbb0c3e07860e4e9e9b22185) | `65727574dfcd264acbb0c3e07860e4e9e9b22185`, separate SHA-256 per model |

Sources and models are pinned. The MSVC build output can differ between compiler/SDK versions; the per-release executable hash is embedded in the Rust binary, not predicted and not advertised as universally reproducible.

## Trust boundaries

A normal Windows archive contains exactly `ocr/tesseract.exe`, `ocr/tessdata/eng.traineddata` and `ocr/tessdata/rus.traineddata` under that directory. The local resolver verifies file hashes, a bounded file size and directory inventory, disallowing reparse points, unknown DLLs, configs, extras and replaced models. Corruption disables automatic OCR rather than falling back to an arbitrary executable. An actively hostile process with equivalent permissions that can replace the app itself is outside this check's trust boundary; do not keep the app in a directory writable by unrelated users.

Developer builds without the build-time fingerprint, Linux builds and packages without the OCR directory do not silently substitute a binary from PATH. OCR does not authenticate Google, demonstrate live gameplay success, send keystrokes or authorize tapping unfamiliar screens.

Контроль комплектного EXE различает языки: EN обязан прочитать свою локально нарисованную надпись HARVEST, RU — УРОЖАЙ. Затем штатный анализатор должен отнести каждую карточку к неизвестным игровым экранам, не выдавая цель. Цифры, одинаковые для двух языков, сами по себе не считаются прохождением.
