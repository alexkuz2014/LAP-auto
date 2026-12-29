"""Offline smoke tests for the actual module entry point."""

import os
from pathlib import Path
import subprocess
import sys
import unittest


PROJECT_ROOT = Path(__file__).resolve().parents[1]
# Preserve only OS essentials, not any real application configuration or tokens.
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
TEST_TOKEN = "123456:testdummy_abcdefghijk"


def run_cli(*args: str, config: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    env = {key: value for key, value in os.environ.items() if key.upper() in PASSTHROUGH_ENV}
    env["PYTHONUTF8"] = "1"
    if config:
        env.update(config)
    return subprocess.run(
        [sys.executable, "-m", "lap_auto", *args],
        cwd=PROJECT_ROOT,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=15,
        check=False,
    )


class CliTests(unittest.TestCase):
    def assert_no_traceback(self, result: subprocess.CompletedProcess[str]) -> None:
        self.assertNotIn("Traceback (most recent call last)", result.stdout + result.stderr)

    def test_help_requires_no_configuration(self) -> None:
        result = run_cli("--help")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--check-config", result.stdout)
        self.assert_no_traceback(result)

    def test_check_config_accepts_synthetic_token_and_allowlist(self) -> None:
        result = run_cli(
            "--check-config",
            config={"BOT_TOKEN": TEST_TOKEN, "ALLOWED_USER_IDS": "123"},
        )
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, 0, output)
        self.assertTrue(output.strip(), "Configuration check should report success.")
        self.assertNotIn(TEST_TOKEN, output)
        self.assertNotIn("testdummy_abcdefghijk", output)
        self.assert_no_traceback(result)

    def test_missing_config_fails_with_readable_error(self) -> None:
        result = run_cli("--check-config")
        output = result.stdout + result.stderr
        self.assertNotEqual(result.returncode, 0, output)
        self.assertTrue(output.strip(), "Expected an explanation for missing configuration.")
        self.assertIn("BOT_TOKEN", output.upper())
        self.assert_no_traceback(result)


if __name__ == "__main__":
    unittest.main()
