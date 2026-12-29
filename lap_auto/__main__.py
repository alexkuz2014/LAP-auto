from __future__ import annotations

import argparse
from pathlib import Path
import sys
import time
from typing import Callable

from . import __version__
from .adb import AdbClient
from .config import ConfigError, load_bot_token, load_config
from .identify import identify
from .controller import Controller
from .telegram import TelegramAPI, TelegramError


def _next_offset(updates: list[dict], fallback: int | None = None) -> int | None:
    """Advance only using well-formed Telegram IDs."""
    ids = [u.get("update_id") for u in updates if isinstance(u, dict)]
    ids = [i for i in ids if type(i) is int and i >= 0]
    if fallback is not None:
        ids.append(fallback - 1)
    return max(ids) + 1 if ids else fallback


def _retry_seconds(exc: Exception, base: float) -> float:
    delay = getattr(exc, "retry_after", None)
    if type(delay) in (float, int) and 0 < delay <= 3600:
        return max(base, float(delay))
    return base


def poll(api: TelegramAPI, controller: Controller, *, max_polls: int | None = None,
         sleep: Callable[[float], None] = time.sleep) -> None:
    """One serial polling worker. Never replay a command after delivery failure.

    Discard old pending updates upon every startup so stale device actions are
    not executed. This bot is designed to own its token and polling session.
    """
    delay = 1.0
    while True:
        try:
            pending = api.get_updates(offset=-1, timeout=0)
            offset = _next_offset(pending, 0)
            break
        except TelegramError as exc:
            if exc.status_code in {401, 403, 404, 409} or exc.error_code in {401, 403, 404, 409}:
                raise
            print("Telegram недоступен. Повтор подключения…", file=sys.stderr, flush=True)
            sleep(_retry_seconds(exc, delay))
            delay = min(delay * 2, 60)

    delay = 1.0
    polls = 0
    while max_polls is None or polls < max_polls:
        try:
            updates = api.get_updates(offset=offset, timeout=25)
        except TelegramError as exc:
            if exc.status_code in {401, 403, 404, 409} or exc.error_code in {401, 403, 404, 409}:
                raise
            print("Telegram недоступен. Повтор подключения…", file=sys.stderr, flush=True)
            sleep(_retry_seconds(exc, delay))
            delay = min(delay * 2, 60)
            continue
        delay = 1.0
        polls += 1
        valid = [u for u in updates if isinstance(u, dict) and type(u.get("update_id")) is int]
        for update in sorted(valid, key=lambda u: u["update_id"]):
            uid = update["update_id"]
            if uid < (offset or 0):
                continue
            # Move the in-memory offset BEFORE the command. Do not retry an ADB
            # action if the acknowledgement/photo fails to send.
            offset = uid + 1
            try:
                controller.handle(update)
            except Exception:
                print("Не удалось обработать обновление Telegram; команда не будет повторена.",
                      file=sys.stderr, flush=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="LAP-auto: управление Android через Telegram.")
    parser.add_argument("--version", action="version", version=__version__)
    parser.add_argument("--env-file", type=Path, help="Прочитать указанный .env вместо .env в текущей папке.")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check-config", action="store_true", help="Проверить настройки без сети/ADB.")
    mode.add_argument("--identify", action="store_true", help="Определить свой Telegram ID по одноразовой проверке; команды Android отключены.")
    args = parser.parse_args(argv)
    try:
        if args.identify:
            api = TelegramAPI(load_bot_token(env_file=args.env_file), timeout=10)
            found = identify(api, write=lambda message: print(message, flush=True))
            if found is None:
                print("ID не определён. Проверьте конфигурацию и запустите --identify ещё раз.", file=sys.stderr)
                return 3
            print(f"Ваш Telegram ID: {found}. Укажите его в ALLOWED_USER_IDS и запустите обычный режим.")
            return 0
        cfg = load_config(env_file=args.env_file)
        if args.check_config:
            print("Конфигурация корректна (без подключения к Telegram или Android).")
            return 0
        adb = AdbClient(adb_path=cfg.adb_path, timeout=cfg.adb_timeout,
                        connect_target=cfg.adb_connect, serial=cfg.adb_serial)
        api = TelegramAPI(cfg.bot_token)
        controller = Controller(adb, api, cfg.allowed_user_ids, cfg.game_package)
        print("LAP-auto запущен. Для остановки нажмите Ctrl+C.", flush=True)
        poll(api, controller)
        return 0
    except ConfigError as exc:
        print(f"Ошибка конфигурации: {exc}", file=sys.stderr)
        return 2
    except TelegramError:
        print("Не удалось связаться с Telegram. Проверьте токен, интернет и отсутствие другой копии бота.", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("LAP-auto остановлен.", flush=True)
        return 0
    except Exception:
        # Never log raw API exceptions: URLs can contain the bot token.
        print("Не удалось запустить LAP-auto. Проверьте конфигурацию и доступность ADB.", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
