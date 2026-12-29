"""Test a frozen LAP-auto binary offline; stage a ZIP-ready folder and hashes.

This is a build-time script. The downloaded executable does not need Python.
"""

from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
TEST_TOKEN = "123456:testdummy_abcdefghijk"
TEST_SECRET = "testdummy_abcdefghijk"
PASSTHROUGH_ENV = {
    "PATH",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "TEMP",
    "TMP",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
}


def run_frozen(
    exe: Path, cwd: Path, *args: str, config: dict[str, str] | None = None
) -> tuple[int, str]:
    env = {key: value for key, value in os.environ.items() if key.upper() in PASSTHROUGH_ENV}
    env["PYTHONUTF8"] = "1"
    if config is not None:
        env.update(config)
    result = subprocess.run(
        [str(exe), *args],
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        encoding="utf-8",
        errors="replace",
        timeout=45,
        check=False,
    )
    output = result.stdout
    if TEST_SECRET in output:
        raise RuntimeError("Frozen executable exposed the synthetic token.")
    if "Traceback (most recent call last)" in output:
        raise RuntimeError("Frozen executable emitted an unexpected traceback.")
    return result.returncode, output


def smoke(exe: Path) -> None:
    # No .env file can leak into the test. Do not actually poll or invoke ADB.
    with tempfile.TemporaryDirectory(prefix="lap-auto-smoke-") as directory:
        cwd = Path(directory)
        code, output = run_frozen(exe, cwd, "--help")
        if code != 0 or "--check-config" not in output:
            raise RuntimeError("Frozen --help failed.")
        print("PASS frozen --help")

        code, output = run_frozen(
            exe,
            cwd,
            "--check-config",
            config={"BOT_TOKEN": TEST_TOKEN, "ALLOWED_USER_IDS": "123"},
        )
        if code != 0 or not output.strip():
            raise RuntimeError("Frozen --check-config failed.")
        print("PASS frozen --check-config")

        code, output = run_frozen(exe, cwd, "--check-config")
        if code == 0 or "BOT_TOKEN" not in output.upper():
            raise RuntimeError("Frozen missing-config check failed.")
        print("PASS frozen missing configuration")


def checksum(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def stage(exe: Path, output: Path) -> None:
    # Refuse to mix stale or arbitrary files into the download.
    output.mkdir(parents=True, exist_ok=False)
    names = [exe.name, ".env.example", "README.md", "docs/RUNTIME.md"]
    shutil.copy2(exe, output / exe.name)
    shutil.copy2(ROOT / ".env.example", output / ".env.example")
    shutil.copy2(ROOT / "README.md", output / "README.md")
    (output / "docs").mkdir()
    shutil.copy2(ROOT / "docs/RUNTIME.md", output / "docs/RUNTIME.md")
    entries = [f"{checksum(output / name)}  {name}\n" for name in sorted(names)]
    (output / "SHA256SUMS").write_text("".join(entries), encoding="utf-8", newline="\n")
    print("Staged executable, example configuration, README, runtime guide and SHA256SUMS.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    if not exe.is_file():
        parser.error("--exe must identify a native executable file.")
    smoke(exe)
    stage(exe, args.output.resolve())


if __name__ == "__main__":
    main()
