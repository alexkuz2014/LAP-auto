"""ADB adapter tests. No adb executable, emulator or live device is used."""

from __future__ import annotations

import dataclasses
import struct
import subprocess
import threading
import time
import unittest
from unittest.mock import patch
import zlib

from lap_auto.adb import AdbClient, AdbError, Device


def _png() -> bytes:
    def chunk(name: bytes, content: bytes) -> bytes:
        return struct.pack(">I", len(content)) + name + content + struct.pack(">I", zlib.crc32(name + content))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(b"\x00\x00\x00\x00"))
        + chunk(b"IEND", b"")
    )


class FakeAdb:
    def __init__(self) -> None:
        self.devices = {"emulator-5554": "device"}
        self.calls: list[tuple[str, ...]] = []
        self.size_output = b"Physical size: 1080x1920\nOverride size: 480x854\n"
        self.png = _png()
        self.launch_output = b"Status: ok\n"
        self.connection_output = b"connected\n"
        self.delay = 0.0

    def __call__(self, argv: list[str], **kwargs) -> subprocess.CompletedProcess:
        self.calls.append(tuple(argv[1:]))
        assert kwargs["shell"] is False
        assert kwargs["check"] is False
        assert kwargs["timeout"] > 0
        args = argv[1:]
        if args == ["devices"]:
            rows = "".join(f"{serial}\t{state}\n" for serial, state in self.devices.items())
            raw = ("List of devices attached\n" + rows).encode()
        elif args[:1] == ["connect"]:
            if b"failed" not in self.connection_output:
                self.devices[args[1]] = "device"
            raw = self.connection_output
        elif args[:1] == ["-s"]:
            serial, cmd = args[1], args[2:]
            if cmd == ["reconnect"]:
                self.devices[serial] = "device"
                raw = b"reconnecting\n"
            elif cmd == ["get-state"]:
                raw = self.devices.get(serial, "offline").encode()
            elif cmd == ["exec-out", "screencap", "-p"]:
                raw = self.png
            elif cmd == ["shell", "wm", "size"]:
                time.sleep(self.delay)
                raw = self.size_output
            elif cmd[:3] == ["shell", "am", "start"]:
                raw = self.launch_output
            else:
                raw = b""
        else:
            raise AssertionError(f"Unexpected fake invocation: {args}")
        return subprocess.CompletedProcess(argv, 0, raw, b"")


class AdbClientTests(unittest.TestCase):
    def setUp(self) -> None:
        self.fake = FakeAdb()
        self.mock = patch("lap_auto.adb.subprocess.run", new=self.fake)
        self.mock.start()
        self.addCleanup(self.mock.stop)
        self.client = AdbClient()

    def test_device_selection_and_status(self) -> None:
        self.assertEqual(self.client.list_devices(), [Device("emulator-5554", "device")])
        self.assertEqual(self.client.current_device(), "emulator-5554")
        self.assertEqual(self.client.status(), "device")
        self.fake.devices["emulator-5556"] = "device"
        with self.assertRaisesRegex(AdbError, "More than one"):
            self.client.current_device()
        self.client.select("emulator-5556")
        self.assertEqual(self.client.current_device(), "emulator-5556")
        self.assertEqual(self.client.status(), "device")
        self.assertIn(("-s", "emulator-5556", "get-state"), self.fake.calls)
        with self.assertRaises(dataclasses.FrozenInstanceError):
            self.client.list_devices()[0].state = "offline"

    def test_no_silent_fallback_after_explicit_selection(self) -> None:
        self.client.select("emulator-5554")
        self.fake.devices = {"emulator-5556": "device"}
        with self.assertRaisesRegex(AdbError, "not connected"):
            self.client.status()
        self.fake.devices["emulator-5554"] = "offline"
        with self.assertRaisesRegex(AdbError, "offline"):
            self.client.current_device()
        self.fake.devices["emulator-5554"] = "unauthorized"
        with self.assertRaisesRegex(AdbError, "unauthorized"):
            self.client.tap(0, 0)
        self.assertFalse(any("tap" in command for command in self.fake.calls))

    def test_configured_serial_pins_initial_target_without_io(self) -> None:
        self.fake.devices = {"emulator-5554": "device"}
        remote = AdbClient(serial="emulator-5556")
        self.assertEqual(self.fake.calls, [])
        with self.assertRaisesRegex(AdbError, "not connected"):
            remote.current_device()
        self.fake.devices["emulator-5556"] = "offline"
        with self.assertRaisesRegex(AdbError, "offline"):
            remote.current_device()
        remote.select("emulator-5554")
        self.assertEqual(remote.current_device(), "emulator-5554")
        with self.assertRaises(AdbError):
            AdbClient(serial="-s injected")

    def test_no_devices_and_unauthorized(self) -> None:
        self.fake.devices = {}
        with self.assertRaisesRegex(AdbError, "No online"):
            self.client.current_device()
        self.fake.devices = {"emulator-5554": "unauthorized"}
        with self.assertRaisesRegex(AdbError, "unauthorized"):
            self.client.select("emulator-5554")
        with self.assertRaisesRegex(AdbError, "unauthorized"):
            self.client.current_device()
        self.fake.devices = {"emulator-5554": "no permissions (permission denied)"}
        self.assertEqual(self.client.list_devices(), [Device("emulator-5554", "no permissions")])

    def test_png_is_binary_and_selected(self) -> None:
        self.assertEqual(self.client.screenshot(), self.fake.png)
        self.assertIn(("-s", "emulator-5554", "exec-out", "screencap", "-p"), self.fake.calls)
        self.fake.png = b"not an image"
        with self.assertRaisesRegex(AdbError, "complete PNG"):
            self.client.screenshot()
        self.fake.png = _png()[:-1]
        with self.assertRaises(AdbError):
            self.client.screenshot()

    def test_touch_commands_and_override_bounds(self) -> None:
        self.client.tap(479, 853)
        self.client.swipe(1, 2, 479, 853, 500)
        self.assertIn(("-s", "emulator-5554", "shell", "input", "tap", "479", "853"), self.fake.calls)
        self.assertIn(("-s", "emulator-5554", "shell", "input", "swipe", "1", "2", "479", "853", "500"), self.fake.calls)
        for args in ((480, 1), (1, 854), (-1, 0), (True, 1), (1.5, 1), ("0; id", 0)):
            with self.subTest(args=args), self.assertRaises(AdbError):
                self.client.tap(*args)
        for duration in (0, 10001, True, 5.5, "1; id"):
            with self.subTest(duration=duration), self.assertRaises(AdbError):
                self.client.swipe(1, 2, 3, 4, duration)
        with self.assertRaises(AdbError):
            self.client.swipe(1, 2, 500, 300, 100)
        self.assertEqual(sum("tap" in call for call in self.fake.calls), 1)
        self.assertEqual(sum("swipe" in call for call in self.fake.calls), 1)

    def test_touch_fail_closed_without_screen_size(self) -> None:
        self.fake.size_output = b"unexpected response"
        with self.assertRaisesRegex(AdbError, "verify screen bounds"):
            self.client.tap(1, 1)
        self.assertFalse(any("tap" in command for command in self.fake.calls))

    def test_key_and_restart(self) -> None:
        self.client.key("BACK")
        self.client.key("home")
        self.assertIn(("-s", "emulator-5554", "shell", "input", "keyevent", "KEYCODE_BACK"), self.fake.calls)
        self.assertIn(("-s", "emulator-5554", "shell", "input", "keyevent", "KEYCODE_HOME"), self.fake.calls)
        with self.assertRaises(AdbError):
            self.client.key("POWER")
        self.client.restart("com.example.app")
        stop, start = self.fake.calls[-2:]
        self.assertEqual(stop, ("-s", "emulator-5554", "shell", "am", "force-stop", "com.example.app"))
        self.assertEqual(start[:6], ("-s", "emulator-5554", "shell", "am", "start", "-W"))
        self.assertEqual(start[-2:], ("-p", "com.example.app"))
        previous = len(self.fake.calls)
        for package in ("com.example; id", "-pkg", "", "oneword", "a.b$payload", "com.x\n"):
            with self.subTest(package=package), self.assertRaises(AdbError):
                self.client.launch(package)
        self.assertEqual(len(self.fake.calls), previous)
        self.fake.launch_output = b"Error: Activity not started, unable to resolve Intent\n"
        with self.assertRaisesRegex(AdbError, "could not launch"):
            self.client.launch("com.example.app")

    def test_reconnect_remembers_pin_and_offline_state(self) -> None:
        self.client.select("emulator-5554")
        self.fake.devices = {"emulator-5554": "offline", "emulator-5556": "device"}
        self.assertEqual(self.client.reconnect(), "emulator-5554")
        self.assertEqual(self.client.current_device(), "emulator-5554")
        self.assertIn(("-s", "emulator-5554", "reconnect"), self.fake.calls)

    def test_reconnect_configured_target(self) -> None:
        self.fake.devices = {"emulator-5554": "device"}
        remote = AdbClient(connect_target="127.0.0.1:15555")
        with self.assertRaisesRegex(AdbError, "not connected"):
            remote.current_device()
        self.assertEqual(remote.reconnect(), "127.0.0.1:15555")
        self.assertEqual(remote.current_device(), "127.0.0.1:15555")
        self.assertIn(("connect", "127.0.0.1:15555"), self.fake.calls)
        self.fake.connection_output = b"failed to connect: hidden-secret"
        with self.assertRaisesRegex(AdbError, "connection failed") as caught:
            remote.reconnect()
        self.assertNotIn("hidden-secret", str(caught.exception))
        self.assertEqual(AdbClient(connect_target="[::1]").connect_target, "[::1]:5555")
        for target in ("-x", "host:0", "host:65536", "user:pass@host", "https://host", "host; id"):
            with self.subTest(target=target), self.assertRaises(AdbError):
                AdbClient(connect_target=target)

    def test_subprocess_failure_never_includes_raw_output(self) -> None:
        with patch("lap_auto.adb.subprocess.run", return_value=subprocess.CompletedProcess([], 1, b"secret-out", b"secret-err")):
            with self.assertRaisesRegex(AdbError, "exit status 1") as caught:
                self.client.list_devices()
            self.assertNotIn("secret", str(caught.exception))
        with patch("lap_auto.adb.subprocess.run", side_effect=subprocess.TimeoutExpired(["secret-args"], 15)):
            with self.assertRaisesRegex(AdbError, "timed out") as caught:
                self.client.list_devices()
            self.assertNotIn("secret", str(caught.exception))
        with patch("lap_auto.adb.subprocess.run", side_effect=FileNotFoundError("secret-path")):
            with self.assertRaisesRegex(AdbError, "executable not found"):
                self.client.list_devices()
        for timeout in (0, -1, float("nan"), float("inf"), True):
            with self.subTest(timeout=timeout), self.assertRaises(AdbError):
                AdbClient(timeout=timeout)

    def test_device_operations_are_serialized(self) -> None:
        self.fake.delay = 0.02
        barrier = threading.Barrier(2)
        errors = []

        def run(x: int) -> None:
            try:
                barrier.wait(timeout=1)
                self.client.tap(x, 2)
            except BaseException as exc:
                errors.append(exc)

        threads = [threading.Thread(target=run, args=(x,)) for x in (10, 20)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join(timeout=2)
            self.assertFalse(thread.is_alive())
        self.assertEqual(errors, [])
        self.assertEqual([call[-2] if "tap" in call else call[-1] for call in self.fake.calls[0:2]], ["devices", "size"])
        self.assertEqual(self.fake.calls[2][:5], ("-s", "emulator-5554", "shell", "input", "tap"))
        self.assertEqual(self.fake.calls[3], ("devices",))
        self.assertEqual(self.fake.calls[4][-2:], ("wm", "size"))
        self.assertEqual(self.fake.calls[5][:5], ("-s", "emulator-5554", "shell", "input", "tap"))
        self.assertEqual({self.fake.calls[2][-2], self.fake.calls[5][-2]}, {"10", "20"})


if __name__ == "__main__":
    unittest.main()
