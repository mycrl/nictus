"""Fixed-rate WGC capture feeding an owned, bounded CPU queue."""

from __future__ import annotations

import queue
import threading
import time
from dataclasses import dataclass

import numpy as np
import torch

from nictus_training.config import CaptureConfig


@dataclass(frozen=True)
class CapturedBgra:
    """An owned CPU capture frame ready for one asynchronous H2D upload."""

    frame_id: int
    timestamp_us: int
    pixels: torch.Tensor


class WgcCapture:
    """Wrap windows-capture and pace duplicate frames at the configured FPS."""

    def __init__(self, config: CaptureConfig) -> None:
        self.config = config
        self.frames: queue.Queue[CapturedBgra] = queue.Queue(
            maxsize=config.queue_capacity
        )
        self._latest_lock = threading.Lock()
        self._latest: torch.Tensor | None = None
        self._stop = threading.Event()
        self._closed = threading.Event()
        self._failure: BaseException | None = None
        self._capture = None
        self._control = None
        self._pacer: threading.Thread | None = None
        self.updated_frames = 0
        self.published_frames = 0
        self.dropped_frames = 0
        self.duplicate_frames = 0
        self._last_source: torch.Tensor | None = None

    def start(self) -> None:
        """Create the WGC session and start fixed-rate publication."""

        try:
            from windows_capture import WindowsCapture
        except ImportError as error:
            raise RuntimeError(
                "windows-capture is unavailable outside the Nictus Conda environment"
            ) from error

        capture = WindowsCapture(
            cursor_capture=self.config.cursor,
            draw_border=self.config.draw_border,
            monitor_index=self.config.monitor_index,
            minimum_update_interval=None,
        )

        @capture.event
        def on_frame_arrived(frame, _capture_control) -> None:
            if frame.width != self.config.width or frame.height != self.config.height:
                self._fail(
                    RuntimeError(
                        f"capture changed to {frame.width}x{frame.height}; "
                        f"the fixed model resolution is {self.config.width}x{self.config.height}"
                    )
                )
                _capture_control.stop()
                return

            owned = torch.empty(
                (self.config.height, self.config.width, 4),
                dtype=torch.uint8,
                pin_memory=True,
            )
            np.copyto(owned.numpy(), frame.frame_buffer, casting="no")

            with self._latest_lock:
                self._latest = owned

            self.updated_frames += 1

        @capture.event
        def on_closed() -> None:
            self._closed.set()

        self._capture = capture
        self._control = capture.start_free_threaded()
        self._pacer = threading.Thread(target=self._pace, name="wgc-pacer", daemon=True)
        self._pacer.start()

    def stop(self) -> None:
        """Stop capture and pacing without waiting on a training consumer."""

        self._stop.set()

        if self._control is not None:
            try:
                self._control.stop()
            except RuntimeError:
                pass

        if self._pacer is not None and self._pacer is not threading.current_thread():
            self._pacer.join(timeout=2.0)

    def _pace(self) -> None:
        interval = 1.0 / self.config.fps
        deadline = time.perf_counter()
        emitted = 0

        while not self._stop.is_set():
            with self._latest_lock:
                latest = self._latest

            if latest is not None:
                captured = CapturedBgra(
                    frame_id=emitted,
                    timestamp_us=round(emitted * 1_000_000 / self.config.fps),
                    pixels=latest,
                )

                try:
                    self.frames.put_nowait(captured)
                    self.published_frames += 1

                    if latest is self._last_source:
                        self.duplicate_frames += 1
                    else:
                        self._last_source = latest

                except queue.Full:
                    self.dropped_frames += 1

                emitted += 1

            deadline += interval
            delay = deadline - time.perf_counter()

            if delay > 0:
                self._stop.wait(delay)
            elif delay < -interval:
                deadline = time.perf_counter()

    def _fail(self, error: BaseException) -> None:
        self._failure = error
        self._stop.set()

    def raise_if_failed(self) -> None:
        """Surface capture resize and callback failures from the owning thread."""

        if self._failure is not None:
            raise RuntimeError("Windows Graphics Capture failed") from self._failure

        if self._closed.is_set() or (
            self._control is not None
            and self._control.is_finished()
            and not self._stop.is_set()
        ):
            raise RuntimeError("Windows Graphics Capture closed unexpectedly")

    def stats(self) -> dict[str, int]:
        """Return source, duplicate, and backpressure counters."""

        return {
            "wgc_updates": self.updated_frames,
            "capture_published": self.published_frames,
            "capture_dropped": self.dropped_frames,
            "capture_duplicates": self.duplicate_frames,
        }
