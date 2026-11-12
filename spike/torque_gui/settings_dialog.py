"""Settings dialog for Torque."""

from __future__ import annotations

from PySide6.QtWidgets import (
    QCheckBox,
    QComboBox,
    QDialog,
    QDialogButtonBox,
    QFormLayout,
    QLabel,
    QSpinBox,
    QVBoxLayout,
)

from .settings import (
    DEFAULTS,
    EVENTS_MAX,
    EVENTS_MIN,
    REFRESH_CHOICES,
    normalise,
)

REFRESH_LABELS = {500: "0.5 s", 1000: "1 s", 2000: "2 s", 5000: "5 s"}


class SettingsDialog(QDialog):
    """Edit the app-level preferences, not the Torque tuning values."""

    def __init__(self, values: dict, parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle("Torque settings")
        self.setModal(True)
        self.setMinimumWidth(440)

        layout = QVBoxLayout(self)
        layout.setContentsMargins(20, 18, 20, 16)
        layout.setSpacing(12)

        intro = QLabel(
            "App behaviour only. Wheel forces stay in the TUNING card, and "
            "saved settings apply immediately."
        )
        intro.setObjectName("hint")
        intro.setWordWrap(True)
        layout.addWidget(intro)

        form = QFormLayout()
        form.setContentsMargins(0, 0, 0, 0)
        form.setHorizontalSpacing(16)
        form.setVerticalSpacing(10)

        self.refresh = QComboBox()
        for milliseconds in REFRESH_CHOICES:
            self.refresh.addItem(
                REFRESH_LABELS.get(milliseconds, f"{milliseconds} ms"),
                milliseconds,
            )
        form.addRow(QLabel("Refresh rate"), self.refresh)

        self.auto_start = QCheckBox("Start the bridge when LMU launches")
        form.addRow(QLabel("Auto-start"), self.auto_start)

        self.events = QSpinBox()
        self.events.setRange(EVENTS_MIN, EVENTS_MAX)
        self.events.setSuffix(" events")
        form.addRow(QLabel("Event log"), self.events)

        self.steam_strip = QCheckBox("Always show the Steam launch strip")
        form.addRow(QLabel("Steam strip"), self.steam_strip)

        self.confirm = QCheckBox("Ask before stopping or restarting")
        form.addRow(QLabel("Confirmations"), self.confirm)

        layout.addLayout(form)

        buttons = QDialogButtonBox(
            QDialogButtonBox.StandardButton.Save
            | QDialogButtonBox.StandardButton.Cancel
            | QDialogButtonBox.StandardButton.RestoreDefaults
        )
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        buttons.button(
            QDialogButtonBox.StandardButton.RestoreDefaults
        ).clicked.connect(self._restore_defaults)
        layout.addWidget(buttons)

        self.load_values(values)

    def load_values(self, values: dict) -> None:
        values = normalise(values)
        index = self.refresh.findData(int(values["refresh_ms"]))
        self.refresh.setCurrentIndex(max(0, index))
        self.auto_start.setChecked(bool(values["auto_start_bridge"]))
        self.events.setValue(int(values["events_kept"]))
        self.steam_strip.setChecked(bool(values["always_show_steam_strip"]))
        self.confirm.setChecked(bool(values["confirm_destructive"]))

    def _restore_defaults(self) -> None:
        self.load_values(DEFAULTS)

    def values(self) -> dict:
        return normalise(
            {
                "refresh_ms": self.refresh.currentData(),
                "auto_start_bridge": self.auto_start.isChecked(),
                "events_kept": self.events.value(),
                "always_show_steam_strip": self.steam_strip.isChecked(),
                "confirm_destructive": self.confirm.isChecked(),
            }
        )
