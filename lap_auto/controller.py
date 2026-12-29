"""Private Telegram command dispatcher for an explicitly selected Android device.

This controller accepts manual, individually requested operations only. It never
accepts shell commands, credentials, or package names through chat.
"""

from __future__ import annotations

import re
import struct
import threading
from dataclasses import dataclass
from typing import Final

from .adb import AdbError

MAX_COORDINATE: Final = 32767
MIN_SWIPE_MS: Final = 50
MAX_SWIPE_MS: Final = 3000
DEFAULT_SWIPE_MS: Final = 300
_MAX_COMMAND_LENGTH: Final = 300
_MAX_MESSAGE_LENGTH: Final = 4000
_SERIAL: Final = re.compile(r"[A-Za-z0-9\[][A-Za-z0-9_.:\-\[\]]{0,255}\Z")
_PACKAGE: Final = re.compile(r"[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+\Z")
_DECIMAL: Final = re.compile(r"[0-9]{1,5}\Z")
_PNG_HEADER: Final = b"\x89PNG\r\n\x1a\n"

# Telegram places these on media, forwarded messages, and other non-chat
# payloads. Treat presence as a rejection even if a forged value is empty.
_NON_PLAIN_FIELDS: Final = frozenset({
    "animation", "audio", "caption", "caption_entities", "contact", "dice",
    "document", "external_reply", "game", "invoice", "is_automatic_forward",
    "location", "paid_media", "passport_data", "photo", "poll", "refunded_payment",
    "sender_chat", "sticker", "story", "successful_payment", "venue", "via_bot",
    "video", "video_note", "voice", "web_app_data",
})

_HELP: Final = "\n".join((
    "LAP-auto: ручное управление Android",
    "/status — состояние выбранного устройства",
    "/devices — список устройств",
    "/device <serial> — выбрать устройство",
    "/screen — снимок экрана",
    "/tap <x> <y> — нажатие по координатам",
    "/swipe <x1> <y1> <x2> <y2> [ms] — один свайп",
    "/back — Назад",
    "/home — Главный экран",
    "/launch — открыть настроенное приложение",
    "/restart — перезапустить настроенное приложение",
    "/reconnect — переподключить ADB",
    "/help — список команд",
))


@dataclass(frozen=True)
class _Photo:
    png: bytes
    width: int
    height: int


class _UsageError(Exception):
    """An invalid command with a safe, fixed error message."""


def _decimal(value: str, minimum: int, maximum: int, usage: str) -> int:
    if not _DECIMAL.fullmatch(value):
        raise _UsageError(usage)
    number = int(value)
    if not minimum <= number <= maximum:
        raise _UsageError(usage)
    return number


def _no_args(args: list[str], command: str) -> None:
    if args:
        raise _UsageError(f"Использование: {command}")


def _bounded_message(text: str) -> str:
    if not isinstance(text, str) or not text:
        raise RuntimeError("Invalid device response")
    if len(text) > _MAX_MESSAGE_LENGTH:
        return text[: _MAX_MESSAGE_LENGTH - 13] + "\n[сокращено]"
    return text


class Controller:
    """Dispatch manual actions only for allowlisted users in their own DMs."""

    def __init__(self, adb, api, allowed_user_ids: set[int], package: str):
        if any(type(uid) is not int or uid <= 0 for uid in allowed_user_ids):
            raise ValueError("Invalid allowed user ID")
        if not isinstance(package, str) or len(package) > 200 or not _PACKAGE.fullmatch(package):
            raise ValueError("Invalid configured Android package")
        self.adb = adb
        self.api = api
        self.allowed_user_ids = frozenset(allowed_user_ids)
        self.package = package
        # Polling normally dispatches serially. This also protects selection and
        # device actions from concurrent callers of handle().
        self._lock = threading.Lock()

    def _authorized_message(self, update: dict) -> tuple[int, str] | None:
        if not isinstance(update, dict):
            return None
        # An update carrying an edited message, callback, channel post, or other
        # update type is not an allowed source of commands.
        if set(update) - {"update_id", "message"}:
            return None
        if "update_id" in update and (
            type(update["update_id"]) is not int or update["update_id"] < 0
        ):
            return None
        message = update.get("message")
        if not isinstance(message, dict):
            return None
        sender = message.get("from")
        chat = message.get("chat")
        if not isinstance(sender, dict) or not isinstance(chat, dict):
            return None
        user_id, chat_id = sender.get("id"), chat.get("id")
        # bool is an int subclass; never allow True to impersonate user 1.
        if (
            type(user_id) is not int or type(chat_id) is not int
            or user_id not in self.allowed_user_ids
            or chat.get("type") != "private" or chat_id != user_id
            or ("is_bot" in sender and sender["is_bot"] is not False)
        ):
            return None
        if _NON_PLAIN_FIELDS.intersection(message) or any(
            isinstance(key, str) and key.startswith("forward_") for key in message
        ):
            return None
        text = message.get("text")
        if not isinstance(text, str) or not text.strip():
            return None
        return chat_id, text

    def handle(self, update: dict) -> None:
        """Handle one authorized plain-text message. Ignore everything else."""
        incoming = self._authorized_message(update)
        if incoming is None:
            return
        chat_id, text = incoming
        with self._lock:
            try:
                if len(text) > _MAX_COMMAND_LENGTH or any(
                    ord(character) < 32 or ord(character) == 127 for character in text
                ):
                    raise _UsageError("Неверная команда. Список: /help.")
                parts = text.split()
                if not parts:
                    return
                response = self._dispatch(parts[0], parts[1:])
                if not isinstance(response, _Photo):
                    response = _bounded_message(response)
            except _UsageError as error:
                response = str(error)
            except AdbError:
                response = "Не удалось выполнить операцию. Проверьте /status и /devices."
            except Exception:
                # Adapter diagnostics can contain command lines, paths or
                # addresses. Never echo exceptions or their tracebacks in chat.
                response = "Не удалось выполнить операцию. Проверьте /status и /devices."

            # Send only once, after the operation is complete. A transport
            # failure must not trigger the device command (or photo) again.
            try:
                if isinstance(response, _Photo):
                    self.api.send_photo(
                        chat_id, response.png,
                        caption=(f"Текущий экран: {response.width}×{response.height} px. "
                                 "(0,0) — верхний левый угол."),
                    )
                else:
                    self.api.send_message(chat_id, response)
            except Exception:
                raise RuntimeError("Telegram response could not be sent") from None

    def _dispatch(self, command: str, args: list[str]) -> str | _Photo:
        if command in {"/start", "/help"}:
            _no_args(args, command)
            return _HELP
        if command == "/status":
            _no_args(args, command)
            serial = self.adb.current_device()
            state = self.adb.status()
            if not isinstance(serial, str) or not _SERIAL.fullmatch(serial) or not isinstance(state, str) or not state:
                raise RuntimeError("Invalid device status")
            return f"Устройство: {serial}\nСтатус: {state}"
        if command == "/devices":
            _no_args(args, command)
            devices = self.adb.list_devices()
            if not devices:
                return "Устройства ADB не найдены."
            lines = ["Устройства ADB:"]
            lines.extend(f"{device.serial} — {device.state}" for device in devices)
            lines.append("Выбрать: /device <serial>")
            return "\n".join(lines)
        if command == "/device":
            if len(args) != 1 or not _SERIAL.fullmatch(args[0]):
                raise _UsageError("Использование: /device <serial>")
            serial = args[0]
            self.adb.select(serial)
            return f"Выбрано устройство: {serial}"
        if command == "/screen":
            _no_args(args, command)
            png = self.adb.screenshot()
            if (not isinstance(png, bytes) or len(png) < 24
                    or not png.startswith(_PNG_HEADER + b"\x00\x00\x00\x0dIHDR")):
                raise RuntimeError("Invalid screenshot")
            width, height = struct.unpack(">II", png[16:24])
            if not (1 <= width <= MAX_COORDINATE + 1 and 1 <= height <= MAX_COORDINATE + 1):
                raise RuntimeError("Invalid screenshot dimensions")
            return _Photo(png, width, height)
        if command == "/tap":
            usage = f"Использование: /tap <x> <y> (0–{MAX_COORDINATE})"
            if len(args) != 2:
                raise _UsageError(usage)
            x, y = (_decimal(arg, 0, MAX_COORDINATE, usage) for arg in args)
            self.adb.tap(x, y)
            return "Нажатие выполнено."
        if command == "/swipe":
            usage = (
                f"Использование: /swipe <x1> <y1> <x2> <y2> [ms] "
                f"(coordinates 0–{MAX_COORDINATE}, {MIN_SWIPE_MS}–{MAX_SWIPE_MS} ms)"
            )
            if len(args) not in (4, 5):
                raise _UsageError(usage)
            coords = [_decimal(arg, 0, MAX_COORDINATE, usage) for arg in args[:4]]
            duration = (
                DEFAULT_SWIPE_MS if len(args) == 4
                else _decimal(args[4], MIN_SWIPE_MS, MAX_SWIPE_MS, usage)
            )
            self.adb.swipe(*coords, duration)
            return "Свайп выполнен."
        if command in {"/back", "/home"}:
            _no_args(args, command)
            self.adb.key("BACK" if command == "/back" else "HOME")
            return "Клавиша отправлена."
        if command == "/launch":
            _no_args(args, command)
            self.adb.launch(self.package)
            return "Команда запуска выполнена."
        if command == "/restart":
            _no_args(args, command)
            self.adb.restart(self.package)
            return "Команда перезапуска выполнена."
        if command == "/reconnect":
            _no_args(args, command)
            serial = self.adb.reconnect()
            if not isinstance(serial, str) or not _SERIAL.fullmatch(serial):
                raise RuntimeError("Invalid reconnect response")
            return f"ADB переподключён: {serial}"
        raise _UsageError("Неизвестная команда. Список: /help.")
