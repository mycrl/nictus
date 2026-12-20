"""PySide6 window showing WGC input and each NVENC/NVDEC result."""

from __future__ import annotations

import sys
import time
from collections.abc import Callable

from PySide6.QtCore import Qt
from PySide6.QtGui import QCloseEvent, QImage, QPixmap
from PySide6.QtWidgets import (
    QApplication,
    QGridLayout,
    QLabel,
    QMainWindow,
    QVBoxLayout,
    QWidget,
)

from nictus_training.config import TrainingSettings
from nictus_training.preview import PreviewMailbox


class _PreviewMainWindow(QMainWindow):
    """Forward the native close event to the training loop controller."""

    def __init__(self, on_close: Callable[[], None]) -> None:
        super().__init__()
        self._on_close = on_close

    def closeEvent(self, event: QCloseEvent) -> None:
        self._on_close()
        event.accept()


def _bitrate_label(bitrate: int) -> str:
    if bitrate >= 1_000_000:
        return f"{bitrate / 1_000_000:g} Mbps"

    return f"{bitrate / 1_000:g} kbps"


class PreviewWindow:
    """Drain latest preview mailboxes from the Qt main-thread training loop."""

    def __init__(self, mailbox: PreviewMailbox, settings: TrainingSettings) -> None:
        self.mailbox = mailbox
        self.settings = settings
        self.app = QApplication.instance() or QApplication(sys.argv[:1])
        self.window = _PreviewMainWindow(self._mark_closed)
        self.window.setWindowTitle("Nictus training preview — original / NVENC → NVDEC")
        self.window.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose, False)
        self.panel_width = settings.preview.panel_width
        self.panel_height = round(
            self.panel_width * settings.capture.height / settings.capture.width
        )
        self._last_update = 0.0
        self._raw_version = -1
        self._decoded_versions = [-1] * len(settings.encoder.bitrates_bps)
        self._image_labels: dict[int, QLabel] = {}
        self._closed = False

        central = QWidget()
        grid = QGridLayout(central)
        panels = [(-1, "Original · WGC")] + [
            (index, _bitrate_label(bitrate))
            for index, bitrate in enumerate(settings.encoder.bitrates_bps)
        ]
        columns = 1 if len(panels) == 1 else 2

        for position, (index, title) in enumerate(panels):
            container = QWidget()
            layout = QVBoxLayout(container)
            heading = QLabel(title)
            heading.setAlignment(Qt.AlignmentFlag.AlignCenter)
            image = QLabel("等待捕获…" if index == -1 else "等待解码…")
            image.setAlignment(Qt.AlignmentFlag.AlignCenter)
            image.setFixedSize(self.panel_width, self.panel_height)
            layout.addWidget(heading)
            layout.addWidget(image)
            grid.addWidget(
                container,
                position // columns,
                position % columns,
            )
            self._image_labels[index] = image

        self.window.setCentralWidget(central)
        rows = (len(panels) + columns - 1) // columns
        self.window.resize(
            columns * (self.panel_width + 24),
            rows * (self.panel_height + 56),
        )
        self.window.show()
        self.mailbox.enable()

    @property
    def closed(self) -> bool:
        return self._closed

    def pump(self) -> None:
        """Process Qt events and refresh displayed images at the configured FPS."""

        self.app.processEvents()

        if self._closed:
            return

        now = time.monotonic()

        if now - self._last_update < self.mailbox.interval:
            return

        self._last_update = now
        snapshot = self.mailbox.snapshot()

        if snapshot.raw_bgra is not None and snapshot.raw_version != self._raw_version:
            self._raw_version = snapshot.raw_version
            pixels = snapshot.raw_bgra.numpy()
            height, width, _ = pixels.shape
            image = QImage(
                pixels.data,
                width,
                height,
                pixels.strides[0],
                QImage.Format.Format_RGB32,
            ).copy()
            self._show(-1, image)

        for index, value in enumerate(snapshot.decoded_rgb):
            if (
                value is None
                or snapshot.decoded_versions[index] == self._decoded_versions[index]
            ):
                continue

            self._decoded_versions[index] = snapshot.decoded_versions[index]
            height, width, _ = value.shape
            image = QImage(
                value.data,
                width,
                height,
                width * 3,
                QImage.Format.Format_RGB888,
            ).copy()
            self._show(index, image)

    def close(self) -> None:
        """Stop preview copies and close the window."""

        if self._closed:
            return

        self._closed = True
        self.mailbox.disable()
        self.window.close()
        self.app.processEvents()

    def _show(self, index: int, image: QImage) -> None:
        pixmap = QPixmap.fromImage(image).scaled(
            self.panel_width,
            self.panel_height,
            Qt.AspectRatioMode.KeepAspectRatio,
            Qt.TransformationMode.SmoothTransformation,
        )
        self._image_labels[index].setPixmap(pixmap)

    def _mark_closed(self) -> None:
        self._closed = True
        self.mailbox.disable()
