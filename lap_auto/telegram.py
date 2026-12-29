"""Small synchronous Telegram Bot API transport; no automatic send retries."""

from __future__ import annotations

import http.client
import json
import re
import secrets
import urllib.error
import urllib.request
from typing import Any

_API_ROOT = "https://api.telegram.org"
_TOKEN_PATTERN = re.compile(r"[0-9]+:[a-zA-Z0-9_-]+\Z")
_MAX_RESPONSE = 4 * 1024 * 1024
_MAX_PHOTO = 10 * 1024 * 1024
_PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


class TelegramError(RuntimeError):
    """Sanitized API/transport failure; retry_after is in seconds, if known."""

    def __init__(
        self,
        message: str,
        *,
        status_code: int | None = None,
        error_code: int | None = None,
        retry_after: int | None = None,
    ) -> None:
        super().__init__(message)
        self.status_code = status_code
        self.error_code = error_code
        self.retry_after = retry_after


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """Never follow an API redirect to a different endpoint."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):  # noqa: ARG002
        return None


def _int_or_none(value: Any) -> int | None:
    return value if type(value) is int else None


def _retry_after(value: Any) -> int | None:
    # Retry-After can also be an HTTP date; only accept seconds here.
    if isinstance(value, str) and value.isascii() and value.isdecimal() and len(value) <= 10:
        value = int(value)
    if type(value) is int and 0 <= value <= 2**31 - 1:
        return value
    return None


def _validated_chat_id(chat_id: int) -> int:
    if type(chat_id) is not int or chat_id == 0 or not -(2**63) <= chat_id < 2**63:
        raise ValueError("chat_id must be a nonzero integer")
    return chat_id


def _validated_text(value: str, *, label: str, maximum: int, empty: bool) -> str:
    if not isinstance(value, str) or len(value) > maximum or (not empty and not value.strip()):
        raise ValueError(f"{label} must contain {'0' if empty else '1'}–{maximum} characters")
    try:
        value.encode("utf-8")
    except UnicodeError:
        # Do not keep the original encoding exception (it may contain message data).
        raise ValueError(f"{label} must be valid Unicode") from None
    return value


def _api_error(method: str, status: int | None, data: Any, header_retry: int | None = None) -> TelegramError:
    # Telegram's description, response body, URL and network exception are deliberately
    # omitted: an intermediary may echo the token or request contents.
    error_code = None
    retry = None
    if isinstance(data, dict):
        error_code = _int_or_none(data.get("error_code"))
        params = data.get("parameters")
        if isinstance(params, dict):
            retry = _retry_after(params.get("retry_after"))
    if retry is None:
        retry = header_retry
    if status == 429 or error_code == 429:
        advice = f"; wait {retry} seconds before retrying" if retry is not None else "; back off before retrying"
        message = f"Telegram {method} rate limited (429){advice}"
    else:
        details = []
        if status is not None:
            details.append(f"HTTP {status}")
        if error_code is not None:
            details.append(f"API {error_code}")
        message = f"Telegram {method} failed" + (f" ({', '.join(details)})" if details else "")
    return TelegramError(message, status_code=status, error_code=error_code, retry_after=retry)


def _decode_response(raw: bytes) -> dict:
    if len(raw) > _MAX_RESPONSE:
        raise TelegramError("Telegram response exceeds the configured size limit")
    try:
        data = json.loads(raw)
    except (ValueError, UnicodeError, RecursionError):
        raise TelegramError("Telegram returned an invalid JSON response") from None
    if not isinstance(data, dict):
        raise TelegramError("Telegram returned an invalid response object")
    return data


class TelegramAPI:
    """Minimal HTTPS client for a bot token. The token must stay private."""

    def __init__(self, token: str, timeout: float = 45) -> None:
        if not isinstance(token, str) or len(token) > 256 or _TOKEN_PATTERN.fullmatch(token) is None:
            raise ValueError("invalid Telegram bot token format")
        if type(timeout) not in (int, float) or not 0 < timeout <= 600:
            raise ValueError("timeout must be a positive number of seconds (up to 600)")
        self._token = token
        self._timeout = float(timeout)
        self._opener = urllib.request.build_opener(_NoRedirect())

    def __repr__(self) -> str:
        return "TelegramAPI(token=<redacted>)"

    def _request(self, method: str, body: bytes, content_type: str, timeout: float | None = None) -> Any:
        # All public methods use constant API method names; no arbitrary URL inputs.
        try:
            request = urllib.request.Request(
                f"{_API_ROOT}/bot{self._token}/{method}",
                data=body,
                headers={"Content-Type": content_type, "Accept": "application/json"},
                method="POST",
            )
            with self._opener.open(request, timeout=self._timeout if timeout is None else timeout) as response:
                status = response.getcode()
                raw = response.read(_MAX_RESPONSE + 1)
        except urllib.error.HTTPError as error:
            # Keep status/retry details, never the underlying URL-bearing HTTPError.
            status = _int_or_none(error.code)
            header_retry = _retry_after(error.headers.get("Retry-After")) if error.headers else None
            data = None
            try:
                data = _decode_response(error.read(_MAX_RESPONSE + 1))
            except (TelegramError, OSError, ValueError, http.client.HTTPException):
                pass
            finally:
                try:
                    error.close()
                except (OSError, http.client.HTTPException):
                    pass
            raise _api_error(method, status, data, header_retry) from None
        except (urllib.error.URLError, OSError, ValueError, http.client.HTTPException):
            # Do not blindly retry sends: the server may have received the request.
            raise TelegramError(f"Telegram {method} transport failed; request outcome may be unknown") from None

        try:
            data = _decode_response(raw)
        except TelegramError:
            if status is not None and not 200 <= status < 300:
                raise _api_error(method, status, None) from None
            raise
        if status is not None and not 200 <= status < 300:
            raise _api_error(method, status, data)
        if data.get("ok") is not True:
            raise _api_error(method, status, data)
        if "result" not in data:
            raise TelegramError(f"Telegram {method} returned no result")
        return data["result"]

    def _json(self, method: str, content: dict, timeout: float | None = None) -> Any:
        body = json.dumps(content, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        return self._request(method, body, "application/json; charset=utf-8", timeout)

    def get_updates(self, offset: int | None = None, timeout: int = 25) -> list[dict]:
        """Fetch updates with long polling; the caller owns the offset and retry policy."""
        if type(timeout) is not int or not 0 <= timeout <= 50:
            raise ValueError("poll timeout must be an integer from 0 to 50 seconds")
        if offset is not None and (type(offset) is not int or not -(2**63) <= offset < 2**63):
            raise ValueError("offset must be an integer or None")
        content = {"timeout": timeout}
        if offset is not None:
            content["offset"] = offset
        result = self._json("getUpdates", content, max(self._timeout, timeout + 5))
        if not isinstance(result, list) or not all(isinstance(update, dict) for update in result):
            raise TelegramError("Telegram getUpdates returned an invalid update list")
        return result

    def send_message(self, chat_id: int, text: str) -> None:
        """Send plain text (no markup parsing, no automatic retry)."""
        chat_id = _validated_chat_id(chat_id)
        text = _validated_text(text, label="text", maximum=4096, empty=False)
        result = self._json("sendMessage", {"chat_id": chat_id, "text": text})
        if not isinstance(result, dict):
            raise TelegramError("Telegram sendMessage returned an unexpected result")

    def send_photo(self, chat_id: int, png: bytes, caption: str = "") -> None:
        """Send a PNG from memory using multipart/form-data."""
        chat_id = _validated_chat_id(chat_id)
        caption = _validated_text(caption, label="caption", maximum=1024, empty=True)
        if not isinstance(png, bytes) or len(png) > _MAX_PHOTO or not png.startswith(_PNG_SIGNATURE):
            raise ValueError("photo must be PNG bytes no larger than 10 MiB")
        fields = (("chat_id", str(chat_id).encode("ascii")), ("caption", caption.encode("utf-8")))
        boundary = ("lapauto-" + secrets.token_hex(16)).encode("ascii")
        delimiter = b"--" + boundary
        # Avoid even an accidental delimiter match in user data or the PNG.
        while delimiter in png or any(delimiter in value for _, value in fields):
            boundary = ("lapauto-" + secrets.token_hex(16)).encode("ascii")
            delimiter = b"--" + boundary
        parts: list[bytes] = []
        for name, value in fields:
            parts.extend((delimiter, f'Content-Disposition: form-data; name="{name}"'.encode("ascii"), b"", value))
        parts.extend((
            delimiter,
            b'Content-Disposition: form-data; name="photo"; filename="screen.png"',
            b"Content-Type: image/png",
            b"",
            png,
            delimiter + b"--",
            b"",
        ))
        result = self._request("sendPhoto", b"\r\n".join(parts), "multipart/form-data; boundary=" + boundary.decode("ascii"))
        if not isinstance(result, dict):
            raise TelegramError("Telegram sendPhoto returned an unexpected result")

    def delete_webhook(self, drop_pending_updates: bool = False) -> None:
        """Explicitly remove a webhook when switching to long polling."""
        if type(drop_pending_updates) is not bool:
            raise ValueError("drop_pending_updates must be a boolean")
        result = self._json("deleteWebhook", {"drop_pending_updates": drop_pending_updates})
        if result is not True:
            raise TelegramError("Telegram deleteWebhook returned an unexpected result")
