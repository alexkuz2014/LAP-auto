"""Absolute-import entry point for the standalone PyInstaller executable."""
import sys

from lap_auto.__main__ import main


if __name__ == "__main__":
    # Frozen Python may ignore PYTHONUTF8. Keep Russian CLI output usable in
    # Windows consoles and redirected pipes with an otherwise legacy code page.
    for stream in (sys.stdout, sys.stderr):
        if stream is not None and hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    raise SystemExit(main())
