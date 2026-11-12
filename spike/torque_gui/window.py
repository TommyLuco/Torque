"""Torque main window."""

from __future__ import annotations

import os
import re
import shlex
import signal
import subprocess
import sys
import time
from pathlib import Path

from PySide6.QtCore import QProcess, QTimer, Qt
from PySide6.QtGui import QFont
from PySide6.QtWidgets import (
    QApplication,
    QComboBox,
    QDialog,
    QFileDialog,
    QFormLayout,
    QFrame,
    QGridLayout,
    QHBoxLayout,
    QInputDialog,
    QLabel,
    QMainWindow,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QScrollArea,
    QSlider,
    QVBoxLayout,
    QWidget,
)

from .settings import read_settings, write_settings
from .settings_dialog import SettingsDialog
from .system import (
    BASH,
    ENTRY_SCRIPT,
    ENSURE_SCRIPT,
    GAME_COMM,
    LogTail,
    PROXY_BIN,
    PROXY_COMM,
    PROXY_LOG,
    RESTART_LOG,
    RESTART_SCRIPT,
    ROOT,
    SESSION_ENV,
    SESSION_LOG,
    SESSION_SCRIPT,
    SIDECAR_BIN,
    SIDECAR_COMM,
    SIDECAR_LOG,
    SIDECAR_SCRIPT,
    STEAM_APP_ID,
    STEAM_LAUNCH_OPTION,
    STEAM_SETUP_SCRIPT,
    STOP_SCRIPT,
    TEST_SCRIPT,
    config_path,
    physical_event,
    pids_for,
    pids_of,
    catches_sighup,
    read_env_file,
    read_telemetry_snapshot,
    scan_procs,
    steam_launch_configured,
)
from .tuning import (
    DEFAULTS,
    RANGES,
    SLIDER_DIVISOR,
    TUNING_GROUP,
    TUNING_SPECS,
    UNIT_OF,
    clamp,
    config_to_slider,
    format_slider_input,
    format_slider_value,
    parse_slider_text,
    read_config,
    slider_bounds,
    slider_to_config,
)
from . import profiles, wheels
from .widgets import StatusPill, ValueField

STATUS_RE = re.compile(
    r"auto: steer=(-?\d+)\s+dx=(-?\d+)\s+spring=(-?\d+)\s+damper=(-?\d+)"
    r"\s+gain=([0-9.]+)\s+telem=([0-9.]+)km/h\s+accel=([0-9.]+)(\(stale\))?"
    r"\s+scrape=(\d+)\s+spin=(\d+)(?:\s+traction=(\d+))?\s+events=(\d+)"
)
EVENT_RE = re.compile(r"\b(?:SPIN|SCRAPE|TRACTION|IMPACT|COLLISION)\b")

# Live telemetry has its own fast timer. The status refresh above it scans
# /proc and tails the daemon log, so it stays at the user's slower rate.
# The sidecar publishes every 20 ms, so polling at 50 ms keeps the panel about
# 70 ms behind the wheel even when one tick is late.
LIVE_POLL_MS = 50
TELEM_FRESH_S = 0.5

# Window sizing. The dashboard is one column of full-width rows, so height is
# what decides how much of it is visible at once: the window is as tall as the
# cards need and only shrinks below that when the display cannot hold them.
# Width keeps the layout it was designed for.
PREFERRED_WIDTH = 1080
PREFERRED_HEIGHT = 880
MIN_WIDTH = 1060
MIN_HEIGHT = 620


def steer_percent(raw: float, span: tuple[int, int]) -> float:
    """ABS_X as percent of lock, using the wheel's own reported range.

    The range belongs to the device, not to the app: a G29 reports 0..65535,
    other wheels do not, and a hardcoded span makes the readout wrong on every
    wheel but one.
    """
    low, high = span
    centre = (low + high) / 2.0
    half = (high - low) / 2.0
    if half <= 0:
        return 0.0
    return (raw - centre) / half * 100.0


class TorqueWindow(QMainWindow):
    def __init__(self) -> None:
        super().__init__()
        self.setWindowTitle("Torque  ·  Le Mans Ultimate")
        self.resize(PREFERRED_WIDTH, PREFERRED_HEIGHT)
        self.setMinimumSize(MIN_WIDTH, MIN_HEIGHT)
        self._fitted = False

        # Profiles first: they decide the wheel, the identity the game sees and
        # the tuning file both daemons read. Everything below works off them.
        profiles.ensure_presets()
        self.detected_wheels = wheels.detect()
        self.wheel = wheels.preferred(self.detected_wheels)
        self.profile_slug, self.profile = profiles.resolve(self.wheel)
        try:
            profiles.materialise(self.profile)
        except OSError:
            pass
        self.config_values = read_config()
        self.steer_span = (
            self.wheel.abs_x if self.wheel and self.wheel.abs_x else (0, 65535)
        )

        self.game_pids: list[int] = []
        self.proxy_pids: list[int] = []
        self.sidecar_pids: list[int] = []
        self.telemetry: dict[str, float | bool] | None = None
        self.live_telemetry: dict | None = None
        self.telemetry_stale = True
        self.events_text = ""
        self.procs: dict[str, list[int]] = {}
        self.sidecar_tail = LogTail(SIDECAR_LOG)
        self.launch_guard_until = 0.0
        self.sidecar_proc: QProcess | None = None
        self.stop_proc: QProcess | None = None
        self.pulse_proc: QProcess | None = None
        self.restart_proc: QProcess | None = None
        self.launched_by_app = False
        self.game_seen = False
        self.external_launch = False
        self.steam_configured = steam_launch_configured()
        self.steam_banner_shown = True
        self.steam_setup_proc: QProcess | None = None
        self.auto_bridge_proc: QProcess | None = None
        self.auto_bridge_due = 0.0
        self.auto_bridge_attempted = False
        self.auto_bridge_failed = False
        self.lmu_launching = False

        self.settings = read_settings()
        self._wheels_polled = 0.0
        self._build_ui()
        self._populate_wheels()
        self._populate_profiles()
        self._load_sliders()
        self._update_profile_note()
        self._refresh()

        self.timer = QTimer(self)
        self.timer.timeout.connect(self._refresh)
        self.timer.start(int(self.settings["refresh_ms"]))

        # Reads the sidecar's 50 Hz snapshot, so the metrics follow the wheel
        # about 100 ms behind instead of waiting for the next status line and
        # the next slow refresh (1.5-2 s before this timer existed).
        self.live_timer = QTimer(self)
        self.live_timer.timeout.connect(self._poll_live_telemetry)
        self.live_timer.start(LIVE_POLL_MS)

    # ------------------------------------------------------------- geometry
    def showEvent(self, event) -> None:
        super().showEvent(event)
        # Frame insets (title bar, borders) only exist once the window manager
        # has the window, so the fit happens on the first show instead of in
        # __init__, where the frame is still zero and the bottom edge would
        # hang off the screen.
        if not self._fitted:
            self._fitted = True
            self._fit_to_screen()
            # X11 only reports the title-bar height once the window has been
            # mapped, so fit again on the next event-loop turn with the real
            # frame; without it the bottom edge sits one title bar too low.
            QTimer.singleShot(0, self._settle_geometry)

    def _settle_geometry(self) -> None:
        if self.isVisible():
            self._fit_to_screen()

    def _content_height(self) -> int:
        """Window height that shows every card, with no slack in the scroll area.

        Measured from the body's own size hint plus the window chrome, so it
        follows the cards, the wrapped hints and the folded sections instead of
        a number that goes stale as soon as a card changes.
        """
        layout = self.centralWidget().layout()
        if layout is not None:
            layout.activate()
        scroll = getattr(self, "body_scroll", None)
        content = getattr(self, "body_widget", None)
        if scroll is None or content is None or scroll.viewport().height() <= 0:
            return PREFERRED_HEIGHT
        chrome = self.height() - scroll.viewport().height()
        return chrome + content.sizeHint().height()

    def _fit_to_screen(self) -> None:
        """Open tall enough for the whole dashboard, shrinking only when it must.

        A fixed height is wrong in both directions: too short hides the bottom
        cards, and taller than the content leaves a band of empty window under
        them. The cards decide the height, measured at the width the window
        will actually have, and the display only caps it. A screen shorter than
        that wins, because the body scrolls; a window that overflows would put
        its bottom edge out of reach.
        """
        screen = self.screen() or QApplication.primaryScreen()
        if screen is None:
            return
        available = screen.availableGeometry()
        frame = self.frameGeometry()
        client = self.geometry()
        inset_x = max(0, frame.width() - client.width())
        inset_y = max(0, frame.height() - client.height())
        room_w = max(1, available.width() - inset_x)
        room_h = max(1, available.height() - inset_y)

        if self.minimumWidth() > room_w:
            self.setMinimumWidth(room_w)
        if self.minimumHeight() > room_h:
            self.setMinimumHeight(room_h)

        width = min(PREFERRED_WIDTH, room_w)
        # Measure at the final width: the wrapped hints and the tuning grid
        # change height with it.
        self.resize(width, PREFERRED_HEIGHT)
        needed = self._content_height()
        height = max(min(needed, room_h), min(self.minimumHeight(), room_h))
        self.resize(width, height)
        # Pinned to the top of the free area so the window keeps its title bar
        # on screen and its bottom edge just above the panel.
        x = available.x() + max(0, (available.width() - (width + inset_x)) // 2)
        self.move(x, available.y())

    # ------------------------------------------------------------------ UI
    def _build_ui(self) -> None:
        root = QWidget()
        root.setObjectName("root")
        self.setCentralWidget(root)
        outer = QVBoxLayout(root)
        outer.setContentsMargins(26, 18, 26, 18)
        outer.setSpacing(12)

        header = QHBoxLayout()
        header.setSpacing(14)

        brand = QWidget()
        brand_layout = QVBoxLayout(brand)
        brand_layout.setContentsMargins(0, 0, 0, 0)
        brand_layout.setSpacing(5)
        # Identity on one line and the status pills on the next, so the masthead
        # costs two rows: the pills sit on the same band as the action buttons.
        identity = QHBoxLayout()
        identity.setContentsMargins(0, 0, 0, 0)
        identity.setSpacing(12)
        title = QLabel("Torque LAB")
        title.setObjectName("appTitle")
        self.subtitle = QLabel(self._subtitle_text())
        self.subtitle.setObjectName("appSub")
        identity.addWidget(title, 0, Qt.AlignmentFlag.AlignVCenter)
        identity.addWidget(self.subtitle, 0, Qt.AlignmentFlag.AlignVCenter)
        identity.addStretch(1)
        brand_layout.addLayout(identity)

        pills = QWidget()
        pills_layout = QHBoxLayout(pills)
        pills_layout.setContentsMargins(0, 0, 0, 0)
        pills_layout.setSpacing(8)
        self.game_pill = StatusPill("GAME OFFLINE")
        self.bridge_pill = StatusPill("BRIDGE OFFLINE")
        self.steam_pill = StatusPill("AUTO-START")
        pills_layout.addWidget(self.game_pill)
        pills_layout.addWidget(self.bridge_pill)
        pills_layout.addWidget(self.steam_pill)
        pills_layout.addStretch(1)
        brand_layout.addWidget(pills)

        header.addWidget(brand, 1)

        self.launch_btn = QPushButton("Launch LMU")
        self.launch_btn.setObjectName("primary")
        self.launch_btn.setMinimumWidth(170)
        self.launch_btn.setFixedHeight(38)
        self.launch_btn.setToolTip(
            "Start LMU through Steam with the Torque bridge attached."
        )
        self.launch_btn.clicked.connect(self._launch)
        header.addWidget(self.launch_btn, 0, Qt.AlignmentFlag.AlignBottom)

        self.stop_btn = QPushButton("Stop all")
        self.stop_btn.setObjectName("danger")
        self.stop_btn.setMinimumWidth(105)
        self.stop_btn.setFixedHeight(38)
        self.stop_btn.clicked.connect(self._stop_all)
        header.addWidget(self.stop_btn, 0, Qt.AlignmentFlag.AlignBottom)

        self.invert_btn = QPushButton("Invert Torque: On")
        self.invert_btn.setObjectName("secondary")
        self.invert_btn.setCheckable(True)
        self.invert_btn.setMinimumWidth(145)
        self.invert_btn.setFixedHeight(38)
        self.invert_btn.setToolTip(
            "Flip the bridge's force direction live. Saves INVERT to the tuning "
            "file and signals both daemons; LMU's own profile is unchanged."
        )
        self.invert_btn.toggled.connect(self._invert_toggled)
        header.addWidget(self.invert_btn, 0, Qt.AlignmentFlag.AlignBottom)

        self.settings_btn = QPushButton("Settings")
        self.settings_btn.setObjectName("secondary")
        self.settings_btn.setMinimumWidth(104)
        self.settings_btn.setFixedHeight(38)
        self.settings_btn.setToolTip(
            "App behaviour: refresh rate, auto-start, event log and "
            "confirmations."
        )
        self.settings_btn.clicked.connect(self._open_settings)
        header.addWidget(self.settings_btn, 0, Qt.AlignmentFlag.AlignBottom)

        outer.addLayout(header)

        # The primary way to use the bridge is a normal Steam Play launch.
        # Keep that model visible instead of hiding it behind a setup dialog,
        # but as a single strip: label, message and status share one line.
        self.steam_banner = banner = QFrame()
        banner.setObjectName("launchBanner")
        banner_layout = QHBoxLayout(banner)
        banner_layout.setContentsMargins(16, 6, 10, 6)
        banner_layout.setSpacing(10)
        self.steam_title = QLabel("STEAM LAUNCH")
        self.steam_title.setObjectName("launchTitle")
        self.steam_text = QLabel(
            "Start LMU from Steam. The bridge starts with it."
        )
        self.steam_text.setObjectName("launchText")
        self.steam_status = QLabel("Steam launch option: not configured")
        self.steam_status.setObjectName("hint")
        self.steam_btn = QPushButton("Set up Steam")
        self.steam_btn.setObjectName("secondary")
        self.steam_btn.setMinimumWidth(140)
        self.steam_btn.setFixedHeight(32)
        self.steam_btn.setToolTip(
            "Install the one-time Steam launch option. Steam starts the bridge "
            "without opening Torque."
        )
        self.steam_btn.clicked.connect(self._steam_setup)
        banner_layout.addWidget(
            self.steam_title, 0, Qt.AlignmentFlag.AlignVCenter
        )
        banner_layout.addWidget(
            self.steam_text, 0, Qt.AlignmentFlag.AlignVCenter
        )
        banner_layout.addWidget(
            self.steam_status, 0, Qt.AlignmentFlag.AlignVCenter
        )
        banner_layout.addStretch(1)
        banner_layout.addWidget(
            self.steam_btn, 0, Qt.AlignmentFlag.AlignVCenter
        )
        outer.addWidget(banner)


        # Everything below the banner is one column of full-width rows, so the
        # tuning panel can use the whole window instead of a narrow side column.
        body = QVBoxLayout()
        body.setSpacing(12)

        # Session state: a one-line summary that opens the full table on demand.
        session_card, session_body_layout = self._make_fold_card(
            "session", "SESSION"
        )
        grid = QGridLayout()
        grid.setContentsMargins(0, 2, 0, 0)
        grid.setHorizontalSpacing(18)
        grid.setVerticalSpacing(9)
        grid.setColumnStretch(1, 1)
        self.session_values: dict[str, QLabel] = {}
        for row, (key, label) in enumerate(
            [
                ("game", "LMU game"),
                ("bridge", "Torque bridge"),
                ("virtual", "Virtual wheel"),
                ("physical", "Physical wheel"),
                ("telemetry", "Telemetry"),
            ]
        ):
            name = QLabel(label)
            name.setObjectName("muted")
            value = QLabel("—")
            value.setObjectName("value")
            value.setAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
            self.session_values[key] = value
            grid.addWidget(name, row, 0)
            grid.addWidget(value, row, 1)
        session_body_layout.addLayout(grid)
        self.session_hint = QLabel("Waiting for LMU or the Torque bridge.")
        self.session_hint.setObjectName("hint")
        self.session_hint.setWordWrap(True)
        session_body_layout.addWidget(self.session_hint)

        # Live telemetry
        live_card, live_layout = self._make_card(
            "LIVE TELEMETRY", "Read from the LMU shared-memory feed"
        )
        metrics = QHBoxLayout()
        metrics.setContentsMargins(0, 2, 0, 0)
        metrics.setSpacing(24)
        self.metric_values: dict[str, QLabel] = {}
        for key, label, unit in [
            ("speed", "Speed", "km/h"),
            ("accel", "Accel", "m/s²"),
            ("steer", "Steering", "% lock"),
        ]:
            box = QVBoxLayout()
            box.setSpacing(0)
            value = QLabel("—")
            value.setObjectName("metric")
            caption = QLabel(unit.upper())
            caption.setObjectName("unit")
            self.metric_values[key] = value
            box.addWidget(value)
            box.addWidget(caption)
            metrics.addLayout(box)
        metrics.addStretch(1)
        live_layout.addLayout(metrics)

        # Recent Torque events: folded like the session card, so the log only
        # costs vertical space while it is open.
        events_card, events_body_layout = self._make_fold_card(
            "events", "RECENT Torque EVENTS"
        )
        self.event_log = QPlainTextEdit()
        self.event_log.setReadOnly(True)
        self.event_log.setMaximumBlockCount(250)
        self.event_log.setPlaceholderText(
            "No Torque events yet. Drive or use the pulse test."
        )
        self.event_log.setFont(QFont("DejaVu Sans Mono"))
        self.event_log.setMinimumHeight(170)
        events_body_layout.addWidget(self.event_log)

        # Wheel and profile: two full entries, not a dialog. They are the first
        # decision about a setup, so they sit above the levers that fine-tune
        # it; changing either one rewrites the profile's tuning file.
        wheel_card = QFrame()
        wheel_card.setObjectName("card")
        wheel_layout = QVBoxLayout(wheel_card)
        wheel_layout.setContentsMargins(18, 12, 18, 12)
        wheel_layout.setSpacing(8)

        wheel_top = QHBoxLayout()
        wheel_top.setContentsMargins(0, 0, 0, 0)
        wheel_top.setSpacing(10)
        wheel_heading = QLabel("WHEEL & PROFILE")
        wheel_heading.setObjectName("section")
        self.load_profile_btn = QPushButton("Load profile")
        self.load_profile_btn.setObjectName("secondary")
        self.load_profile_btn.setMinimumHeight(28)
        self.load_profile_btn.setToolTip(
            "Load a profile from a .json file and make it the active one."
        )
        self.load_profile_btn.clicked.connect(self._load_profile)
        self.save_profile_btn = QPushButton("Save profile")
        self.save_profile_btn.setObjectName("secondary")
        self.save_profile_btn.setMinimumHeight(28)
        self.save_profile_btn.setToolTip(
            "Keep the current tuning under a name of your own."
        )
        self.save_profile_btn.clicked.connect(self._save_profile)
        self.export_profile_btn = QPushButton("Export profile")
        self.export_profile_btn.setObjectName("secondary")
        self.export_profile_btn.setMinimumHeight(28)
        self.export_profile_btn.setToolTip(
            "Write the active profile to a .json file you can move or share."
        )
        self.export_profile_btn.clicked.connect(self._export_profile)
        wheel_top.addWidget(wheel_heading, 0, Qt.AlignmentFlag.AlignVCenter)
        wheel_top.addStretch(1)
        wheel_top.addWidget(
            self.load_profile_btn, 0, Qt.AlignmentFlag.AlignVCenter
        )
        wheel_top.addWidget(
            self.save_profile_btn, 0, Qt.AlignmentFlag.AlignVCenter
        )
        wheel_top.addWidget(
            self.export_profile_btn, 0, Qt.AlignmentFlag.AlignVCenter
        )
        wheel_layout.addLayout(wheel_top)

        entries = QHBoxLayout()
        entries.setContentsMargins(0, 0, 0, 0)
        entries.setSpacing(18)
        wheel_form = QFormLayout()
        wheel_form.setContentsMargins(0, 0, 0, 0)
        wheel_form.setHorizontalSpacing(12)
        wheel_label = QLabel("Wheel")
        wheel_label.setObjectName("muted")
        self.wheel_combo = QComboBox()
        self.wheel_combo.setMinimumWidth(320)
        self.wheel_combo.currentIndexChanged.connect(self._wheel_changed)
        wheel_form.addRow(wheel_label, self.wheel_combo)
        profile_form = QFormLayout()
        profile_form.setContentsMargins(0, 0, 0, 0)
        profile_form.setHorizontalSpacing(12)
        profile_label = QLabel("Profile")
        profile_label.setObjectName("muted")
        self.profile_combo = QComboBox()
        self.profile_combo.setMinimumWidth(260)
        self.profile_combo.currentIndexChanged.connect(self._profile_changed)
        profile_form.addRow(profile_label, self.profile_combo)
        entries.addLayout(wheel_form, 3)
        entries.addLayout(profile_form, 2)
        wheel_layout.addLayout(entries)

        self.profile_note = QLabel("")
        self.profile_note.setObjectName("hint")
        self.profile_note.setWordWrap(True)
        wheel_layout.addWidget(self.profile_note)

        # Tuning: full width, sections side by side in two bands, so every
        # slider is on screen at once instead of in one tall scrolling column.
        tune_card = QFrame()
        tune_card.setObjectName("card")
        tune_layout = QVBoxLayout(tune_card)
        tune_layout.setContentsMargins(18, 12, 18, 12)
        tune_layout.setSpacing(8)
        tune_top = QHBoxLayout()
        tune_top.setContentsMargins(0, 0, 0, 0)
        tune_top.setSpacing(14)
        tune_heading = QLabel("TUNING")
        tune_heading.setObjectName("section")
        self.tune_hint = QLabel("Every slider applies live; nothing restarts.")
        self.tune_hint.setObjectName("hint")
        self.tune_hint.setToolTip(
            "Every slider applies live: the button saves the file and signals "
            "both daemons, so nothing restarts and LMU keeps running."
        )
        self.apply_btn = QPushButton("Apply")
        self.apply_btn.setObjectName("secondary")
        self.apply_btn.setMinimumHeight(30)
        self.apply_btn.setMinimumWidth(120)
        self.apply_btn.clicked.connect(self._apply_settings)
        tune_top.addWidget(tune_heading, 0, Qt.AlignmentFlag.AlignVCenter)
        tune_top.addWidget(self.tune_hint, 1, Qt.AlignmentFlag.AlignVCenter)
        tune_top.addWidget(self.apply_btn, 0, Qt.AlignmentFlag.AlignVCenter)
        tune_layout.addLayout(tune_top)

        self.sliders: dict[str, QSlider] = {}
        self.slider_values: dict[str, QLabel] = {}
        grouped: dict[str, list[tuple[str, str, int]]] = {}
        for key, label, step in TUNING_SPECS:
            grouped.setdefault(TUNING_GROUP.get(key, "MASTER"), []).append(
                (key, label, step)
            )
        # Two bands of sections; the span is how many slider columns a section
        # gets, chosen so no band is much taller than the other.
        bands: list[tuple[tuple[str, int], ...]] = [
            (("MASTER", 2), ("AUTO-CENTER", 1), ("IMPACT", 1)),
            (("KERB / RUMBLE", 2), ("SLIDE / SPIN", 2)),
        ]
        placed = {section for band in bands for section, _span in band}
        leftover = tuple((section, 1) for section in grouped if section not in placed)
        if leftover:
            bands.append(leftover)
        tune_grid = QGridLayout()
        tune_grid.setContentsMargins(0, 0, 0, 0)
        tune_grid.setHorizontalSpacing(18)
        tune_grid.setVerticalSpacing(10)
        columns = 0
        for band_index, band in enumerate(bands):
            column = 0
            for section, span in band:
                block = self._make_tune_group(
                    section, grouped.get(section, []), span
                )
                tune_grid.addWidget(block, band_index, column, 1, span)
                column += span
            columns = max(columns, column)
        for column in range(columns):
            tune_grid.setColumnStretch(column, 1)
        tune_layout.addLayout(tune_grid)

        self.tune_note = QLabel("")
        self.tune_note.setObjectName("note")
        self.tune_note.setWordWrap(True)
        self.tune_note.setVisible(False)
        tune_layout.addWidget(self.tune_note)

        # Restart helpers: the bridge, this app, the game, or the whole session.
        restart_card, restart_layout = self._make_card(
            "RESTART", "Rebuild the bridge, this app or the game session"
        )
        restart_grid = QGridLayout()
        restart_grid.setSpacing(8)
        self.restart_bridge_btn = QPushButton("Bridge")
        self.restart_bridge_btn.setObjectName("secondary")
        self.restart_bridge_btn.setToolTip(
            "Restart the proxy and the auto-center sidecar with the saved tuning."
        )
        self.restart_bridge_btn.clicked.connect(self._restart_bridge)
        self.restart_app_btn = QPushButton("Torque")
        self.restart_app_btn.setObjectName("secondary")
        self.restart_app_btn.setToolTip("Close this window and reopen it.")
        self.restart_app_btn.clicked.connect(self._restart_app)
        self.restart_lmu_btn = QPushButton("LMU")
        self.restart_lmu_btn.setObjectName("secondary")
        self.restart_lmu_btn.setToolTip(
            "Quit LMU and cold-start it again through the bridge."
        )
        self.restart_lmu_btn.clicked.connect(self._restart_lmu)
        self.restart_all_btn = QPushButton("Everything")
        self.restart_all_btn.setObjectName("danger")
        self.restart_all_btn.setToolTip(
            "Restart LMU and the bridge, then reopen Torque."
        )
        self.restart_all_btn.clicked.connect(self._restart_everything)
        for _index, _button in enumerate(
            (
                self.restart_bridge_btn,
                self.restart_app_btn,
                self.restart_lmu_btn,
                self.restart_all_btn,
            )
        ):
            _button.setMinimumHeight(34)
            restart_grid.addWidget(_button, _index // 2, _index % 2)
        restart_layout.addLayout(restart_grid)

        # Output test
        test_card, test_layout = self._make_card(
            "OUTPUT TEST", "Quick check without driving"
        )
        test_hint = QLabel("Hold the rim; sends a 1.2 second constant force.")
        test_hint.setObjectName("hint")
        test_hint.setWordWrap(True)
        test_layout.addWidget(test_hint)
        self.pulse_btn = QPushButton("Pulse wheel")
        self.pulse_btn.setObjectName("secondary")
        self.pulse_btn.setMinimumHeight(38)
        self.pulse_btn.clicked.connect(self._pulse)
        test_layout.addWidget(self.pulse_btn)

        # Wheel and profile, then the levers, then the two folded cards side by
        # side and the live readouts with maintenance underneath.
        body.addWidget(wheel_card)
        body.addWidget(tune_card)
        readouts = QHBoxLayout()
        readouts.setSpacing(12)
        readouts.addWidget(session_card, 1, Qt.AlignmentFlag.AlignTop)
        readouts.addWidget(events_card, 1, Qt.AlignmentFlag.AlignTop)
        body.addLayout(readouts)
        actions = QHBoxLayout()
        actions.setSpacing(12)
        actions.addWidget(live_card, 2, Qt.AlignmentFlag.AlignTop)
        actions.addWidget(restart_card, 2, Qt.AlignmentFlag.AlignTop)
        actions.addWidget(test_card, 2, Qt.AlignmentFlag.AlignTop)
        body.addLayout(actions)
        body.addStretch(1)

        # Keep the dashboard intact when the window is small or not maximised:
        # the body scrolls instead of squeezing the cards into each other.
        self.body_widget = body_widget = QWidget()
        body_widget.setObjectName("root")
        body_widget.setLayout(body)
        self.body_scroll = body_scroll = QScrollArea()
        body_scroll.setWidgetResizable(True)
        body_scroll.setFrameShape(QFrame.Shape.NoFrame)
        body_scroll.setHorizontalScrollBarPolicy(
            Qt.ScrollBarPolicy.ScrollBarAlwaysOff
        )
        body_scroll.setStyleSheet(
            "QScrollArea { background: transparent; border: none; }"
            "QScrollBar:vertical { width: 8px; background: transparent; }"
            "QScrollBar::handle:vertical { background: #2f3b4d;"
            " border-radius: 4px; min-height: 24px; }"
            "QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical"
            " { height: 0; }"
        )
        body_scroll.setWidget(body_widget)
        outer.addWidget(body_scroll, 1)

    def _make_card(self, title: str, subtitle: str) -> tuple[QFrame, QVBoxLayout]:
        card = QFrame()
        card.setObjectName("card")
        layout = QVBoxLayout(card)
        layout.setContentsMargins(18, 16, 18, 16)
        layout.setSpacing(11)
        heading = QLabel(title)
        heading.setObjectName("section")
        layout.addWidget(heading)
        caption = QLabel(subtitle)
        caption.setObjectName("hint")
        layout.addWidget(caption)
        return card, layout

    def _make_fold_card(
        self, key: str, title: str
    ) -> tuple[QFrame, QVBoxLayout]:
        """A card that shows one summary line and opens its body on demand."""
        card = QFrame()
        card.setObjectName("card")
        layout = QVBoxLayout(card)
        layout.setContentsMargins(18, 12, 14, 12)
        layout.setSpacing(10)
        top = QHBoxLayout()
        top.setContentsMargins(0, 0, 0, 0)
        top.setSpacing(12)
        heading = QLabel(title)
        heading.setObjectName("section")
        summary = QLabel("—")
        summary.setObjectName("value")
        toggle = QPushButton("▸ Details")
        toggle.setObjectName("secondary")
        toggle.setCheckable(True)
        toggle.setMinimumHeight(28)
        toggle.setMinimumWidth(96)
        toggle.setCursor(Qt.CursorShape.PointingHandCursor)
        toggle.setToolTip("Expand details")
        body = QWidget()
        body_layout = QVBoxLayout(body)
        body_layout.setContentsMargins(0, 0, 0, 0)
        body_layout.setSpacing(9)
        setattr(self, f"{key}_card", card)
        setattr(self, f"{key}_summary", summary)
        setattr(self, f"{key}_toggle", toggle)
        setattr(self, f"{key}_body", body)
        toggle.toggled.connect(
            lambda expanded, k=key: self._toggle_fold(k, expanded)
        )
        top.addWidget(heading, 0, Qt.AlignmentFlag.AlignVCenter)
        top.addWidget(summary, 1, Qt.AlignmentFlag.AlignVCenter)
        top.addWidget(toggle, 0, Qt.AlignmentFlag.AlignVCenter)
        layout.addLayout(top)
        layout.addWidget(body)
        body.setVisible(False)
        return card, body_layout

    def _toggle_fold(self, key: str, expanded: bool) -> None:
        getattr(self, f"{key}_body").setVisible(expanded)
        toggle = getattr(self, f"{key}_toggle")
        toggle.setText("▾ Hide" if expanded else "▸ Details")
        toggle.setToolTip(
            "Collapse details" if expanded else "Expand details"
        )

    def _make_tune_row(self, key: str, label: str, step: int) -> QHBoxLayout:
        minimum, maximum = slider_bounds(key)
        row = QHBoxLayout()
        row.setContentsMargins(0, 0, 0, 0)
        row.setSpacing(8)
        name = QLabel(label)
        name.setObjectName("muted")
        # A fixed label column keeps the sliders aligned down each group.
        name.setFixedWidth(106)
        slider = QSlider(Qt.Orientation.Horizontal)
        slider.setRange(minimum, maximum)
        slider.setSingleStep(step)
        slider.setPageStep(max(step, (maximum - minimum) // 10))
        slider.setMinimumWidth(44)
        value = ValueField()
        value.clicked.connect(lambda k=key: self._edit_tune_value(k))
        value.submitted.connect(
            lambda text, k=key: self._commit_tune_value(k, text)
        )
        slider.valueChanged.connect(
            lambda _value, k=key: self._slider_changed(k)
        )
        self.sliders[key] = slider
        self.slider_values[key] = value
        row.addWidget(name)
        row.addWidget(slider, 1)
        row.addWidget(value)
        return row

    def _make_tune_group(
        self, section: str, rows: list[tuple[str, str, int]], columns: int
    ) -> QWidget:
        """One tuning section, its slider rows flowed down the given columns."""
        block = QWidget()
        block.setStyleSheet("background: transparent;")
        layout = QVBoxLayout(block)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(4)
        heading = QLabel(section)
        heading.setObjectName("section")
        layout.addWidget(heading)
        grid = QGridLayout()
        grid.setContentsMargins(0, 0, 0, 0)
        grid.setHorizontalSpacing(20)
        grid.setVerticalSpacing(2)
        per_column = max(1, -(-len(rows) // max(1, columns)))
        for index, (key, label, step) in enumerate(rows):
            column, line = divmod(index, per_column)
            grid.addLayout(self._make_tune_row(key, label, step), line, column)
        for column in range(columns):
            grid.setColumnStretch(column, 1)
        layout.addLayout(grid)
        layout.addStretch(1)
        return block

    # -------------------------------------------------------------- profiles
    def _subtitle_text(self) -> str:
        profile = self.profile["name"] if getattr(self, "profile", None) else ""
        wheel = self.wheel.name if getattr(self, "wheel", None) else "no wheel"
        parts = ["Le Mans Ultimate", wheel, f"profile: {profile}"]
        return "  ·  ".join(part for part in parts if part)

    def _update_subtitle(self) -> None:
        text = self._subtitle_text()
        if self.subtitle.text() != text:
            self.subtitle.setText(text)

    def _steer_percent(self, raw: float) -> float:
        return steer_percent(raw, self.steer_span)

    def _selected_wheel(self):
        event = self.wheel_combo.currentData() or ""
        for wheel in self.detected_wheels:
            if wheel.event == event:
                return wheel
        return None

    def _populate_wheels(self) -> None:
        self.wheel_combo.blockSignals(True)
        self.wheel_combo.clear()
        for wheel in self.detected_wheels:
            self.wheel_combo.addItem(wheel.label(), wheel.event)
        if not self.detected_wheels:
            self.wheel_combo.addItem("No force-feedback device detected", "")
        current = self.wheel.event if self.wheel else ""
        index = self.wheel_combo.findData(current)
        self.wheel_combo.setCurrentIndex(max(0, index))
        self.wheel_combo.blockSignals(False)

    def _populate_profiles(self) -> None:
        self.profile_combo.blockSignals(True)
        self.profile_combo.clear()
        self.profile_combo.addItem("Auto (match my wheel)", "")
        for slug, profile in profiles.all_profiles():
            self.profile_combo.addItem(profile["name"], slug)
        index = self.profile_combo.findData(profiles.active_slug() or "")
        self.profile_combo.setCurrentIndex(max(0, index))
        self.profile_combo.blockSignals(False)

    def _wheel_changed(self) -> None:
        self.wheel = self._selected_wheel()
        self._apply_profile_choice()

    def _profile_changed(self) -> None:
        profiles.set_active(self.profile_combo.currentData() or None)
        self._apply_profile_choice()

    def _apply_profile_choice(self) -> None:
        """Resolve the profile for the chosen wheel and publish its tuning."""
        self.profile_slug, self.profile = profiles.resolve(self.wheel)
        try:
            profiles.materialise(self.profile)
        except OSError as exc:
            self._note(f"Could not write the profile tuning: {exc}")
            return
        self.config_values = read_config()
        self.steer_span = (
            self.wheel.abs_x if self.wheel and self.wheel.abs_x else (0, 65535)
        )
        self._load_sliders()
        self._update_subtitle()
        self._update_profile_note()
        self._note(
            f"Profile “{self.profile['name']}” selected. Restart the bridge "
            "so the wheel identity and backend take effect."
        )

    def _update_profile_note(self) -> None:
        text = profiles.describe(self.profile, self.wheel)
        if self.profile_note.text() != text:
            self.profile_note.setText(text)
        self.profile_note.setToolTip(self.profile.get("note", ""))

    def _save_profile(self) -> None:
        name, ok = QInputDialog.getText(
            self, "Save profile", "Name for this profile:"
        )
        if not ok or not name.strip():
            return
        slug = profiles.clone(self.profile_slug, name)
        profiles.set_active(slug)
        self._populate_profiles()
        self._apply_profile_choice()
        if slug != profiles.slugify(name):
            # clone() refuses to overwrite, so the file name was taken.
            self._note(
                f"Saved as “{profiles.load(slug)['name']}” ({slug}); "
                "that name was already in use."
            )

    def _export_profile(self) -> None:
        profile = self.profile
        suggested = Path.home() / f"{profiles.slugify(profile['name'])}.json"
        path, _filter = QFileDialog.getSaveFileName(
            self,
            "Export profile",
            str(suggested),
            "Torque profile (*.json);;All files (*)",
        )
        if not path:
            return
        try:
            written = profiles.export_file(profile, path)
        except OSError as exc:
            QMessageBox.warning(
                self, "Export profile", f"Could not write {path}: {exc}"
            )
            return
        self._note(f"Profile “{profile['name']}” exported to {written}.")

    def _load_profile(self) -> None:
        path, _filter = QFileDialog.getOpenFileName(
            self,
            "Load profile",
            str(Path.home()),
            "Torque profile (*.json);;All files (*)",
        )
        if not path:
            return
        slug = profiles.import_file(path)
        if slug is None:
            QMessageBox.warning(
                self,
                "Load profile",
                f"{Path(path).name} is not an Torque profile.",
            )
            return
        profiles.set_active(slug)
        self._populate_profiles()
        self._apply_profile_choice()

    def _poll_wheels(self) -> None:
        """Follow a wheel being plugged in or removed, without racing edits."""
        now = time.monotonic()
        if now - self._wheels_polled < 5.0:
            return
        self._wheels_polled = now
        detected = wheels.detect()
        if [item.event for item in detected] == [
            item.event for item in self.detected_wheels
        ]:
            return
        previous = self.wheel.event if self.wheel else ""
        self.detected_wheels = detected
        self.wheel = wheels.preferred(detected)
        self._populate_wheels()
        if (self.wheel.event if self.wheel else "") != previous:
            self._apply_profile_choice()

    # ------------------------------------------------------------- settings
    def _load_sliders(self) -> None:
        for key, _label, _step in TUNING_SPECS:
            slider = self.sliders[key]
            slider.blockSignals(True)
            slider.setValue(config_to_slider(key, self.config_values[key]))
            slider.blockSignals(False)
            self._set_slider_label(key)
        # Remember what each slider was loaded with. A slider the user has not
        # touched must not overwrite a value that changed on disk.
        self._slider_snapshot = {
            key: self.sliders[key].value() for key, _l, _s in TUNING_SPECS
        }
        self._update_invert_button()

    def _slider_changed(self, key: str) -> None:
        self._set_slider_label(key)

    def _set_slider_label(self, key: str) -> None:
        value = self.sliders[key].value()
        self.slider_values[key].setText(format_slider_value(key, value))

    def _edit_tune_value(self, key: str) -> None:
        # Prefill the quantity on screen, not the internal slider count, so a
        # user can retype what they read (1.50, 61, 5.4 km/h, 6k u/s).
        self.slider_values[key].begin(
            format_slider_input(key, self.sliders[key].value())
        )

    def _commit_tune_value(self, key: str, text: str) -> None:
        slider = self.sliders[key]
        parsed = parse_slider_text(key, text)
        if parsed is None:
            # Not a number: keep the slider where it was and show its value.
            self._set_slider_label(key)
            return
        slider.setValue(max(slider.minimum(), min(slider.maximum(), parsed)))
        self._set_slider_label(key)

    def _collect_settings(self) -> dict[str, float]:
        # Start from the file as it is now, not from the copy this window read at
        # startup. Torque is not the only writer: a live tweak applied with
        # SIGHUP, or an edit made while the panel was open, was silently reverted
        # the next time any slider was applied, because every key was rewritten
        # from the values remembered at startup. Only sliders the user actually
        # moved are taken from the widgets.
        from .tuning import read_config

        values = read_config()
        snapshot = getattr(self, "_slider_snapshot", {})
        for key, _label, _step in TUNING_SPECS:
            widget = self.sliders[key].value()
            if widget == snapshot.get(key, widget):
                continue
            values[key] = clamp(key, slider_to_config(key, widget))
        return values

    def _update_invert_button(self) -> None:
        inverted = self.config_values.get("INVERT", 1.0) >= 0.5
        self.invert_btn.blockSignals(True)
        self.invert_btn.setChecked(inverted)
        self.invert_btn.setText(
            "Invert Torque: On" if inverted else "Invert Torque: Off"
        )
        self.invert_btn.blockSignals(False)

    def _invert_toggled(self, checked: bool) -> None:
        values = dict(self.config_values)
        values["INVERT"] = 1.0 if checked else 0.0
        self.config_values = values
        try:
            profiles.save_active_tune(values, self.profile_slug)
        except OSError as exc:
            self._note(f"Could not save Torque direction: {exc}")
            self._update_invert_button()
            return
        self._update_invert_button()
        applied, stale = self._signal_reload()
        if stale:
            self._note(
                "Saved. " + " and ".join(stale) + " does not accept live "
                "reload; restart the bridge once to apply the direction."
            )
        elif applied:
            self._note(
                "Torque direction inverted live."
                if checked
                else "Torque direction restored live."
            )
        else:
            self._note(
                "Saved. The bridge reads the direction when it next starts."
            )

    def _apply_settings(self) -> None:
        old = dict(self.config_values)
        new = self._collect_settings()
        self.config_values = new
        try:
            profiles.save_active_tune(new, self.profile_slug)
        except OSError as exc:
            self._note(f"Could not save tuning: {exc}")
            return

        changed = {
            key for key in new if abs(new[key] - old.get(key, new[key])) > 1e-6
        }
        if not changed:
            self._note("Tuning saved; no values changed.")
            return

        applied, stale = self._signal_reload()
        if stale:
            self._note(
                "Saved. " + " and ".join(stale) + " does not accept live "
                "reload; restart the bridge once to enable live tuning."
            )
        elif applied:
            self._note("Applied live; the next telemetry tick uses the new values.")
        else:
            self._note("Saved. The bridge reads the file when it next starts.")

    def _signal_reload(self) -> tuple[list[str], list[str]]:
        # Both daemons re-read torque-tune.conf on SIGHUP, so a slider change is
        # felt on the next physics tick instead of after a bridge restart.
        applied: list[str] = []
        stale: list[str] = []
        # Signal whatever actually catches SIGHUP. Build times only say which
        # binary produced the process, so a rebuild used to strand every live
        # change in the tuning file; a daemon without the handler would be
        # killed by the signal, and the kernel reports which case this is.
        for name, comm in (("bridge", PROXY_COMM), ("sidecar", SIDECAR_COMM)):
            for pid in pids_for(comm):
                if not catches_sighup(pid):
                    if name not in stale:
                        stale.append(name)
                    continue
                try:
                    os.kill(pid, signal.SIGHUP)
                except OSError:
                    if name not in stale:
                        stale.append(name)
                    continue
                if name not in applied:
                    applied.append(name)
        return applied, stale

    def _restart_sidecar(self) -> None:
        if self.sidecar_proc is not None:
            return
        if not SIDECAR_SCRIPT.exists():
            self._note(f"Missing {SIDECAR_SCRIPT.name}.")
            return
        self.apply_btn.setEnabled(False)
        self._note("Restarting the sidecar with the new tuning…")
        proc = QProcess(self)
        proc.setWorkingDirectory(str(ROOT))
        proc.setProcessChannelMode(QProcess.ProcessChannelMode.MergedChannels)
        proc.finished.connect(self._on_sidecar_finished)
        proc.errorOccurred.connect(
            lambda error, p=proc: self._on_proc_error(
                p, error, "Could not start the sidecar helper."
            )
        )
        self.sidecar_proc = proc
        proc.start(BASH, [str(SIDECAR_SCRIPT)])

    def _on_sidecar_finished(self, code: int, _status: QProcess.ExitStatus) -> None:
        proc = self.sidecar_proc
        self.sidecar_proc = None
        if proc is not None:
            proc.deleteLater()
        self.apply_btn.setEnabled(True)
        if code == 0:
            self._note("Tuning applied; sidecar restarted.")
        else:
            self._note(f"Sidecar helper exited with code {code}.")
        self._refresh()

    # --------------------------------------------------------------- restart
    def _run_restart_script(self, what: str, note: str) -> None:
        if self.restart_proc is not None:
            return
        if not RESTART_SCRIPT.exists():
            self._note(f"Missing {RESTART_SCRIPT.name}.")
            return
        self._note(note)
        proc = QProcess(self)
        proc.setWorkingDirectory(str(ROOT))
        proc.setProcessChannelMode(QProcess.ProcessChannelMode.MergedChannels)
        proc.finished.connect(
            lambda code, _status, w=what: self._on_restart_finished(w, code)
        )
        proc.errorOccurred.connect(
            lambda error, p=proc: self._on_restart_error(p, error)
        )
        self.restart_proc = proc
        proc.start(BASH, [str(RESTART_SCRIPT), what])

    def _on_restart_finished(self, what: str, code: int) -> None:
        proc = self.restart_proc
        self.restart_proc = None
        output = ""
        if proc is not None:
            output = bytes(proc.readAllStandardOutput()).decode(
                "utf-8", "replace"
            ).strip()
            proc.deleteLater()
        if code != 0:
            detail = f"Restart failed (code {code})."
            self._note(f"{detail} {output}".strip() if output else detail)
        else:
            self._note(
                {
                    "bridge": "Bridge restarted.",
                    "lmu": "LMU is starting through the bridge.",
                    "all": "Stack restarted; LMU is starting.",
                }.get(what, "Restarted.")
            )
        self._refresh()

    def _on_restart_error(self, proc: QProcess, _error) -> None:
        if self.restart_proc is proc:
            self.restart_proc = None
        proc.deleteLater()
        self._note("Could not start the restart helper.")

    def _restart_bridge(self) -> None:
        if self.restart_proc is not None:
            return
        if pids_for(GAME_COMM, prefix=True) and self.settings["confirm_destructive"]:
            reply = QMessageBox.question(
                self,
                "Restart bridge",
                "LMU is running. Restarting the bridge removes the virtual wheel "
                "from the game until LMU is launched again.\n\nContinue?",
                QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
                QMessageBox.StandardButton.No,
            )
            if reply != QMessageBox.StandardButton.Yes:
                return
        self._run_restart_script("bridge", "Restarting the proxy and sidecar…")

    def _restart_lmu(self) -> None:
        if self.restart_proc is not None:
            return
        if self.settings["confirm_destructive"]:
            reply = QMessageBox.question(
                self,
                "Restart LMU",
                "Quit LMU and start it again through the bridge?\n\n"
                "Unsaved progress in the game will be lost.",
                QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
                QMessageBox.StandardButton.No,
            )
            if reply != QMessageBox.StandardButton.Yes:
                return
        self.launched_by_app = True
        self.external_launch = False
        self.launch_guard_until = time.monotonic() + 20.0
        self._run_restart_script("lmu", "Restarting LMU through the bridge…")

    def _restart_app(self) -> None:
        if self.settings["confirm_destructive"]:
            reply = QMessageBox.question(
                self,
                "Restart Torque",
                "Close this window and reopen it?",
                QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
                QMessageBox.StandardButton.Yes,
            )
            if reply != QMessageBox.StandardButton.Yes:
                return
        self._relaunch_app()

    def _restart_everything(self) -> None:
        if self.restart_proc is not None:
            return
        if not RESTART_SCRIPT.exists():
            self._note(f"Missing {RESTART_SCRIPT.name}.")
            return
        if self.settings["confirm_destructive"]:
            reply = QMessageBox.question(
                self,
                "Restart everything",
                "Restart LMU, the Torque bridge and Torque?\n\n"
                "Unsaved progress in the game will be lost.",
                QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
                QMessageBox.StandardButton.No,
            )
            if reply != QMessageBox.StandardButton.Yes:
                return
        # Detached so the work and the LMU launch survive this window closing.
        # Keep a log: a detached helper has nowhere else to report failures.
        command = (
            f"printf '\\n--- restart %s ---\\n' \"$(date '+%F %T')\""
            f" >>{shlex.quote(str(RESTART_LOG))} 2>&1; "
            f"exec {shlex.quote(str(RESTART_SCRIPT))} all"
            f" >>{shlex.quote(str(RESTART_LOG))} 2>&1"
        )
        started = QProcess.startDetached(BASH, ["-c", command], str(ROOT))
        # PySide6 returns (started, pid) for the static overload.
        if isinstance(started, tuple):
            started = started[0]
        if not started:
            self._note("Could not start the restart helper.")
            return
        self._note(
            "Restarting LMU and the bridge; Torque reopens shortly. "
            f"Log: {RESTART_LOG}"
        )
        QTimer.singleShot(1500, self._relaunch_app)

    def _relaunch_app(self) -> None:
        # __file__ is torque_gui/window.py; the launchable script is the entry
        # point, which bootstraps the package on sys.path.
        script = ENTRY_SCRIPT
        started = QProcess.startDetached(sys.executable, [str(script)], str(ROOT))
        if isinstance(started, tuple):
            started = started[0]
        if not started:
            self._note(f"Could not reopen Torque; run {script} manually.")
            return
        QApplication.quit()

    # ---------------------------------------------------------------- launch
    def _launch(self) -> None:
        if time.monotonic() < self.launch_guard_until:
            return
        game = pids_for(GAME_COMM, prefix=True)
        proxy = pids_for(PROXY_COMM)
        sidecar = pids_for(SIDECAR_COMM)
        if game or proxy or sidecar:
            QMessageBox.warning(
                self,
                "Torque is already running",
                "LMU, the proxy or the sidecar is already active. Stop the stack first.",
            )
            return
        if not SESSION_SCRIPT.exists():
            QMessageBox.critical(self, "Launch failed", f"Missing {SESSION_SCRIPT}.")
            return

        self.config_values = self._collect_settings()
        try:
            profiles.save_active_tune(self.config_values, self.profile_slug)
        except OSError as exc:
            QMessageBox.critical(self, "Launch failed", f"Could not save tuning: {exc}")
            return

        try:
            with SESSION_LOG.open("ab") as log:
                log.write(
                    f"\n--- Torque launch {time.strftime('%Y-%m-%d %H:%M:%S')} ---\n".encode()
                )
                log.flush()
                subprocess.Popen(
                    [BASH, str(SESSION_SCRIPT)],
                    cwd=str(ROOT),
                    stdin=subprocess.DEVNULL,
                    stdout=log,
                    stderr=subprocess.STDOUT,
                    start_new_session=True,
                )
        except OSError as exc:
            QMessageBox.critical(self, "Launch failed", str(exc))
            return

        self.launched_by_app = True
        self.external_launch = False
        self.launch_guard_until = time.monotonic() + 15.0
        self.launch_btn.setEnabled(False)
        self._note("Launching LMU through the bridge. Steam may take a moment…")
        QTimer.singleShot(1200, self._refresh)
        QTimer.singleShot(16000, self._refresh)

    # ------------------------------------------------------------------ stop
    def _stop_all(self) -> None:
        game = pids_for(GAME_COMM, prefix=True)
        proxy = pids_for(PROXY_COMM)
        sidecar = pids_for(SIDECAR_COMM)
        if not (game or proxy or sidecar):
            QMessageBox.information(self, "Torque", "Nothing is running.")
            return
        if self.settings["confirm_destructive"]:
            reply = QMessageBox.question(
                self,
                "Stop Torque",
                "Stop LMU and the Torque bridge?\n\nThe game will be closed.",
                QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
                QMessageBox.StandardButton.No,
            )
            if reply != QMessageBox.StandardButton.Yes:
                return
        if self.stop_proc is not None:
            return
        self.stop_btn.setEnabled(False)
        self.launch_btn.setEnabled(False)
        self._note("Stopping LMU, sidecar and proxy…")
        proc = QProcess(self)
        proc.setWorkingDirectory(str(ROOT))
        proc.setProcessChannelMode(QProcess.ProcessChannelMode.MergedChannels)
        proc.finished.connect(self._on_stop_finished)
        proc.errorOccurred.connect(
            lambda error, p=proc: self._on_proc_error(
                p, error, "Could not start the stop helper."
            )
        )
        self.stop_proc = proc
        proc.start(BASH, [str(STOP_SCRIPT)])

    def _on_stop_finished(self, code: int, _status: QProcess.ExitStatus) -> None:
        proc = self.stop_proc
        self.stop_proc = None
        if proc is not None:
            proc.deleteLater()
        self.stop_btn.setEnabled(True)
        self.launch_btn.setEnabled(True)
        if code == 0:
            self._note("Torque stopped.")
        else:
            self._note(f"Stop helper exited with code {code}.")
        self._refresh()

    # ----------------------------------------------------------------- pulse
    def _pulse(self) -> None:
        if not pids_for(PROXY_COMM):
            QMessageBox.information(
                self, "Output test", "The Torque proxy is not running."
            )
            return
        if not TEST_SCRIPT.exists():
            QMessageBox.critical(self, "Output test", f"Missing {TEST_SCRIPT}.")
            return
        if self.pulse_proc is not None:
            return
        self.pulse_btn.setEnabled(False)
        self._note("Pulse sent — hold the rim.")
        proc = QProcess(self)
        proc.setWorkingDirectory(str(ROOT))
        proc.finished.connect(self._on_pulse_finished)
        proc.errorOccurred.connect(
            lambda error, p=proc: self._on_proc_error(
                p, error, "Could not start the output test."
            )
        )
        self.pulse_proc = proc
        proc.start(BASH, [str(TEST_SCRIPT), "0x4000", "1200"])

    def _on_pulse_finished(self, _code: int, _status: QProcess.ExitStatus) -> None:
        proc = self.pulse_proc
        self.pulse_proc = None
        if proc is not None:
            proc.deleteLater()
        self._refresh()

    def _on_proc_error(
        self, proc: QProcess, error: QProcess.ProcessError, message: str
    ) -> None:
        # A started process reports crash/read/write errors too; its finished
        # signal will clean it up. Only FailedToStart leaves no finished signal.
        if error != QProcess.ProcessError.FailedToStart:
            return
        if self.sidecar_proc is proc:
            self.sidecar_proc = None
        if self.stop_proc is proc:
            self.stop_proc = None
        if self.pulse_proc is proc:
            self.pulse_proc = None
        if self.steam_setup_proc is proc:
            self.steam_setup_proc = None
            self.steam_btn.setEnabled(True)
        if self.auto_bridge_proc is proc:
            self.auto_bridge_proc = None
            self.auto_bridge_failed = True
            self._note("LMU detected, but the automatic bridge startup failed.")
        proc.deleteLater()
        self._note(message)
        self._refresh()

    # ---------------------------------------------------------------- refresh
    def _refresh(self) -> None:
        # One /proc pass for every process the panel shows, and one incremental
        # read of the sidecar log shared by the status and event views.
        self.procs = scan_procs()
        self._poll_wheels()
        self.game_pids = pids_of(self.procs, GAME_COMM, prefix=True)
        self.lmu_launching = bool(self.game_pids) or self._steam_lmu_launch_pending()
        self.proxy_pids = pids_of(self.procs, PROXY_COMM)
        self.sidecar_pids = pids_of(self.procs, SIDECAR_COMM)
        self._track_launch_origin()
        self._auto_start_bridge_if_needed()
        sidecar_lines = self.sidecar_tail.read()
        self._read_sidecar_status(sidecar_lines)
        self._update_pills()
        self._update_steam_banner()
        self._update_session()
        self._update_metrics()
        self._update_events(sidecar_lines)
        self._update_buttons()

    def _steam_lmu_launch_pending(self) -> bool:
        """Detect Steam's launch process before the game window exists."""
        for pid in self.procs.get("reaper", ()):
            try:
                raw = Path(f"/proc/{pid}/cmdline").read_bytes()
            except OSError:
                continue
            args = [part.decode(errors="replace") for part in raw.split(b"\0") if part]
            command = " ".join(args)
            if "AppId=2399420" in command or (
                STEAM_APP_ID in command and "Le Mans Ultimate" in command
            ):
                return True
        return False

    def _auto_start_bridge_if_needed(self) -> None:
        if not self.settings["auto_start_bridge"]:
            self.auto_bridge_due = 0.0
            self.auto_bridge_attempted = False
            return
        if not self.lmu_launching:
            self.auto_bridge_due = 0.0
            self.auto_bridge_attempted = False
            self.auto_bridge_failed = False
            return
        if self.proxy_pids and self.sidecar_pids:
            self.auto_bridge_due = 0.0
            return
        if self.launched_by_app or self.auto_bridge_proc is not None:
            return
        if self.auto_bridge_attempted:
            return
        now = time.monotonic()
        if not self.auto_bridge_due:
            self.auto_bridge_due = now + 0.8
            self._note("LMU launch detected; preparing the Torque bridge…")
            return
        if now < self.auto_bridge_due:
            return
        self.auto_bridge_attempted = True
        self.auto_bridge_due = 0.0
        self.auto_bridge_failed = False
        if not ENSURE_SCRIPT.exists():
            self.auto_bridge_failed = True
            self._note(f"Missing {ENSURE_SCRIPT.name}; cannot auto-start the bridge.")
            return
        proc = QProcess(self)
        proc.setWorkingDirectory(str(ROOT))
        proc.setProcessChannelMode(QProcess.ProcessChannelMode.MergedChannels)
        proc.finished.connect(self._on_auto_bridge_finished)
        proc.errorOccurred.connect(
            lambda error, p=proc: self._on_proc_error(
                p, error, "Could not start the automatic bridge helper."
            )
        )
        self.auto_bridge_proc = proc
        self._note("LMU launch detected; auto-starting the Torque bridge…")
        proc.start(BASH, [str(ENSURE_SCRIPT)])

    def _on_auto_bridge_finished(
        self, code: int, _status: QProcess.ExitStatus
    ) -> None:
        proc = self.auto_bridge_proc
        self.auto_bridge_proc = None
        output = ""
        if proc is not None:
            output = bytes(proc.readAllStandardOutput()).decode(
                "utf-8", "replace"
            ).strip()
            proc.deleteLater()
        self.auto_bridge_failed = code != 0
        if code == 0:
            self._note("LMU detected; Torque bridge started automatically.")
        else:
            self._note(
                "LMU detected, but the Torque bridge could not auto-start. "
                "Check /tmp/torque-uinput.log."
            )
        self._refresh()

    def _track_launch_origin(self) -> None:
        if self.game_pids:
            if not self.game_seen:
                self.game_seen = True
                if not self.launched_by_app:
                    self.external_launch = True
        elif self.game_seen:
            self.game_seen = False
            self.launched_by_app = False
            self.external_launch = False
        elif (
            self.launched_by_app
            and time.monotonic() > self.launch_guard_until
        ):
            # The app-side launch never produced a game process.
            self.launched_by_app = False

    def _read_sidecar_status(self, lines: list[str]) -> None:
        match = None
        for line in reversed(lines):
            match = STATUS_RE.search(line)
            if match:
                break
        if not match:
            self.telemetry = None
            self.telemetry_stale = True
            return
        self.telemetry = {
            "steer_raw": float(match.group(1)),
            "gain": float(match.group(5)),
            "speed": float(match.group(6)),
            "accel": float(match.group(7)),
            "stale": bool(match.group(8)),
            "scrape": float(match.group(9)),
            "spin": float(match.group(10)),
            "traction": float(match.group(11) or 0),
            "events": float(match.group(12)),
        }
        self.telemetry_stale = bool(match.group(8))

    def _update_pills(self) -> None:
        if self.game_pids:
            self.game_pill.set_state("on", "GAME RUNNING")
        elif self.lmu_launching:
            self.game_pill.set_state("warn", "LMU STARTING")
        elif time.monotonic() < self.launch_guard_until:
            self.game_pill.set_state("warn", "STARTING")
        else:
            self.game_pill.set_state("off", "GAME OFFLINE")

        if self.proxy_pids and self.sidecar_pids:
            self.bridge_pill.set_state("on", "BRIDGE ACTIVE")
        elif self.proxy_pids or self.sidecar_pids:
            self.bridge_pill.set_state("warn", "BRIDGE PARTIAL")
        else:
            self.bridge_pill.set_state("off", "BRIDGE OFFLINE")

        if not self.settings["auto_start_bridge"]:
            self.steam_pill.set_state("off", "AUTO-START OFF")
        elif self.lmu_launching and self.auto_bridge_failed:
            self.steam_pill.set_state("error", "AUTO-START FAILED")
        else:
            self.steam_pill.set_state("on", "AUTO-START")

    def _show_steam_banner(self, visible: bool) -> None:
        visible = visible or bool(self.settings["always_show_steam_strip"])
        # Only touch the layout when the state actually changes; this runs on
        # every tick and a redundant setVisible() would re-layout the window.
        if visible == self.steam_banner_shown:
            return
        self.steam_banner_shown = visible
        self.steam_banner.setVisible(visible)

    def _update_steam_banner(self) -> None:
        if self.lmu_launching and not (self.proxy_pids and self.sidecar_pids):
            if self.auto_bridge_failed:
                self.steam_text.setText("The bridge did not start with LMU.")
                self.steam_status.setText(
                    "Auto-start failed  ·  check the uinput log"
                )
            elif self.auto_bridge_proc is not None:
                self.steam_text.setText("Starting the Torque bridge automatically…")
                self.steam_status.setText("Auto-start: working")
            else:
                self.steam_text.setText(
                    "LMU launch detected. Preparing the bridge…"
                )
                self.steam_status.setText("Auto-start: waiting")
            self.steam_btn.setText("Launch details")
            self._show_steam_banner(True)
        elif self.game_pids and self.proxy_pids and self.sidecar_pids:
            self.steam_text.setText(
                "LMU detected from Steam. The bridge is active."
            )
            self.steam_status.setText("Auto-start: active")
            self.steam_btn.setText("Launch details")
            # Once Steam launches are set up the pills already report the
            # session, so the strip only stays for the unconfigured case.
            self._show_steam_banner(not self.steam_configured)
        else:
            self.steam_text.setText(
                "Start LMU from Steam. The bridge starts with it."
            )
            if self.steam_configured:
                self.steam_status.setText(
                    "Auto-start armed  ·  Steam launch option ready"
                )
                self.steam_btn.setText("How it works")
                self._show_steam_banner(False)
            else:
                self.steam_status.setText(
                    "Auto-start armed  ·  Steam setup optional"
                )
                self.steam_btn.setText("Steam setup")
                self._show_steam_banner(True)

    def _update_session_summary(self) -> None:
        if self.game_pids:
            game = "Game running"
        elif self.lmu_launching:
            game = "Game starting"
        else:
            game = "Game offline"
        if self.proxy_pids and self.sidecar_pids:
            bridge = "bridge active"
        elif self.proxy_pids or self.sidecar_pids:
            bridge = "bridge partial"
        else:
            bridge = "bridge offline"
        parts = [game, bridge]
        live = self._live_telemetry_numbers()
        if live is not None:
            parts.append(f"{live['speed']:.1f} km/h")
        elif self.sidecar_pids and self.telemetry is not None:
            parts.append(f"{self.telemetry['speed']:.1f} km/h")
        text = "  ·  ".join(parts)
        if self.session_summary.text() != text:
            self.session_summary.setText(text)

    def _update_session(self) -> None:
        self._update_session_summary()
        if self.game_pids:
            origin = "Steam / external" if self.external_launch else "Torque"
            self.session_values["game"].setText(
                f"Running  ·  {origin}  ·  PID " + ", ".join(map(str, self.game_pids))
            )
        elif self.lmu_launching:
            self.session_values["game"].setText("Starting  ·  detected via Steam")
        else:
            self.session_values["game"].setText("Stopped")

        if self.proxy_pids and self.sidecar_pids:
            bridge = f"Proxy {self.proxy_pids[0]}  ·  sidecar {self.sidecar_pids[0]}"
        elif self.proxy_pids:
            bridge = f"Proxy {self.proxy_pids[0]}  ·  sidecar stopped"
        elif self.sidecar_pids:
            bridge = f"Proxy stopped  ·  sidecar {self.sidecar_pids[0]}"
        else:
            bridge = "Stopped"
        self.session_values["bridge"].setText(bridge)

        env = read_env_file(SESSION_ENV)
        virtual = env.get("VIRT_EVENT", "")
        self.session_values["virtual"].setText(virtual or "Waiting")

        # The session file is authoritative while the bridge runs; otherwise
        # probe, so the row still says which wheel would be used.
        node = env.get("PHYS_EVENT", "").strip()
        physical = Path(node) if node else physical_event()
        label = env.get("PHYS_NAME", "").strip() or physical.name
        if physical.exists():
            access = "rw" if os.access(physical, os.R_OK | os.W_OK) else "no access"
            self.session_values["physical"].setText(
                f"{physical}  ·  {label}  ·  {access}"
            )
        else:
            self.session_values["physical"].setText(
                f"{physical}  ·  {label}  ·  missing"
            )

        self._update_telemetry_row()

        if self.lmu_launching and not (self.proxy_pids and self.sidecar_pids):
            if self.auto_bridge_failed:
                self.session_hint.setText(
                    "LMU was detected, but the Torque bridge could not start "
                    "automatically. Check /tmp/torque-uinput.log and the physical "
                    "wheel connection."
                )
            elif self.auto_bridge_proc is not None:
                self.session_hint.setText(
                    "LMU launch detected. Torque is starting the bridge "
                    "automatically…"
                )
            else:
                self.session_hint.setText(
                    "LMU launch detected. Torque is preparing the automatic "
                    "bridge startup…"
                )
        elif self.game_pids and self.external_launch:
            self.session_hint.setText(
                "LMU detected from a Steam launch; the bridge is active. "
                "Torque did not launch the game."
            )
        elif self.game_pids:
            self.session_hint.setText("LMU launched by Torque; the bridge is active.")
        elif self.proxy_pids or self.sidecar_pids:
            self.session_hint.setText("Bridge is running; waiting for LMU.")
        elif self.steam_configured:
            self.session_hint.setText(
                "Steam launch is ready. Click Play in Steam; Torque detects LMU "
                "and starts the bridge automatically."
            )
        else:
            self.session_hint.setText(
                "Start LMU from Steam. Torque auto-starts the bridge when it "
                "detects the launch; no Steam setup is required while Torque is open."
            )

    def _live_telemetry(self) -> dict | None:
        """Snapshot sample fresh enough to display, or None."""
        live = self.live_telemetry
        if live is None:
            return None
        age = time.monotonic() - float(live["t"])
        if age < 0.0 or age > TELEM_FRESH_S:
            return None
        return live

    def _live_telemetry_numbers(self) -> dict | None:
        """Fresh sample that also carries usable game data."""
        live = self._live_telemetry()
        if live is None or not live["valid"]:
            return None
        return live

    def _poll_live_telemetry(self) -> None:
        self.live_telemetry = read_telemetry_snapshot()
        self._update_metrics()
        self._update_telemetry_row()
        self._update_session_summary()

    def _set_metric(self, key: str, text: str) -> None:
        label = self.metric_values[key]
        if label.text() != text:
            label.setText(text)

    def _update_metrics(self) -> None:
        live = self._live_telemetry()
        if live is not None:
            # Steering is the wheel's own position, so it keeps updating even
            # when LMU is not feeding telemetry; speed and accel need the game.
            numbers = self._live_telemetry_numbers()
            self._set_metric("speed", f"{numbers['speed']:.1f}" if numbers else "—")
            self._set_metric("accel", f"{numbers['accel']:.1f}" if numbers else "—")
            self._set_metric("steer", f"{self._steer_percent(float(live['steer_raw'])):+.0f}")
            return
        if self.telemetry is None or not self.sidecar_pids:
            for key in self.metric_values:
                self._set_metric(key, "—")
            return
        self._set_metric("speed", f"{float(self.telemetry['speed']):.1f}")
        self._set_metric("accel", f"{float(self.telemetry['accel']):.1f}")
        self._set_metric(
            "steer", f"{self._steer_percent(float(self.telemetry['steer_raw'])):+.0f}"
        )

    def _update_telemetry_row(self) -> None:
        live = self._live_telemetry_numbers()
        if not self.sidecar_pids:
            telemetry = "Sidecar offline"
        elif live is not None:
            telemetry = f"Live  ·  {live['speed']:.1f} km/h"
        elif self.live_telemetry is not None:
            # Snapshot present but invalid or older than TELEM_FRESH_S.
            telemetry = "Stale / game not driving"
        elif self.telemetry is None:
            telemetry = "Waiting for first sample"
        elif self.telemetry_stale:
            telemetry = "Stale / game not driving"
        else:
            telemetry = f"Live  ·  {self.telemetry['speed']:.1f} km/h"
        value = self.session_values["telemetry"]
        if value.text() != telemetry:
            value.setText(telemetry)

    def _update_events(self, lines: list[str]) -> None:
        events = [line for line in lines if EVENT_RE.search(line)]
        kept = int(self.settings["events_kept"])
        text = "\n".join(events[-kept:])
        if text != self.events_text:
            self.events_text = text
            self.event_log.setPlainText(text)
            bar = self.event_log.verticalScrollBar()
            bar.setValue(bar.maximum())
        self._update_events_summary()

    def _update_events_summary(self) -> None:
        rows = [line for line in self.events_text.splitlines() if line.strip()]
        if not rows:
            self.events_summary.setText("No Torque events yet")
            return
        match = EVENT_RE.search(rows[-1])
        latest = match.group(0) if match else "event"
        self.events_summary.setText(f"{len(rows)} recent  ·  last: {latest}")

    def _update_buttons(self) -> None:
        running = bool(self.game_pids or self.proxy_pids or self.sidecar_pids)
        start_guard = time.monotonic() < self.launch_guard_until
        busy = (
            self.stop_proc is not None
            or self.sidecar_proc is not None
            or self.steam_setup_proc is not None
            or self.auto_bridge_proc is not None
            or self.restart_proc is not None
        )
        self.launch_btn.setEnabled(not running and not start_guard and not busy)
        self.stop_btn.setEnabled((running or start_guard) and not busy)
        self.apply_btn.setEnabled(not busy)
        self.steam_btn.setEnabled(self.steam_setup_proc is None)
        self.pulse_btn.setEnabled(
            bool(self.proxy_pids) and self.pulse_proc is None and not busy
        )
        restart_ready = self.restart_proc is None and not busy
        self.restart_bridge_btn.setEnabled(restart_ready)
        self.restart_app_btn.setEnabled(self.restart_proc is None)
        self.restart_lmu_btn.setEnabled(restart_ready)
        self.restart_all_btn.setEnabled(restart_ready)

    # --------------------------------------------------------------- settings
    def _open_settings(self) -> None:
        dialog = SettingsDialog(self.settings, self)
        if dialog.exec() != QDialog.DialogCode.Accepted:
            return
        self._apply_settings(dialog.values())

    def _apply_settings(self, values: dict) -> None:
        self.settings = values
        self.timer.setInterval(int(values["refresh_ms"]))
        try:
            write_settings(values)
        except OSError as exc:
            self._note(f"Settings applied, but could not be saved: {exc}")
        else:
            self._note("Settings saved.")
        # Drop the cached event text so a new limit re-renders immediately.
        self.events_text = ""
        self._refresh()

    def _steam_setup(self) -> None:
        self.steam_configured = steam_launch_configured()
        self._update_steam_banner()
        message = QMessageBox(self)
        message.setWindowTitle("LMU auto-start")
        message.setIcon(QMessageBox.Icon.Information)
        message.setText("Torque starts the bridge when it detects LMU.")
        status = (
            "Steam launch option: configured."
            if self.steam_configured
            else "Steam launch option: not configured (optional while Torque is open)."
        )
        message.setInformativeText(
            f"{status}\n\n"
            "Start LMU from Steam normally. While Torque is open, it detects the "
            "Steam launch and starts the bridge automatically.\n\n"
            "The optional Steam setup starts the bridge before Proton and lets "
            "Steam launches work when Torque is closed.\n\n"
            f"Launch option:\n{STEAM_LAUNCH_OPTION}\n\n"
            "Use Install for me (Steam will restart) or copy it into Steam → "
            "Le Mans Ultimate → Properties → Launch Options."
        )
        copy_btn = message.addButton(
            "Copy launch option", QMessageBox.ButtonRole.AcceptRole
        )
        install_btn = None
        if not self.steam_configured:
            install_btn = message.addButton(
                "Install for me", QMessageBox.ButtonRole.AcceptRole
            )
        message.addButton("Close", QMessageBox.ButtonRole.RejectRole)
        message.exec()
        clicked = message.clickedButton()
        if clicked is copy_btn:
            QApplication.clipboard().setText(STEAM_LAUNCH_OPTION)
            self._note("Steam launch option copied.")
        elif install_btn is not None and clicked is install_btn:
            self._install_steam_setup()

    def _install_steam_setup(self) -> None:
        if self.steam_setup_proc is not None:
            return
        if self.game_pids:
            QMessageBox.warning(
                self,
                "Quit LMU first",
                "LMU is still running. Quit the game before installing the Steam "
                "launch option; Steam has to restart.",
            )
            return
        if not STEAM_SETUP_SCRIPT.exists():
            QMessageBox.critical(
                self,
                "Steam setup failed",
                f"Missing {STEAM_SETUP_SCRIPT.name}.",
            )
            return
        reply = QMessageBox.question(
            self,
            "Set up Steam launch",
            "Install the Torque launch option and restart Steam?\n\n"
            "Steam will close and reopen. Torque can stay open.",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.No,
        )
        if reply != QMessageBox.StandardButton.Yes:
            return
        proc = QProcess(self)
        proc.setWorkingDirectory(str(ROOT))
        proc.setProcessChannelMode(QProcess.ProcessChannelMode.MergedChannels)
        proc.finished.connect(self._on_steam_setup_finished)
        proc.errorOccurred.connect(
            lambda error, p=proc: self._on_proc_error(
                p, error, "Could not start the Steam setup helper."
            )
        )
        self.steam_setup_proc = proc
        self.steam_btn.setEnabled(False)
        self._note("Installing the Steam launch option; Steam will restart…")
        proc.start(sys.executable, [str(STEAM_SETUP_SCRIPT), "--restart"])

    def _on_steam_setup_finished(
        self, code: int, _status: QProcess.ExitStatus
    ) -> None:
        proc = self.steam_setup_proc
        self.steam_setup_proc = None
        output = ""
        if proc is not None:
            output = bytes(proc.readAllStandardOutput()).decode(
                "utf-8", "replace"
            ).strip()
            proc.deleteLater()
        self.steam_configured = steam_launch_configured()
        self._update_steam_banner()
        self.steam_btn.setEnabled(True)
        if code == 0:
            self._note("Steam launch option installed. Click Play in Steam.")
            QMessageBox.information(
                self,
                "Steam launch ready",
                "Steam is ready. Start LMU from Steam normally; Torque starts "
                "the bridge automatically and does not need to be opened first.",
            )
        else:
            self._note("Steam setup did not finish.")
            QMessageBox.warning(
                self,
                "Steam setup failed",
                output
                or "Steam setup did not finish. Quit LMU, then try again.",
            )
        self._refresh()

    def _note(self, text: str) -> None:
        self.tune_note.setText(text)
        self.tune_note.setVisible(bool(text))

    def closeEvent(self, event) -> None:  # noqa: N802
        self.timer.stop()
        self.live_timer.stop()
        event.accept()
