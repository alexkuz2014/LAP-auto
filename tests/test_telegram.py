"""Offline transport tests; no bot credentials and no network."""

import http.client
import io
import json
import unittest
import urllib.error
from email import policy
from email.parser import BytesParser
from unittest.mock import Mock, patch

from lap_auto.telegram import TelegramAPI, TelegramError, _MAX_RESPONSE, _NoRedirect

TOKEN = "12345:fake_token_for_tests"
PNG = b"\x89PNG\r\n\x1a\nmock-image\x00\xff"


class FakeResponse(io.BytesIO):
    def __init__(self, data, status=200):
        super().__init__(data)
        self.status = status

    def getcode(self):
        return self.status


def response(result=None, **extra):
    return FakeResponse(json.dumps({"ok": True, "result": result, **extra}).encode())


class TelegramAPITest(unittest.TestCase):
    def setUp(self):
        self.opener = Mock()
        self.opener.open.side_effect = AssertionError("unexpected fake request")
        patcher = patch("lap_auto.telegram.urllib.request.build_opener", return_value=self.opener)
        self.build_opener = patcher.start()
        self.addCleanup(patcher.stop)
        self.api = TelegramAPI(TOKEN, timeout=10)

    def set_response(self, value):
        self.opener.open.side_effect = None
        self.opener.open.return_value = value

    def request(self):
        return self.opener.open.call_args.args[0]

    def test_long_poll_uses_https_post_and_extends_timeout(self):
        self.set_response(response([{"update_id": 9}]))
        self.assertEqual(self.api.get_updates(10, timeout=25), [{"update_id": 9}])
        req = self.request()
        self.assertEqual(req.full_url, f"https://api.telegram.org/bot{TOKEN}/getUpdates")
        self.assertEqual(req.get_method(), "POST")
        self.assertEqual(json.loads(req.data), {"offset": 10, "timeout": 25})
        self.assertEqual(self.opener.open.call_args.kwargs["timeout"], 30)
        self.assertIsInstance(self.build_opener.call_args.args[0], _NoRedirect)

    def test_default_poll_no_offset_and_empty_result(self):
        self.set_response(response([]))
        self.assertEqual(self.api.get_updates(), [])
        self.assertEqual(json.loads(self.request().data), {"timeout": 25})

    def test_initial_poll_can_use_negative_offset_and_zero_timeout(self):
        self.set_response(response([]))
        self.assertEqual(self.api.get_updates(-1, timeout=0), [])
        self.assertEqual(json.loads(self.request().data), {"offset": -1, "timeout": 0})

    def test_message_utf8_plain_text(self):
        self.set_response(response({"message_id": 1}))
        self.assertIsNone(self.api.send_message(-123, "Привет <b>текст</b>"))
        req = self.request()
        self.assertTrue(req.full_url.endswith("/sendMessage"))
        self.assertEqual(req.get_header("Content-type"), "application/json; charset=utf-8")
        self.assertEqual(json.loads(req.data), {"chat_id": -123, "text": "Привет <b>текст</b>"})

    def test_photo_multipart_png_bytes_and_caption(self):
        self.set_response(response({"message_id": 2}))
        self.assertIsNone(self.api.send_photo(42, PNG, "Кадр"))
        req = self.request()
        self.assertTrue(req.full_url.endswith("/sendPhoto"))
        mime = b"Content-Type: " + req.get_header("Content-type").encode() + b"\r\nMIME-Version: 1.0\r\n\r\n" + req.data
        message = BytesParser(policy=policy.default).parsebytes(mime)
        fields = {part.get_param("name", header="Content-Disposition"): part for part in message.iter_parts()}
        self.assertEqual(fields["chat_id"].get_payload(decode=True), b"42")
        self.assertEqual(fields["caption"].get_payload(decode=True), "Кадр".encode())
        self.assertEqual(fields["photo"].get_filename(), "screen.png")
        self.assertEqual(fields["photo"].get_content_type(), "image/png")
        self.assertEqual(fields["photo"].get_payload(decode=True), PNG)

    def test_delete_webhook_does_not_drop_unless_explicit(self):
        self.set_response(response(True))
        self.assertIsNone(self.api.delete_webhook())
        self.assertTrue(self.request().full_url.endswith("/deleteWebhook"))
        self.assertEqual(json.loads(self.request().data), {"drop_pending_updates": False})

    def test_http_rate_limit_and_secret_are_sanitized(self):
        body = json.dumps({"ok": False, "error_code": 429, "description": f"token {TOKEN}", "parameters": {"retry_after": 19}}).encode()
        self.opener.open.side_effect = urllib.error.HTTPError(
            f"https://api.telegram.org/bot{TOKEN}/getUpdates", 429, TOKEN, {}, io.BytesIO(body)
        )
        with self.assertRaises(TelegramError) as caught:
            self.api.get_updates()
        self.assertEqual(caught.exception.retry_after, 19)
        self.assertEqual(caught.exception.status_code, 429)
        self.assertEqual(caught.exception.error_code, 429)
        self.assertIn("wait 19 seconds", str(caught.exception))
        self.assertNotIn(TOKEN, repr(caught.exception))
        self.assertNotIn(TOKEN, repr(self.api))
        self.assertTrue(caught.exception.__suppress_context__)
        self.assertEqual(self.opener.open.call_count, 1)

    def test_http_retry_after_header_if_response_is_not_json(self):
        self.opener.open.side_effect = urllib.error.HTTPError("https://api.telegram.org", 429, "rate limit", {"Retry-After": "12"}, io.BytesIO(b"invalid"))
        with self.assertRaises(TelegramError) as caught:
            self.api.get_updates()
        self.assertEqual(caught.exception.retry_after, 12)

    def test_api_error_does_not_echo_description(self):
        self.set_response(FakeResponse(json.dumps({"ok": False, "error_code": 403, "description": TOKEN}).encode()))
        with self.assertRaises(TelegramError) as caught:
            self.api.send_message(42, "hello")
        self.assertEqual(caught.exception.error_code, 403)
        self.assertNotIn(TOKEN, str(caught.exception))
        self.assertEqual(self.opener.open.call_count, 1)

    def test_transport_failure_is_sanitized_no_retry(self):
        self.opener.open.side_effect = urllib.error.URLError(f"bad url {TOKEN}")
        with self.assertRaises(TelegramError) as caught:
            self.api.send_message(42, "hello")
        self.assertNotIn(TOKEN, str(caught.exception))
        self.assertIn("unknown", str(caught.exception))
        self.assertTrue(caught.exception.__suppress_context__)
        self.assertEqual(self.opener.open.call_count, 1)

    def test_incomplete_response_is_sanitized(self):
        self.opener.open.side_effect = http.client.IncompleteRead(TOKEN.encode(), 500)
        with self.assertRaises(TelegramError) as caught:
            self.api.get_updates()
        self.assertNotIn(TOKEN, str(caught.exception))
        self.assertTrue(caught.exception.__suppress_context__)

    def test_unexpected_send_results_are_errors(self):
        self.set_response(response(None))
        with self.assertRaises(TelegramError):
            self.api.send_message(42, "hello")
        self.set_response(response(True))
        with self.assertRaises(TelegramError):
            self.api.send_photo(42, PNG)

    def test_response_shape_and_limit(self):
        for data in (b"garbled", b"[]", b'{"ok":true}', b'{"ok":true,"result":{}}', b"x" * (_MAX_RESPONSE + 1)):
            with self.subTest(length=len(data)):
                self.set_response(FakeResponse(data))
                with self.assertRaises(TelegramError):
                    self.api.get_updates()

    def test_validation_never_calls_transport(self):
        for action in (
            lambda: self.api.get_updates(timeout=-1),
            lambda: self.api.get_updates(offset="oops"),
            lambda: self.api.get_updates(offset=2**63),
            lambda: self.api.send_message(True, "x"),
            lambda: self.api.send_message(0, "x"),
            lambda: self.api.send_message(2**63, "x"),
            lambda: self.api.send_message(1, "  "),
            lambda: self.api.send_message(1, "x" * 4097),
            lambda: self.api.send_message(1, "\ud800"),
            lambda: self.api.send_photo(1, b"not PNG"),
            lambda: self.api.send_photo(1, PNG, "x" * 1025),
            lambda: self.api.delete_webhook(1),
        ):
            with self.assertRaises(ValueError):
                action()
        self.opener.open.assert_not_called()
        with self.assertRaises(ValueError) as caught:
            TelegramAPI("token with space")
        self.assertNotIn("token with space", str(caught.exception))

    def test_no_redirect(self):
        handler = _NoRedirect()
        self.assertIsNone(handler.redirect_request(None, None, 302, "", {}, "https://example.invalid/"))


if __name__ == "__main__":
    unittest.main()
