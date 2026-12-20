"""Non-blocking preview mailboxes for raw WGC and decoded codec frames."""

from __future__ import annotations

import threading
from dataclasses import dataclass

import numpy as np
import torch


@dataclass(frozen=True)
class PreviewSnapshot:
    """Latest immutable frame references for the GUI thread."""

    raw_version: int
    raw_bgra: torch.Tensor | None
    decoded_versions: tuple[int, ...]
    decoded_rgb: tuple[np.ndarray | None, ...]


class PreviewMailbox:
    """Keep only the newest preview frame without backpressuring producers."""

    def __init__(self, profile_count: int, fps: int) -> None:
        if profile_count <= 0 or fps <= 0:
            raise ValueError("preview profile_count and fps must be positive")

        self._enabled = threading.Event()
        self._lock = threading.Lock()
        self._raw_version = 0
        self._raw: torch.Tensor | None = None
        self._decoded_versions = [0] * profile_count
        self._decoded: list[np.ndarray | None] = [None] * profile_count
        self.interval = 1.0 / fps

    @property
    def enabled(self) -> bool:
        return self._enabled.is_set()

    def enable(self) -> None:
        """Allow codec workers to publish low-rate display copies."""

        self._enabled.set()

    def disable(self) -> None:
        """Prevent further GPU-to-CPU preview copies."""

        self._enabled.clear()

    def publish_raw(self, bgra: torch.Tensor) -> None:
        """Retain the immutable CPU BGRA frame already created by WGC."""

        if not self.enabled:
            return

        with self._lock:
            self._raw = bgra
            self._raw_version += 1

    def publish_decoded(self, profile_index: int, rgb: torch.Tensor) -> None:
        """Copy one throttled NVDEC RGB frame into a GUI-owned NumPy array."""

        if not self.enabled:
            return

        cpu = rgb.detach().to(device="cpu", non_blocking=False)
        array = cpu.numpy()

        if array.ndim == 4:
            array = array[0]

        if array.ndim != 3:
            raise ValueError("decoded preview must have shape [3,H,W] or [H,W,3]")

        if array.shape[0] == 3 and array.shape[-1] != 3:
            array = array.transpose(1, 2, 0)

        if array.shape[-1] != 3:
            raise ValueError("decoded preview must contain three RGB channels")

        if array.dtype != np.uint8:
            values = array.astype(np.float32)

            if np.nanmax(values) <= 1.5:
                values *= 255.0

            array = np.rint(np.clip(values, 0.0, 255.0)).astype(np.uint8)

        array = np.ascontiguousarray(array)

        with self._lock:
            self._decoded[profile_index] = array
            self._decoded_versions[profile_index] += 1

    def snapshot(self) -> PreviewSnapshot:
        """Return a consistent set of references without waiting on producers."""

        with self._lock:
            return PreviewSnapshot(
                raw_version=self._raw_version,
                raw_bgra=self._raw,
                decoded_versions=tuple(self._decoded_versions),
                decoded_rgb=tuple(self._decoded),
            )
