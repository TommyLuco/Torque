#!/usr/bin/env python3
"""Torque control panel for Le Mans Ultimate."""

from __future__ import annotations

import sys
from pathlib import Path

# Allow launching from the desktop entry, Steam, or any working directory.
sys.path.insert(0, str(Path(__file__).resolve().parent))

from PySide6.QtCore import QTimer
from PySide6.QtWidgets import QApplication

from torque_gui.widgets import APP_QSS
from torque_gui.window import TorqueWindow


def main() -> int:
    smoke = "--smoke-test" in sys.argv
    if smoke:
        sys.argv.remove("--smoke-test")
    app = QApplication(sys.argv)
    app.setApplicationName("Torque")
    app.setApplicationDisplayName("Torque")
    app.setDesktopFileName("torque")
    app.setStyle("Fusion")
    app.setStyleSheet(APP_QSS)
    window = TorqueWindow()
    window.show()
    if smoke:
        QTimer.singleShot(400, app.quit)
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
