"""Bounded CUDA-resident windows shared by codec workers and the trainer."""

from __future__ import annotations

import threading
from collections import deque
from dataclasses import dataclass

import torch


@dataclass(frozen=True)
class PairedFrame:
    """One clean/decompressed frame pair with exact codec identity."""

    profile_index: int
    frame_id: int
    timestamp: int
    target: torch.Tensor
    compressed: torch.Tensor


@dataclass(frozen=True)
class TrainingWindow:
    """Two consecutive paired frames used for reconstruction and stability."""

    profile_index: int
    first_frame_id: int
    second_frame_id: int
    previous_target: torch.Tensor
    current_target: torch.Tensor
    previous_compressed: torch.Tensor
    current_compressed: torch.Tensor


class GpuReplayBuffer:
    """Keep bounded windows in VRAM without blocking codec producers."""

    def __init__(
        self, profile_count: int, window_capacity: int, validation_capacity: int = 32
    ) -> None:
        if (
            profile_count <= 0
            or window_capacity < profile_count
            or validation_capacity < 0
        ):
            raise ValueError("invalid replay buffer capacities")

        self._training = [
            deque(maxlen=max(1, window_capacity // profile_count))
            for _ in range(profile_count)
        ]
        self._validation = [
            deque(maxlen=max(1, validation_capacity // profile_count))
            for _ in range(profile_count)
        ]
        self._validation_capacity = validation_capacity
        self._last: list[PairedFrame | None] = [None] * profile_count
        self._accepted = 0
        self._published = 0
        self._non_consecutive = 0
        self._lock = threading.Lock()

    def publish(self, paired: PairedFrame) -> None:
        """Publish a pair and form a window only when frame IDs are consecutive."""

        with self._lock:
            previous = self._last[paired.profile_index]
            self._last[paired.profile_index] = paired

            if previous is None:
                return

            if paired.frame_id != previous.frame_id + 1:
                self._non_consecutive += 1
                return

            window = TrainingWindow(
                profile_index=paired.profile_index,
                first_frame_id=previous.frame_id,
                second_frame_id=paired.frame_id,
                previous_target=previous.target,
                current_target=paired.target,
                previous_compressed=previous.compressed,
                current_compressed=paired.compressed,
            )
            self._accepted += 1

            if self._accepted % 16 == 0 and self._validation_capacity > 0:
                validation = self._validation[paired.profile_index]

                if len(validation) < validation.maxlen:
                    validation.append(window)
                else:
                    self._training[paired.profile_index].append(window)
            else:
                self._training[paired.profile_index].append(window)

            self._published += 1

    def training_snapshot(self) -> dict[int, tuple[TrainingWindow, ...]]:
        """Return immutable tuple views so GPU tensors outlive ring eviction."""

        with self._lock:
            return {
                index: tuple(windows)
                for index, windows in enumerate(self._training)
                if windows
            }

    def validation_snapshot(self) -> dict[int, tuple[TrainingWindow, ...]]:
        """Return frozen validation windows collected during warmup."""

        with self._lock:
            return {
                index: tuple(windows)
                for index, windows in enumerate(self._validation)
                if windows
            }

    def clear_training(self) -> None:
        """Reset trainable samples after a codec discontinuity."""

        with self._lock:
            for windows in self._training:
                windows.clear()

    def stats(self) -> dict[str, int]:
        """Return counters suitable for periodic logging."""

        with self._lock:
            return {
                "training_windows": sum(len(windows) for windows in self._training),
                "validation_windows": sum(len(windows) for windows in self._validation),
                "windows_published": self._published,
                "non_consecutive_pairs": self._non_consecutive,
            }

    @property
    def profile_count(self) -> int:
        return len(self._training)
