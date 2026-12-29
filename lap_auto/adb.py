"""Small, synchronous, deliberately bounded Android Debug Bridge adapter.

The adapter never starts an emulator or sends arbitrary shell commands. A single
client serializes device selection and all operations on its transport so, for
example, screen-size validation and a subsequent tap cannot interleave with a
restart issued by another thread.
"""

from __future__ import annotations

from dataclasses import dataclass
import ipaddress
import math
import os
import re
import struct
import subprocess
import sys
import threading
import time

__all__ = ["AdbError", "Device", "AdbClient"]


class AdbError(RuntimeError):
    """An invalid request or an unavailable/failed ADB operation."""


@dataclass(frozen=True)
class Device:
    serial: str
    state: str


_SERIAL = re.compile(r"[A-Za-z0-9\[][A-Za-z0-9_.:\-\[\]]{0,255}\Z")
_PACKAGE = re.compile(r"[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+\Z")
_PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
_PNG_END = b"\x00\x00\x00\x00IEND\xaeB`\x82"
_WINDOWS_SPAWN_LOCK = threading.Lock()


def _valid_serial(serial: object) -> bool:
    return isinstance(serial, str) and _SERIAL.fullmatch(serial) is not None


def _normalise_target(target: str | None) -> str | None:
    """Allow only a network host and optional numeric port, never a URL."""
    if target is None:
        return None
    if not isinstance(target, str) or not target or len(target) > 255:
        raise AdbError("Invalid ADB connection target; use host[:port].")
    match = re.fullmatch(r"\[([0-9A-Fa-f:.]+)\](?::([0-9]+))?", target)
    if match:
        try:
            ipaddress.IPv6Address(match.group(1))
        except ValueError:
            raise AdbError("Invalid ADB IPv6 connection target.") from None
        host = f"[{match.group(1)}]"
        port = match.group(2)
    else:
        match = re.fullmatch(r"([A-Za-z0-9][A-Za-z0-9.-]*)(?::([0-9]+))?", target)
        if match is None:
            raise AdbError("Invalid ADB connection target; use host[:port].")
        host, port = match.groups()
    port_number = int(port) if port is not None else 5555
    if not 1 <= port_number <= 65535:
        raise AdbError("Invalid ADB connection port.")
    return f"{host}:{port_number}"


def _state_error(state: str | None) -> AdbError:
    if state == "unauthorized":
        return AdbError("ADB device is unauthorized. Approve USB debugging on the device.")
    if state == "offline":
        return AdbError("ADB device is offline. Reconnect it and try again.")
    if state == "no permissions":
        return AdbError("ADB has no permission to access the device.")
    if state is None:
        return AdbError("Selected ADB device is not connected.")
    return AdbError("ADB device is not in the online Android state.")


def _coordinate(value: int) -> None:
    if type(value) is not int or value < 0:  # noqa: E721 -- bool is not a coordinate
        raise AdbError("Screen coordinates must be non-negative integers.")


def _package(package: str) -> None:
    if not isinstance(package, str) or len(package) > 255 or not _PACKAGE.fullmatch(package):
        raise AdbError("Invalid Android package name.")


def _frozen_bundle() -> str | None:
    bundle = getattr(sys, "_MEIPASS", None)
    return bundle if getattr(sys, "frozen", False) and isinstance(bundle, str) and bundle else None


def _external_env() -> dict[str, str]:
    """Copy the child environment, excluding unrelated bot credentials.

    In frozen POSIX builds, also undo PyInstaller's bundled-library search
    path for the external executable. Never mutate the parent environment.
    """
    env = {
        key: value for key, value in os.environ.items()
        if key.upper() not in {"BOT_TOKEN", "ALLOWED_USER_IDS"}
    }
    if _frozen_bundle() is not None and sys.platform not in {"win32", "darwin"}:
        key = "LIBPATH" if sys.platform.startswith("aix") else "LD_LIBRARY_PATH"
        if key + "_ORIG" in env:
            env[key] = env[key + "_ORIG"]
        else:
            env.pop(key, None)
    return env


def _set_windows_dll_directory(directory: str | None) -> None:
    # Windows inherits the parent's SetDllDirectoryW value on process creation.
    # Imported only on the frozen Windows path; no effect on Linux/source tests.
    import ctypes
    from ctypes import wintypes

    setter = ctypes.WinDLL("kernel32", use_last_error=True).SetDllDirectoryW
    setter.argtypes = [wintypes.LPCWSTR]
    setter.restype = wintypes.BOOL
    if not setter(directory):
        raise OSError("Could not adjust Windows DLL search path.")


def _run_frozen_windows(argv: list[str], timeout: float, bundle: str) -> subprocess.CompletedProcess:
    """Restore the PyInstaller DLL directory immediately after child creation."""
    process = None
    with _WINDOWS_SPAWN_LOCK:
        _set_windows_dll_directory(None)
        try:
            process = subprocess.Popen(
                argv,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                stdin=subprocess.DEVNULL,
                shell=False,
                env=_external_env(),
            )
        finally:
            try:
                _set_windows_dll_directory(bundle)
            except OSError:
                if process is not None:
                    with process:
                        process.kill()
                        process.communicate()
                raise
    # The application's DLL search is restored before waiting for ADB.
    assert process is not None
    with process:
        try:
            stdout, stderr = process.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            process.kill()
            process.communicate()
            raise
        except BaseException:
            process.kill()
            raise
        return subprocess.CompletedProcess(argv, process.returncode, stdout, stderr)


class AdbClient:
    """ADB transport with explicit or unambiguous single-device selection.

    ``select`` pins a particular serial; it never silently changes to another
    device. Without a pin, the first unambiguous single online device is pinned.
    ``reconnect`` returns the verified serial and pins the recovered transport.
    ``status`` returns ADB's ``device`` state, or raises :class:`AdbError`.
    """

    def __init__(
        self,
        adb_path: str = "adb",
        timeout: float = 15.0,
        connect_target: str | None = None,
        serial: str | None = None,
    ) -> None:
        if not isinstance(adb_path, str) or not adb_path or "\0" in adb_path:
            raise AdbError("Invalid ADB executable path.")
        if (
            type(timeout) not in (int, float)
            or not math.isfinite(timeout)
            or timeout <= 0
        ):
            raise AdbError("ADB timeout must be a positive finite number.")
        self.adb_path = adb_path
        self.timeout = float(timeout)
        self.connect_target = _normalise_target(connect_target)
        if serial is not None and not _valid_serial(serial):
            raise AdbError("Invalid ADB device serial.")
        # An explicit target is a pin, not a startup connectivity assertion.
        self._selected: str | None = serial or self.connect_target
        self._last_seen: str | None = None
        self._lock = threading.RLock()

    def _run(self, label: str, *args: str) -> bytes:
        """Execute a fixed, validated command, without relaying raw ADB output."""
        try:
            argv = [self.adb_path, *args]
            bundle = _frozen_bundle()
            if sys.platform == "win32" and bundle is not None:
                completed = _run_frozen_windows(argv, self.timeout, bundle)
            else:
                completed = subprocess.run(
                    argv,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    stdin=subprocess.DEVNULL,
                    timeout=self.timeout,
                    check=False,
                    shell=False,
                    env=_external_env(),
                )
        except subprocess.TimeoutExpired:
            raise AdbError(f"ADB {label} timed out.") from None
        except FileNotFoundError:
            raise AdbError("ADB executable not found.") from None
        except (OSError, ValueError):
            raise AdbError(f"Could not run ADB {label}.") from None
        if completed.returncode != 0:
            output = (completed.stderr or b"") + (completed.stdout or b"")
            lowered = output.lower()
            if b"unauthorized" in lowered:
                raise _state_error("unauthorized")
            if b"device offline" in lowered:
                raise _state_error("offline")
            if b"no permissions" in lowered:
                raise _state_error("no permissions")
            raise AdbError(f"ADB {label} failed (exit status {completed.returncode}).")
        return completed.stdout or b""

    def _on(self, serial: str, label: str, *args: str) -> bytes:
        if not _valid_serial(serial):
            raise AdbError("Invalid ADB device serial.")
        return self._run(label, "-s", serial, *args)

    def list_devices(self) -> list[Device]:
        with self._lock:
            raw = self._run("device listing", "devices")
            devices: list[Device] = []
            header = False
            for row in raw.decode("utf-8", errors="replace").splitlines():
                if row.strip() == "List of devices attached":
                    header = True
                    continue
                if not header or not row.strip() or row.lstrip().startswith("*"):
                    continue
                parts = row.split(maxsplit=1)
                if len(parts) != 2 or not _valid_serial(parts[0]):
                    continue
                state = parts[1].strip()
                if state.startswith("no permissions"):
                    state = "no permissions"
                else:
                    state = state.split(maxsplit=1)[0]
                devices.append(Device(parts[0], state))
            if not header:
                raise AdbError("ADB returned an invalid device list.")
            return devices

    def select(self, serial: str) -> None:
        if not _valid_serial(serial):
            raise AdbError("Invalid ADB device serial.")
        with self._lock:
            state = next((device.state for device in self.list_devices() if device.serial == serial), None)
            if state != "device":
                raise _state_error(state)
            self._selected = self._last_seen = serial

    def current_device(self) -> str:
        with self._lock:
            devices = self.list_devices()
            if self._selected is not None:
                state = next((device.state for device in devices if device.serial == self._selected), None)
                if state != "device":
                    raise _state_error(state)
                self._last_seen = self._selected
                return self._selected
            online = [device.serial for device in devices if device.state == "device"]
            if len(online) == 1:
                self._selected = self._last_seen = online[0]
                return online[0]
            if len(online) > 1:
                raise AdbError("More than one ADB device is online; select a device first.")
            if len(devices) == 1:
                raise _state_error(devices[0].state)
            raise AdbError("No online ADB device found.")

    def status(self) -> str:
        with self._lock:
            serial = self.current_device()
            state = self._on(serial, "status", "get-state").decode("ascii", errors="replace").strip()
            if state != "device":
                raise _state_error(state)
            return state

    def _capture(self, serial: str) -> tuple[bytes, tuple[int, int]]:
        data = self._on(serial, "screenshot", "exec-out", "screencap", "-p")
        # Reject non-PNG and incomplete output rather than saving a shell
        # error or truncated stream as an image. Avoid rewriting PNG bytes.
        if (
            len(data) < 45
            or not data.startswith(_PNG_SIGNATURE + b"\x00\x00\x00\rIHDR")
            or not data.endswith(_PNG_END)
        ):
            raise AdbError("ADB screenshot did not return a complete PNG.")
        width, height = struct.unpack(">II", data[16:24])
        if not (1 <= width <= 32768 and 1 <= height <= 32768):
            raise AdbError("ADB screenshot has invalid dimensions.")
        return data, (width, height)

    def screenshot(self) -> bytes:
        with self._lock:
            data, _ = self._capture(self.current_device())
            return data

    def _check_points(self, serial: str, *points: tuple[int, int]) -> None:
        # The screenshot describes the currently rendered orientation; `wm
        # size` can report natural portrait size even when the display is
        # rotated. Capture immediately before touch; never guess dimensions.
        try:
            _, (width, height) = self._capture(serial)
        except AdbError:
            raise AdbError("Cannot verify screen bounds; refusing to send touch input.") from None
        if any(x >= width or y >= height for x, y in points):
            raise AdbError("Screen coordinate is outside the current display bounds.")

    def tap(self, x: int, y: int) -> None:
        _coordinate(x)
        _coordinate(y)
        with self._lock:
            serial = self.current_device()
            self._check_points(serial, (x, y))
            self._on(serial, "tap", "shell", "input", "tap", str(x), str(y))

    def swipe(self, x1: int, y1: int, x2: int, y2: int, duration_ms: int) -> None:
        for coordinate in (x1, y1, x2, y2):
            _coordinate(coordinate)
        if type(duration_ms) is not int or not 1 <= duration_ms <= 10000:
            raise AdbError("Swipe duration must be an integer from 1 to 10000 milliseconds.")
        with self._lock:
            serial = self.current_device()
            self._check_points(serial, (x1, y1), (x2, y2))
            self._on(serial, "swipe", "shell", "input", "swipe", *(str(value) for value in (x1, y1, x2, y2, duration_ms)))

    def key(self, name: str) -> None:
        if not isinstance(name, str) or name.upper() not in {"BACK", "HOME"}:
            raise AdbError("Only BACK and HOME keys are supported.")
        with self._lock:
            serial = self.current_device()
            self._on(serial, "key", "shell", "input", "keyevent", f"KEYCODE_{name.upper()}")

    def _launch(self, serial: str, package: str) -> None:
        # Package-restricted launcher intent, no random monkey events.
        raw = self._on(
            serial,
            "app launch",
            "shell", "am", "start", "-W", "-a", "android.intent.action.MAIN",
            "-c", "android.intent.category.LAUNCHER", "-p", package,
        )
        if re.search(rb"(?im)^\s*(Error(?: type \d+)?\b|Exception\b|Status:\s*(timeout|error)\b)", raw):
            raise AdbError("Android could not launch the requested app.")

    def launch(self, package: str) -> None:
        _package(package)
        with self._lock:
            self._launch(self.current_device(), package)

    def restart(self, package: str) -> None:
        _package(package)
        with self._lock:
            serial = self.current_device()
            self._on(serial, "app stop", "shell", "am", "force-stop", package)
            self._launch(serial, package)

    def reconnect(self) -> str:
        with self._lock:
            # Never silently reconnect to a different device from the one
            # explicitly selected (or last unambiguously used).
            serial = self._selected or self._last_seen or self.connect_target
            if serial is None:
                devices = self.list_devices()
                online = [device.serial for device in devices if device.state == "device"]
                if len(online) == 1:
                    serial = online[0]
                elif len(devices) == 1:
                    if devices[0].state == "unauthorized":
                        raise _state_error("unauthorized")
                    serial = devices[0].serial
                else:
                    raise AdbError("No unambiguous ADB device to reconnect; select or configure one first.")
            if self.connect_target is not None and serial == self.connect_target:
                raw = self._run("connection", "connect", self.connect_target).lower()
                if any(marker in raw for marker in (b"unable to connect", b"cannot connect", b"failed to connect", b"connection refused", b"authentication failed")):
                    raise AdbError("ADB connection failed.")
            else:
                self._on(serial, "reconnect", "reconnect")
            for attempt in range(5):
                state = next((device.state for device in self.list_devices() if device.serial == serial), None)
                if state == "device":
                    self._selected = self._last_seen = serial
                    return serial
                if state in {"unauthorized", "no permissions"}:
                    raise _state_error(state)
                if attempt < 4:
                    time.sleep(0.25)
            raise AdbError("ADB reconnect did not restore the expected device.")
