"""Small shared Qt widgets for Torque."""

from __future__ import annotations

from PySide6.QtCore import QEvent, QSize, Qt, Signal
from PySide6.QtWidgets import QLabel, QLineEdit, QStackedLayout, QWidget

APP_QSS = """
QWidget {
    color: #dbe4f0;
    font-family: "Noto Sans", "DejaVu Sans", sans-serif;
    font-size: 13px;
}
QMainWindow, QWidget#root {
    background: #0d1117;
}
QFrame#card {
    background: #141a23;
    border: 1px solid #222c3a;
    border-radius: 12px;
}
QFrame#launchBanner {
    background: #1b2430;
    border: 1px solid #35475d;
    border-left: 3px solid #f0b94a;
    border-radius: 10px;
}
QLabel#launchTitle {
    color: #f0b94a;
    font-size: 10px;
    font-weight: 800;
    letter-spacing: 1.6px;
}
QLabel#launchText {
    color: #f5f7fb;
    font-size: 13px;
    font-weight: 600;
}
QLabel#appTitle {
    color: #f5f7fb;
    font-size: 22px;
    font-weight: 800;
    letter-spacing: 2.5px;
}
QLabel#appSub {
    color: #7f8fa3;
    font-size: 12px;
}
QLabel#section {
    color: #f0b94a;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 1.4px;
}
QLabel#muted {
    color: #8291a5;
    font-size: 12px;
}
QLabel#value {
    color: #f0b94a;
    font-size: 12px;
    font-weight: 600;
}
QLabel#metric {
    color: #f5f7fb;
    font-size: 25px;
    font-weight: 700;
}
QLabel#unit {
    color: #708196;
    font-size: 10px;
}
QLabel#hint {
    color: #708196;
    font-size: 11px;
}
QLabel#note {
    color: #aebdd0;
    font-size: 11px;
    padding-top: 2px;
}
QLabel#sliderValue {
    color: #dbe4f0;
    font-size: 12px;
    font-weight: 600;
    min-width: 56px;
}
QPushButton {
    background: #202936;
    color: #dbe4f0;
    border: 1px solid #2f3b4d;
    border-radius: 8px;
    padding: 9px 14px;
    font-weight: 600;
}
QPushButton:hover {
    background: #293445;
    border-color: #45536a;
}
QPushButton:pressed {
    background: #17202b;
}
QPushButton:disabled {
    color: #536176;
    background: #171d26;
    border-color: #202936;
}
QPushButton#primary {
    background: #f0b94a;
    color: #14100a;
    border: 0;
    padding: 11px 20px;
    font-weight: 800;
}
QPushButton#primary:hover {
    background: #ffcb62;
}
QPushButton#danger {
    color: #ff9b9b;
    background: transparent;
    border: 1px solid #5b3037;
}
QPushButton#danger:hover {
    background: #2a1b20;
    border-color: #8d4650;
}
QPushButton#secondary {
    background: #1a2430;
    color: #cfe0f2;
    border: 1px solid #33465b;
}
QPushButton#secondary:hover {
    background: #223247;
    border-color: #527293;
}
QPushButton#secondary:checked {
    background: #2a2212;
    color: #f0b94a;
    border-color: #f0b94a;
}
QSlider::groove:horizontal {
    height: 4px;
    background: #2b3442;
    border-radius: 2px;
}
QSlider::sub-page:horizontal {
    background: #f0b94a;
    border-radius: 2px;
}
QSlider::handle:horizontal {
    background: #f0b94a;
    width: 15px;
    margin: -6px 0;
    border-radius: 7px;
}
QSlider::handle:horizontal:hover {
    background: #ffcb62;
}
QPlainTextEdit {
    background: #0b0e13;
    border: 1px solid #222a35;
    border-radius: 8px;
    padding: 8px;
    color: #9fb0c5;
    selection-background-color: #334155;
    font-size: 11px;
}
QScrollBar:vertical {
    background: #0b0e13;
    width: 9px;
    margin: 2px;
}
QScrollBar::handle:vertical {
    background: #2c394a;
    min-height: 24px;
    border-radius: 4px;
}
QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical {
    height: 0;
}
QDialog {
    background: #0d1117;
}
QComboBox, QSpinBox {
    background: #141a23;
    color: #dbe4f0;
    border: 1px solid #2f3b4d;
    border-radius: 8px;
    padding: 5px 10px;
    min-height: 20px;
}
QComboBox:hover, QSpinBox:hover {
    border-color: #52657f;
}
QComboBox::drop-down {
    border: 0;
    width: 22px;
}
QComboBox QAbstractItemView {
    background: #141a23;
    color: #dbe4f0;
    border: 1px solid #2f3b4d;
    selection-background-color: #293445;
    selection-color: #f0b94a;
}
QCheckBox {
    color: #dbe4f0;
    spacing: 9px;
}
QCheckBox::indicator {
    width: 15px;
    height: 15px;
    border: 1px solid #33465b;
    border-radius: 4px;
    background: #141a23;
}
QCheckBox::indicator:hover {
    border-color: #527293;
}
QCheckBox::indicator:checked {
    background: #f0b94a;
    border-color: #f0b94a;
}
QLabel#sliderValue:hover {
    color: #f0b94a;
}
QLineEdit {
    background: #141a23;
    color: #dbe4f0;
    border: 1px solid #33465b;
    border-radius: 6px;
    padding: 2px 5px;
    selection-background-color: #334155;
}
QLineEdit:focus {
    border-color: #f0b94a;
}
QLineEdit#valueEdit {
    font-size: 12px;
    font-weight: 600;
    padding: 1px 4px;
}
"""


class _ClickableLabel(QLabel):
    """A label that reports left-button clicks."""

    clicked = Signal()

    def __init__(self, text: str = "") -> None:
        super().__init__(text)
        self.setCursor(Qt.CursorShape.PointingHandCursor)

    def mouseReleaseEvent(self, event) -> None:  # noqa: N802
        inside = self.rect().contains(event.position().toPoint())
        if event.button() == Qt.MouseButton.LeftButton and inside:
            self.clicked.emit()
        super().mouseReleaseEvent(event)


class ValueField(QWidget):
    """A value readout that becomes a text field when clicked.

    Typing an exact number is the only way to reach a slider position the mouse
    cannot hit, so the slot switches in place and keeps the row width the same.
    """

    clicked = Signal()
    submitted = Signal(str)

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self._text = ""
        self._cancelled = False
        self._finishing = False
        self._stack = QStackedLayout(self)
        self._stack.setContentsMargins(0, 0, 0, 0)
        self._label = _ClickableLabel()
        self._label.setObjectName("sliderValue")
        self._label.setAlignment(
            Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter
        )
        self._label.setToolTip("Click to type an exact value.")
        self._edit = QLineEdit()
        self._edit.setObjectName("valueEdit")
        self._edit.setAlignment(Qt.AlignmentFlag.AlignRight)
        self._edit.setFixedWidth(56)
        self._edit.setToolTip("Type a value and press Return.")
        self._edit.editingFinished.connect(self._on_finished)
        self._edit.installEventFilter(self)
        self._stack.addWidget(self._label)
        self._stack.addWidget(self._edit)
        self._stack.setCurrentWidget(self._label)
        self._label.clicked.connect(self.clicked)

    def setText(self, text: str) -> None:
        self._text = text
        self._label.setText(text)

    def text(self) -> str:
        return self._text

    def sizeHint(self) -> QSize:  # noqa: N802
        return self._field_size(self._label.sizeHint())

    def minimumSizeHint(self) -> QSize:  # noqa: N802
        return self._field_size(self._label.minimumSizeHint())

    @staticmethod
    def _field_size(hint: QSize) -> QSize:
        # The hidden line edit must not make every slider row taller.
        return QSize(max(hint.width(), 56), max(hint.height(), 20))

    def begin(self, prefill: str) -> None:
        self._cancelled = False
        self._edit.setText(prefill)
        self._edit.selectAll()
        self._stack.setCurrentWidget(self._edit)
        self._edit.setFocus(Qt.FocusReason.MouseFocusReason)

    def eventFilter(self, obj, event) -> bool:  # noqa: N802
        if obj is self._edit and event.type() == QEvent.Type.KeyPress:
            if event.key() == Qt.Key.Key_Escape:
                self._cancelled = True
                self._finish()
                return True
        return super().eventFilter(obj, event)

    def _on_finished(self) -> None:
        # editingFinished also fires when the field is hidden, so only commit
        # while the edit page is the visible one.
        if self._finishing or self._stack.currentWidget() is not self._edit:
            return
        text = self._edit.text()
        cancelled = self._cancelled
        self._finish()
        if not cancelled:
            self.submitted.emit(text)

    def _finish(self) -> None:
        self._finishing = True
        self._cancelled = False
        self._stack.setCurrentWidget(self._label)
        self._edit.clearFocus()
        self._finishing = False


class StatusPill(QLabel):
    COLORS = {
        "on": ("#70e6a8", "#10261d"),
        "warn": ("#f0b94a", "#2a2212"),
        "off": ("#7e8ea3", "#1a2029"),
        "error": ("#ff9b9b", "#2c181c"),
    }

    def __init__(self, text: str = ""):
        super().__init__()
        self.setObjectName("pill")
        self.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self._state: tuple[str, str] | None = None
        self.set_state("off", text)

    def set_state(self, state: str, text: str):
        # A stylesheet change invalidates layout, so skip ticks where the pill
        # would render exactly the same thing.
        if self._state == (state, text):
            return
        self._state = (state, text)
        color, background = self.COLORS.get(state, self.COLORS["off"])
        self.setText(f"●  {text}")
        self.setStyleSheet(
            "QLabel {"
            f" color: {color}; background: {background};"
            f" border: 1px solid {color}; border-radius: 9px;"
            " padding: 4px 10px; font-size: 10px; font-weight: 700;"
            " letter-spacing: 1px;"
            "}"
        )
