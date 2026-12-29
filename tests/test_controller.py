import struct
import unittest
from dataclasses import dataclass

from lap_auto.adb import AdbError
from lap_auto.controller import Controller


PNG = (b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"
       + struct.pack(">II", 1080, 1920) + b"example")
PACKAGE = "com.phs.global"
OWNER = 42


@dataclass
class Device:
    serial: str
    state: str


class FakeAdb:
    def __init__(self):
        self.calls = []
        self.selected = "emulator-5554"
        self.devices = [Device(self.selected, "device"), Device("localhost:5555", "offline")]
        self.png = PNG
        self.status_result = "ADB connected"
        self.failure = None

    def _record(self, name, *args):
        self.calls.append((name, *args))
        if self.failure is not None:
            raise self.failure

    def list_devices(self):
        self._record("list_devices")
        return self.devices

    def select(self, serial):
        self._record("select", serial)
        self.selected = serial

    def current_device(self):
        self._record("current_device")
        return self.selected

    def status(self):
        self._record("status")
        return self.status_result

    def screenshot(self):
        self._record("screenshot")
        return self.png

    def tap(self, x, y):
        self._record("tap", x, y)

    def swipe(self, x1, y1, x2, y2, duration):
        self._record("swipe", x1, y1, x2, y2, duration)

    def key(self, key):
        self._record("key", key)

    def launch(self, package):
        self._record("launch", package)

    def restart(self, package):
        self._record("restart", package)

    def reconnect(self):
        self._record("reconnect")
        return self.selected


class FakeApi:
    def __init__(self):
        self.messages = []
        self.photos = []
        self.failure = None

    def send_message(self, chat_id, text):
        if self.failure is not None:
            raise self.failure
        self.messages.append((chat_id, text))

    def send_photo(self, chat_id, png, caption=""):
        if self.failure is not None:
            raise self.failure
        self.photos.append((chat_id, png, caption))


def update(text="/status", user=OWNER, chat_id=None, chat_type="private", **fields):
    return {
        "update_id": 1,
        "message": {
            "message_id": 2,
            "from": {"id": user, "is_bot": False},
            "chat": {"id": user if chat_id is None else chat_id, "type": chat_type},
            "text": text,
            **fields,
        },
    }


class ControllerTests(unittest.TestCase):
    def setUp(self):
        self.adb = FakeAdb()
        self.api = FakeApi()
        self.controller = Controller(self.adb, self.api, {OWNER}, PACKAGE)

    def send(self, command):
        self.controller.handle(update(command))

    def assert_ignored(self, payload):
        self.controller.handle(payload)
        self.assertEqual(self.adb.calls, [])
        self.assertEqual(self.api.messages, [])
        self.assertEqual(self.api.photos, [])

    def test_owner_help_needs_no_adb_operations(self):
        for command in ("/help", "/start"):
            with self.subTest(command=command):
                self.send(command)
                self.assertIn("/screen", self.api.messages[-1][1])
                self.assertEqual(self.api.messages[-1][0], OWNER)
        self.assertEqual(self.adb.calls, [])

    def test_owner_status_and_device_selection(self):
        self.send("/status")
        self.assertEqual(self.api.messages[-1], (OWNER, "Устройство: emulator-5554\nСтатус: ADB connected"))
        self.send("/devices")
        self.assertIn("emulator-5554", self.api.messages[-1][1])
        self.assertIn("offline", self.api.messages[-1][1])
        self.send("/device emulator-5554")
        self.assertEqual(self.adb.calls, [("current_device",), ("status",), ("list_devices",), ("select", "emulator-5554")])
        self.assertEqual(self.adb.selected, "emulator-5554")

    def test_empty_device_list(self):
        self.adb.devices = []
        self.send("/devices")
        self.assertEqual(self.adb.calls, [("list_devices",)])
        self.assertIn("Устройства ADB не найдены", self.api.messages[0][1])

    def test_owner_screenshot_sent_as_photo(self):
        self.send("/screen")
        self.assertEqual(self.adb.calls, [("screenshot",)])
        self.assertEqual(self.api.photos, [(OWNER, PNG, "Текущий экран: 1080×1920 px. (0,0) — верхний левый угол.")])
        self.assertEqual(self.api.messages, [])

    def test_non_png_is_not_sent(self):
        self.adb.png = b"private arbitrary bytes"
        self.send("/screen")
        self.assertEqual(self.api.photos, [])
        self.assertNotIn("private", self.api.messages[0][1])
        self.assertIn("Не удалось", self.api.messages[0][1])

    def test_png_with_invalid_dimensions_or_header_is_not_sent(self):
        for malformed in (b"\x89PNG\r\n\x1a\n", PNG[:16] + struct.pack(">II", 0, 1920),
                          PNG[:16] + struct.pack(">II", 65536, 1920)):
            self.adb.png = malformed
            self.send("/screen")
        self.assertEqual(self.api.photos, [])
        self.assertTrue(all("Не удалось" in text for _, text in self.api.messages))

    def test_invalid_status_bytes_are_not_sent_as_photo(self):
        self.adb.status_result = PNG
        self.send("/status")
        self.assertEqual(self.api.photos, [])
        self.assertIn("Не удалось", self.api.messages[0][1])

    def test_controls_exact_args_and_default_duration(self):
        for text in (
            "/tap 0 123", "/swipe 10 20 30 40", "/swipe 10 20 30 40 400",
            "/back", "/home", "/launch", "/restart", "/reconnect",
        ):
            self.send(text)
        self.assertEqual(self.adb.calls, [
            ("tap", 0, 123), ("swipe", 10, 20, 30, 40, 300),
            ("swipe", 10, 20, 30, 40, 400), ("key", "BACK"), ("key", "HOME"),
            ("launch", PACKAGE), ("restart", PACKAGE), ("reconnect",),
        ])
        self.assertEqual(self.api.messages[-1], (OWNER, "ADB переподключён: emulator-5554"))

    def test_outsider_or_group_is_ignored(self):
        for payload in (
            update(user=7), update(user="42"), update(chat_id=7),
            update(chat_type="group"), update(chat_type="supergroup"),
            update(chat_type="channel"), update(**{"from": {"id": OWNER, "is_bot": True}}),
        ):
            with self.subTest(payload=payload):
                self.assert_ignored(payload)

    def test_invalid_and_non_message_payloads_ignored(self):
        for payload in (
            None, [], {}, {"message": None}, {"message": 17},
            {"edited_message": update()["message"]},
            {"callback_query": {"data": "/restart"}},
            {"message": update()["message"], "callback_query": {}},
            {"update_id": "1", "message": update()["message"]},
            update(text=None), update(text=3), update(text="   "),
            update(**{"from": None}), update(chat=None),
            update(photo=[]), update(caption="/launch"), update(via_bot={}),
            update(sender_chat={}), update(is_automatic_forward=True),
            update(forward_origin={"type": "user"}), update(forward_from={"id": 99}),
            update(forward_date=123), update(external_reply={}),
        ):
            with self.subTest(payload=payload):
                self.assert_ignored(payload)

    def test_bool_is_not_an_authorized_id(self):
        c = Controller(self.adb, self.api, {1}, PACKAGE)
        c.handle(update(user=True))
        self.assertEqual(self.adb.calls, [])
        self.assertEqual(self.api.messages, [])
        with self.assertRaises(ValueError):
            Controller(self.adb, self.api, {True}, PACKAGE)

    def test_allowlist_is_copied(self):
        allowlist = {OWNER}
        c = Controller(self.adb, self.api, allowlist, PACKAGE)
        allowlist.add(7)
        c.handle(update(user=7))
        self.assertEqual(self.adb.calls, [])

    def test_fixed_package_and_invalid_commands(self):
        for command in (
            "/tap 10", "/tap -1 0", "/tap 32768 0", "/tap 1.5 2",
            "/tap ١ 2", "/tap 1 2 3", "/tap 1 2;whoami", "/tap 1\n2",
            "/swipe 1 2 3", "/swipe 1 2 3 4 0", "/swipe 1 2 3 4 3001",
            "/swipe 1 2 3 4 100 200", "/swipe 1 2 -3 4", "/device",
            "/device emulator-5554;whoami", "/device foo bar", "/launch pkg.other",
            "/restart com.example", "/screen extra", "/back extra", "/home extra",
            "/status extra", "/reconnect extra", "/devices extra", "/help extra",
            "/start token", "/shell whoami", "/tap@otherbot 1 2", "A" * 8192,
        ):
            with self.subTest(command=command):
                before = len(self.api.messages)
                self.send(command)
                self.assertEqual(len(self.api.messages), before + 1)
        self.assertEqual(self.adb.calls, [])
        self.assertEqual(self.api.photos, [])
        with self.assertRaises(ValueError):
            Controller(self.adb, self.api, {OWNER}, "com.phs.global;whoami")

    def test_adb_failure_uses_safe_text(self):
        for exc in (AdbError("private token=secret"), RuntimeError("private path=secret")):
            self.adb.failure = exc
            self.send("/restart")
            self.assertEqual(self.api.messages[-1][0], OWNER)
            self.assertIn("Не удалось", self.api.messages[-1][1])
            self.assertNotIn("secret", self.api.messages[-1][1])
        self.assertEqual(self.adb.calls, [("restart", PACKAGE), ("restart", PACKAGE)])

    def test_transport_failure_is_sanitized_and_does_not_repeat_action(self):
        self.api.failure = RuntimeError("private token=secret")
        with self.assertRaisesRegex(RuntimeError, "Telegram response could not be sent") as failure:
            self.send("/tap 12 34")
        self.assertNotIn("secret", str(failure.exception))
        self.assertEqual(self.adb.calls, [("tap", 12, 34)])
        self.assertEqual(self.api.messages, [])


if __name__ == "__main__":
    unittest.main()
