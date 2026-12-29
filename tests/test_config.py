import os
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch

from lap_auto.config import ConfigError, load_bot_token, load_config


VALID = {"BOT_TOKEN": "123456:testdummy_abcdefghijk", "ALLOWED_USER_IDS": "99, 123"}


class ConfigTests(unittest.TestCase):
    def test_allowed_and_token_repr(self):
        cfg = load_config(VALID)
        self.assertEqual(cfg.allowed_user_ids, {99, 123})
        self.assertNotIn(VALID["BOT_TOKEN"], repr(cfg))
        self.assertEqual(cfg.game_package, "com.phs.global")

    def test_invalid_inputs_without_secrets(self):
        for fields in [
            {"BOT_TOKEN": "wrong_secret"}, {"ALLOWED_USER_IDS": ""},
            {"ALLOWED_USER_IDS": "@name"}, {"ALLOWED_USER_IDS": "-10"},
            {"ADB_CONNECT": "bogus"}, {"ADB_CONNECT": "localhost:99999"},
            {"ADB_SERIAL": "-a"}, {"GAME_PACKAGE": "--bad"},
            {"ADB_TIMEOUT": "nan"}, {"ADB_TIMEOUT": "1000"},
        ]:
            with self.subTest(fields=fields), self.assertRaises(ConfigError) as raised:
                load_config(VALID | fields)
            self.assertNotIn(VALID["BOT_TOKEN"], str(raised.exception))
            self.assertNotIn("wrong_secret", str(raised.exception))

    def test_identity_only_token_does_not_require_allowlist(self):
        self.assertEqual(load_bot_token({"BOT_TOKEN":VALID["BOT_TOKEN"]}), VALID["BOT_TOKEN"])
        with self.assertRaises(ConfigError):
            load_config({"BOT_TOKEN":VALID["BOT_TOKEN"]})

    def test_explicit_env_file_overrides_and_utf8_bom(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "env"
            path.write_text("#comment\nBOT_TOKEN=123456:testdummy_abcdefghijk\nALLOWED_USER_IDS='12,34'\nADB_CONNECT=localhost:5555\n", encoding="utf-8-sig")
            cfg = load_config({"ALLOWED_USER_IDS": "44"}, path)
            self.assertEqual(cfg.allowed_user_ids, {44})
            self.assertEqual(cfg.adb_connect, "localhost:5555")


if __name__ == "__main__":
    unittest.main()
