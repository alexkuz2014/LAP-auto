"""ADB adapter tests. No adb executable, emulator or live device is used."""

from __future__ import annotations

import dataclasses
import os
import struct
import subprocess
import sys
import threading
import time
import unittest
from unittest.mock import MagicMock, patch, call
import zlib

from lap_auto.adb import AdbClient, AdbError, Device


def _png(width: int = 480, height: int = 854) -> bytes:
    def chunk(name: bytes, content: bytes) -> bytes:
        return struct.pack(">I", len(content)) + name + content + struct.pack(">I", zlib.crc32(name + content))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress((b"\x00" * (1 + width * 3)) * height))
        + chunk(b"IEND", b"")
    )


class FakeAdb:
    def __init__(self) -> None:
        self.devices = {"emulator-5554": "device"}
        self.calls: list[tuple[str, ...]] = []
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
                time.sleep(self.delay)
                raw = self.png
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
            AdbClient().current_device()
        self.assertEqual(self.client.current_device(), "emulator-5554")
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

    def test_automatic_selection_pins_device(self) -> None:
        self.assertEqual(self.client.current_device(), "emulator-5554")
        self.fake.devices = {"emulator-5556": "device"}
        with self.assertRaisesRegex(AdbError, "not connected"):
            self.client.tap(0, 0)
        self.assertFalse(any("tap" in command for command in self.fake.calls))
        self.client.select("emulator-5556")
        self.client.tap(0, 0)
        self.assertIn(("-s", "emulator-5556", "shell", "input", "tap", "0", "0"), self.fake.calls)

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

    def test_touch_commands_and_screenshot_bounds(self) -> None:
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

    def test_touch_uses_fresh_rotated_display_dimensions(self) -> None:
        self.client.tap(479, 853)
        self.fake.png = _png(854, 480)
        self.client.tap(853, 479)
        self.client.swipe(700, 10, 853, 479, 100)
        with self.assertRaisesRegex(AdbError, "outside"):
            self.client.tap(479, 853)
        with self.assertRaisesRegex(AdbError, "outside"):
            self.client.swipe(1, 1, 854, 10, 100)
        self.assertFalse(any("wm" in command for command in self.fake.calls))
        self.assertEqual(sum("screencap" in command for command in self.fake.calls), 5)
        self.assertEqual(sum("tap" in command for command in self.fake.calls), 2)
        self.assertEqual(sum("swipe" in command for command in self.fake.calls), 1)

    def test_touch_fail_closed_without_usable_screenshot(self) -> None:
        self.fake.png = b"unexpected response: hidden-secret"
        with self.assertRaisesRegex(AdbError, "verify screen bounds") as caught:
            self.client.tap(1, 1)
        self.assertNotIn("hidden-secret", str(caught.exception))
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

    def test_frozen_linux_child_library_path_without_parent_mutation(self) -> None:
        original = {"LD_LIBRARY_PATH": "/tmp/bundled:/original", "LD_LIBRARY_PATH_ORIG": "/original", "PATH": "/system", "BOT_TOKEN": "fake-secret", "ALLOWED_USER_IDS": "fake-ids"}
        with patch.object(sys, "frozen", True, create=True), patch.object(sys, "_MEIPASS", "/tmp/bundled", create=True), patch.object(sys, "platform", "linux"), patch.dict(os.environ, original, clear=True), patch("lap_auto.adb.subprocess.run", side_effect=self.fake) as run:
            self.client.list_devices()
            child_env = run.call_args.kwargs["env"]
            self.assertEqual(child_env["LD_LIBRARY_PATH"], "/original")
            self.assertNotIn("BOT_TOKEN", child_env)
            self.assertNotIn("ALLOWED_USER_IDS", child_env)
            self.assertEqual(dict(os.environ), original)
            del os.environ["LD_LIBRARY_PATH_ORIG"]
            self.client.list_devices()
            self.assertNotIn("LD_LIBRARY_PATH", run.call_args.kwargs["env"])
            self.assertEqual(os.environ["LD_LIBRARY_PATH"], original["LD_LIBRARY_PATH"])
        source = {"LD_LIBRARY_PATH": "/system", "PATH": "/bin", "BOT_TOKEN": "fake-secret", "allowed_user_ids": "fake-ids"}
        with patch.object(sys, "frozen", False, create=True), patch.dict(os.environ, source, clear=True), patch("lap_auto.adb.subprocess.run", side_effect=self.fake) as run:
            self.client.list_devices()
            self.assertEqual(run.call_args.kwargs["env"], {"LD_LIBRARY_PATH": "/system", "PATH": "/bin"})
            # os.environ keys are normalized on Windows; compare casefolded.
            self.assertEqual({key.upper(): value for key, value in os.environ.items()}, {key.upper(): value for key, value in source.items()})

    def test_frozen_windows_restores_dll_directory_before_wait(self) -> None:
        bundle = r"C:\bundle"
        events = []
        process = MagicMock()
        process.returncode = 0

        def set_directory(directory):
            events.append(("dll", directory))

        def spawn(*args, **kwargs):
            events.append(("spawn", kwargs.get("shell")))
            self.assertNotIn("BOT_TOKEN", kwargs["env"])
            self.assertNotIn("ALLOWED_USER_IDS", kwargs["env"])
            self.assertEqual(kwargs["env"]["PATH"], r"C:\system")
            return process

        def communicate(*args, **kwargs):
            events.append(("communicate", kwargs.get("timeout")))
            return (b"List of devices attached\nemulator-5554\tdevice\n", b"")

        process.communicate.side_effect = communicate
        original = {"PATH": r"C:\system", "BOT_TOKEN": "fake-secret", "ALLOWED_USER_IDS": "fake-ids"}
        with patch.object(sys, "frozen", True, create=True), patch.object(sys, "_MEIPASS", bundle, create=True), patch.object(sys, "platform", "win32"), patch.dict(os.environ, original, clear=True), patch("lap_auto.adb._set_windows_dll_directory", side_effect=set_directory), patch("lap_auto.adb.subprocess.Popen", side_effect=spawn):
            self.assertEqual(self.client.list_devices(), [Device("emulator-5554", "device")])
            self.assertEqual(dict(os.environ), original)
        self.assertEqual(events, [("dll", None), ("spawn", False), ("dll", bundle), ("communicate", 15.0)])

    def test_frozen_windows_restores_on_spawn_error_and_sanitizes_timeout(self) -> None:
        bundle = r"C:\bundle"
        with patch.object(sys, "frozen", True, create=True), patch.object(sys, "_MEIPASS", bundle, create=True), patch.object(sys, "platform", "win32"), patch("lap_auto.adb._set_windows_dll_directory") as setter, patch("lap_auto.adb.subprocess.Popen", side_effect=FileNotFoundError("hidden-secret")):
            with self.assertRaisesRegex(AdbError, "executable not found") as caught:
                self.client.list_devices()
            self.assertNotIn("hidden-secret", str(caught.exception))
            self.assertEqual(setter.call_args_list, [call(None), call(bundle)])
        process = MagicMock()
        process.communicate.side_effect = [subprocess.TimeoutExpired(["hidden-secret"], 15), (b"", b"")]
        with patch.object(sys, "frozen", True, create=True), patch.object(sys, "_MEIPASS", bundle, create=True), patch.object(sys, "platform", "win32"), patch("lap_auto.adb._set_windows_dll_directory") as setter, patch("lap_auto.adb.subprocess.Popen", return_value=process):
            with self.assertRaisesRegex(AdbError, "timed out") as caught:
                self.client.list_devices()
            self.assertNotIn("hidden-secret", str(caught.exception))
            self.assertEqual(setter.call_args_list, [call(None), call(bundle)])
            process.kill.assert_called_once()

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
        self.assertEqual(self.fake.calls[0], ("devices",))
        self.assertEqual(self.fake.calls[1][-3:], ("exec-out", "screencap", "-p"))
        self.assertEqual(self.fake.calls[2][:5], ("-s", "emulator-5554", "shell", "input", "tap"))
        self.assertEqual(self.fake.calls[3], ("devices",))
        self.assertEqual(self.fake.calls[4][-3:], ("exec-out", "screencap", "-p"))
        self.assertEqual(self.fake.calls[5][:5], ("-s", "emulator-5554", "shell", "input", "tap"))
        self.assertEqual({self.fake.calls[2][-2], self.fake.calls[5][-2]}, {"10", "20"})


if __name__ == "__main__":
    unittest.main()
