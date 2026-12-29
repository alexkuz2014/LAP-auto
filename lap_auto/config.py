"""Read and validate configuration without logging secret values."""
from __future__ import annotations

from dataclasses import dataclass, field
import math
import ipaddress
import os
from pathlib import Path
import re
from typing import Mapping


class ConfigError(ValueError):
    """An invalid or missing configuration field; message is secret-free."""


@dataclass(frozen=True)
class Config:
    bot_token: str = field(repr=False)
    allowed_user_ids: frozenset[int]
    adb_path: str = "adb"
    adb_connect: str | None = None
    adb_serial: str | None = None
    game_package: str = "com.phs.global"
    adb_timeout: float = 15.0


_FIELDS = {
    "BOT_TOKEN", "ALLOWED_USER_IDS", "ADB_PATH", "ADB_CONNECT", "ADB_SERIAL",
    "GAME_PACKAGE", "ADB_TIMEOUT",
}
_TOKEN = re.compile(r"[0-9]{1,20}:[A-Za-z0-9_-]{10,256}\Z")
_PACKAGE = re.compile(r"[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+\Z")
_SERIAL = re.compile(r"[A-Za-z0-9\[][A-Za-z0-9_.:\-\[\]]{0,255}\Z")
_TARGET = re.compile(r"(?:[A-Za-z0-9][A-Za-z0-9.-]*|\[[0-9a-fA-F:]+\]):([0-9]{1,5})\Z")


def _read_env_file(path: Path) -> dict[str, str]:
    try:
        lines = path.read_text(encoding="utf-8-sig").splitlines()
    except (OSError, UnicodeError) as exc:
        raise ConfigError("Невозможно прочитать файл конфигурации.") from exc
    values: dict[str, str] = {}
    for number, line in enumerate(lines, start=1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        key, sep, value = line.partition("=")
        key = key.strip()
        if not sep or key not in _FIELDS:
            raise ConfigError(f"Неизвестная или неверная строка .env: {number}.")
        value = value.strip()
        if value[:1] in ("'", '"'):
            if len(value) < 2 or value[-1] != value[0]:
                raise ConfigError(f"Незакрытая кавычка в .env: строка {number}.")
            value = value[1:-1]
        if key in values:
            raise ConfigError(f"Дублирующееся поле в .env: строка {number}.")
        values[key] = value
    return values


def _load_values(environ: Mapping[str, str] | None, env_file: Path | None) -> dict[str, str]:
    env = os.environ if environ is None else environ
    values: dict[str, str] = {}
    if env_file is not None:
        values.update(_read_env_file(env_file))
    elif Path(".env").exists():
        values.update(_read_env_file(Path(".env")))
    values.update({k: env[k] for k in _FIELDS if k in env})
    return values


def _validated_token(values: Mapping[str, str]) -> str:
    token = values.get("BOT_TOKEN", "").strip()
    if len(token) > 256 or not _TOKEN.fullmatch(token):
        raise ConfigError("BOT_TOKEN: необходим токен отдельного Telegram-бота.")
    return token


def load_bot_token(environ: Mapping[str, str] | None = None, env_file: Path | None = None) -> str:
    """Identity setup reads just the token; never turns on device commands."""
    return _validated_token(_load_values(environ, env_file))


def load_config(environ: Mapping[str, str] | None = None, env_file: Path | None = None) -> Config:
    values = _load_values(environ, env_file)
    token = _validated_token(values)
    ids = values.get("ALLOWED_USER_IDS", "").split(",")
    if not ids or not all(re.fullmatch(r"[1-9][0-9]{0,15}", i.strip()) for i in ids):
        raise ConfigError("ALLOWED_USER_IDS: укажите числовые Telegram user ID через запятую.")
    allowed = frozenset(int(i.strip()) for i in ids)
    if any(n > 2**52 - 1 for n in allowed):
        raise ConfigError("ALLOWED_USER_IDS: идентификатор вне допустимого диапазона.")

    adb = values.get("ADB_PATH", "adb").strip()
    if not adb or "\0" in adb or "\n" in adb or "\r" in adb:
        raise ConfigError("ADB_PATH: некорректный путь к adb.")
    target = values.get("ADB_CONNECT", "").strip() or None
    if target:
        match = _TARGET.fullmatch(target)
        if len(target) > 255 or not match or not 1 <= int(match.group(1)) <= 65535:
            raise ConfigError("ADB_CONNECT: ожидается адрес хоста и порт, например localhost:5555.")
        if target.startswith("["):
            try:
                ipaddress.IPv6Address(target[1:target.index("]")])
            except ValueError:
                raise ConfigError("ADB_CONNECT: некорректный адрес IPv6.") from None
    serial = values.get("ADB_SERIAL", "").strip() or None
    if serial and not _SERIAL.fullmatch(serial):
        raise ConfigError("ADB_SERIAL: некорректный идентификатор устройства.")
    package = values.get("GAME_PACKAGE", "com.phs.global").strip()
    if len(package) > 200 or not _PACKAGE.fullmatch(package):
        raise ConfigError("GAME_PACKAGE: некорректный Android package name.")
    try:
        timeout = float(values.get("ADB_TIMEOUT", "15"))
    except ValueError as exc:
        raise ConfigError("ADB_TIMEOUT: ожидается число секунд от 1 до 120.") from exc
    if not math.isfinite(timeout) or not 1 <= timeout <= 120:
        raise ConfigError("ADB_TIMEOUT: ожидается число секунд от 1 до 120.")
    return Config(token, allowed, adb, target, serial, package, timeout)
