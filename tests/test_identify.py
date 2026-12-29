import unittest
from unittest.mock import patch

from lap_auto.identify import identify

CODE = "synthetic_Challenge-16"
COMMAND = f"/identify {CODE}"


class Clock:
    def __init__(self):
        self.value = 0.0

    def __call__(self):
        return self.value


class FakeApi:
    def __init__(self, clock, batches=()):
        self.clock = clock
        self.batches = list(batches)
        self.calls = []
        self.sent = []

    def get_updates(self, *, offset, timeout):
        self.calls.append((offset, timeout))
        if self.batches:
            result = self.batches.pop(0)
            if isinstance(result, Exception):
                raise result
            return result
        self.clock.value += timeout
        return []

    def send_message(self, *args, **kwargs):
        self.sent.append((args, kwargs))
        raise AssertionError("Identity helper must not send Telegram messages")

    def send_photo(self, *args, **kwargs):
        self.sent.append((args, kwargs))
        raise AssertionError("Identity helper must not send Telegram photos")


def update(uid=1, *, text=COMMAND, user=1234, chat_id=None, chat_type="private", bot=False, **fields):
    return {
        "update_id": uid,
        "message": {
            "message_id": 9,
            "date": 1,
            "from": {"id": user, "is_bot": bot},
            "chat": {"id": user if chat_id is None else chat_id, "type": chat_type},
            "text": text,
            **fields,
        },
    }


class IdentifyTests(unittest.TestCase):
    def setUp(self):
        self.clock = Clock()
        self.output = []

    def call(self, api, timeout=10):
        with patch("lap_auto.identify.secrets.token_urlsafe", return_value=CODE) as token:
            result = identify(api, timeout=timeout, write=self.output.append, now=self.clock)
            if api.calls and self.output and COMMAND in self.output:
                token.assert_called_once_with(16)
            self.assertEqual(api.sent, [])
            return result

    def test_discards_stale_updates_and_recognizes_fresh_private_challenge(self):
        api = FakeApi(self.clock, [
            [update(100, user=9876)],
            [update(100, user=5555), update(101, text="/identify wrong"), update(102, chat_type="group")],
            [update(103, user=1234, entities=[{"type": "bot_command", "offset": 0, "length": 9}])],
        ])
        self.assertEqual(self.call(api), 1234)
        self.assertEqual(api.calls, [(-1, 0), (101, 5), (103, 5)])
        self.assertIn(COMMAND, self.output)
        self.assertNotIn("9876", "\n".join(self.output))
        self.assertNotIn("wrong", "\n".join(self.output))

    def test_ignores_wrong_code_and_invalid_messages_without_disclosing_them(self):
        bad = [
            update(1, text=COMMAND + " "), update(2, text="private unrelated text"),
            update(3, user=3, forward_origin={"type": "user"}),
            update(4, is_automatic_forward=True), update(5, photo=[]),
            update(6, chat_type="group"), update(7, chat_id=7), update(8, bot=True),
            update(9, user=True), update(10, user=0), update(11, user="1234"),
            update(12, user=-1), update(13, via_bot={}), update(14, forward_date=1),
            update(15, caption=COMMAND), update(16, text=None),
            update(17, **{"from": {"id": 1234}}),
            {"update_id": 18, "edited_message": update()["message"]},
            {"update_id": 19, "callback_query": {"data": COMMAND}},
            {"update_id": True, "message": update()["message"]},
            {"message": update()["message"]},
        ]
        api = FakeApi(self.clock, [[], bad, [update(20, user=999999)]])
        self.assertEqual(self.call(api), 999999)
        self.assertEqual(api.calls, [(-1, 0), (0, 5), (20, 5)])
        self.assertNotIn("private unrelated text", "\n".join(self.output))
        self.assertNotIn("999999", "\n".join(self.output))

    def test_timeout_without_match(self):
        api = FakeApi(self.clock, [[], [update(1, text="/identify nope")]])
        self.assertIsNone(self.call(api, timeout=7))
        self.assertEqual(api.calls, [(-1, 0), (0, 5), (2, 5), (2, 2)])
        self.assertIn("Время ожидания", self.output[-1])
        self.assertNotIn("nope", "\n".join(self.output))

    def test_never_accepts_message_returned_after_deadline(self):
        class LateApi(FakeApi):
            def get_updates(self, *, offset, timeout):
                result = super().get_updates(offset=offset, timeout=timeout)
                self.clock.value += timeout
                return result

        api = LateApi(self.clock, [[], [update()]])
        self.assertIsNone(self.call(api, timeout=1))
        self.assertIn("Время ожидания", self.output[-1])

    def test_initial_queue_failure_is_sanitized_and_no_challenge(self):
        api = FakeApi(self.clock, [RuntimeError("bot-token-secret")])
        self.assertIsNone(self.call(api))
        self.assertEqual(api.calls, [(-1, 0)])
        self.assertNotIn("bot-token-secret", "\n".join(self.output))
        self.assertNotIn(COMMAND, self.output)

    def test_initial_queue_malformed_fails_closed(self):
        api = FakeApi(self.clock, [[{"message": update()["message"]}]])
        self.assertIsNone(self.call(api))
        self.assertEqual(api.calls, [(-1, 0)])
        self.assertNotIn(COMMAND, self.output)

    def test_poll_transport_failure_sanitized(self):
        api = FakeApi(self.clock, [[], RuntimeError("token=private")])
        self.assertIsNone(self.call(api))
        self.assertIn(COMMAND, self.output)
        self.assertNotIn("token=private", "\n".join(self.output))

    def test_bad_timeout_cannot_poll(self):
        api = FakeApi(self.clock)
        for invalid in (-1, float("nan"), True, 121, "120"):
            with self.subTest(timeout=invalid), self.assertRaises(ValueError):
                self.call(api, invalid)
        self.assertIsNone(self.call(api, 0))
        self.assertEqual(api.calls, [])


if __name__ == "__main__":
    unittest.main()
