"""Explicit local setup helper; discovering an ID does not authorize that ID."""

from __future__ import annotations

import math
import secrets
import time
from typing import Callable, Final

_MAX_TIMEOUT: Final = 120
_POLL_SECONDS: Final = 5
# Telegram's ordinary plain-text messages have these fields. Fail closed on
# media, forwards, replies, bot-generated messages, or unfamiliar payloads.
_PLAIN_MESSAGE_FIELDS: Final = frozenset({
    "message_id", "from", "chat", "date", "text", "entities",
})


def _update_id(update: object) -> int | None:
    if not isinstance(update, dict):
        return None
    value = update.get("update_id")
    return value if type(value) is int and 0 <= value < 2**63 - 1 else None


def _matching_user(update: dict, command: str) -> int | None:
    if set(update) - {"update_id", "message"}:
        return None
    message = update.get("message")
    if not isinstance(message, dict) or set(message) - _PLAIN_MESSAGE_FIELDS:
        return None
    if not isinstance(message.get("text"), str) or message["text"] != command:
        return None
    sender = message.get("from")
    chat = message.get("chat")
    if not isinstance(sender, dict) or not isinstance(chat, dict):
        return None
    user_id, chat_id = sender.get("id"), chat.get("id")
    if (
        type(user_id) is not int or type(chat_id) is not int
        or not 1 <= user_id <= 2**52 - 1 or user_id != chat_id
        or sender.get("is_bot") is not False or chat.get("type") != "private"
    ):
        return None
    return user_id


def identify(
    api,
    *,
    timeout: float = _MAX_TIMEOUT,
    write: Callable[[str], None] = print,
    now: Callable[[], float] = time.monotonic,
) -> int | None:
    """Return the ID of whoever sends the exact fresh challenge in a private DM.

    This is a local, opt-in setup operation. It discards pending updates before
    displaying a fresh random challenge. It does not send Telegram messages,
    run ADB, alter files, or modify the allowlist. Run with the polling worker
    stopped and a dedicated bot token, never concurrently with another poller.
    """
    if type(timeout) not in (int, float) or not math.isfinite(timeout) or not 0 <= timeout <= _MAX_TIMEOUT:
        raise ValueError("Invalid identity timeout")
    if timeout == 0:
        return None

    try:
        # A negative offset discards older Telegram updates. Discard the last
        # returned update too and begin polling after its ID, if present.
        pending = api.get_updates(offset=-1, timeout=0)
        if not isinstance(pending, list):
            raise ValueError("Invalid initial update list")
        ids = [_update_id(item) for item in pending]
        if any(value is None for value in ids):
            raise ValueError("Invalid initial update IDs")
        offset = max(ids) + 1 if ids else 0
    except Exception:
        write("Не удалось подготовить очередь Telegram. Проверьте подключение и повторите локальную настройку.")
        return None

    code = secrets.token_urlsafe(16)
    command = f"/identify {code}"
    write("Отправьте боту в личном чате точную команду:")
    write(command)
    deadline = now() + timeout

    while True:
        remaining = deadline - now()
        if remaining <= 0:
            break
        try:
            updates = api.get_updates(offset=offset, timeout=min(_POLL_SECONDS, math.ceil(remaining)))
            if not isinstance(updates, list):
                raise ValueError("Invalid update list")
        except Exception:
            # Never include an exception, update content or bot URL/token in
            # local logs. Returning None can't accidentally authorize anyone.
            write("Не удалось получить обновления Telegram. Повторите локальную настройку.")
            return None
        if now() >= deadline:
            break
        numbered = [(uid, update) for update in updates if (uid := _update_id(update)) is not None]
        for uid, update in sorted(numbered, key=lambda pair: pair[0]):
            if uid < offset:
                continue
            offset = uid + 1
            matched = _matching_user(update, command)
            if matched is not None:
                return matched

    write("Время ожидания истекло. При необходимости повторите локальную настройку.")
    return None
