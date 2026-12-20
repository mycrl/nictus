"""Versioned configuration loaded from TOML."""

from __future__ import annotations

import tomllib
from ctypes import POINTER, WINFUNCTYPE, Structure, byref, c_void_p, sizeof, windll
from ctypes.wintypes import BOOL, DWORD, HANDLE, LPARAM, RECT
from dataclasses import asdict, dataclass, replace
from pathlib import Path
from typing import Any


class _MonitorInfo(Structure):
    _fields_ = [
        ("cbSize", DWORD),
        ("rcMonitor", RECT),
        ("rcWork", RECT),
        ("dwFlags", DWORD),
    ]


def _monitor_bounds() -> list[tuple[bool, int, int]]:
    """Return WGC enumeration order, primary flag, width, and height."""

    user32 = windll.user32
    user32.SetProcessDpiAwarenessContext.argtypes = [c_void_p]
    user32.SetProcessDpiAwarenessContext.restype = BOOL
    user32.SetProcessDpiAwarenessContext(c_void_p(-4))
    user32.GetMonitorInfoW.argtypes = [HANDLE, POINTER(_MonitorInfo)]
    user32.GetMonitorInfoW.restype = BOOL
    callback_type = WINFUNCTYPE(BOOL, HANDLE, c_void_p, POINTER(RECT), LPARAM)
    monitors: list[tuple[bool, int, int]] = []

    def collect(monitor: int, _: int, __: object, ___: int) -> bool:
        info = _MonitorInfo(cbSize=sizeof(_MonitorInfo))

        if user32.GetMonitorInfoW(monitor, byref(info)):
            monitors.append(
                (
                    bool(info.dwFlags & 1),
                    info.rcMonitor.right - info.rcMonitor.left,
                    info.rcMonitor.bottom - info.rcMonitor.top,
                )
            )

        return True

    callback = callback_type(collect)
    user32.EnumDisplayMonitors.argtypes = [c_void_p, c_void_p, callback_type, LPARAM]
    user32.EnumDisplayMonitors.restype = BOOL

    if not user32.EnumDisplayMonitors(None, None, callback, 0) or not monitors:
        raise RuntimeError("failed to enumerate Windows monitors")

    return monitors


@dataclass(frozen=True)
class CaptureConfig:
    """One fixed Windows Graphics Capture target."""

    fps: int
    cursor: bool
    draw_border: bool
    queue_capacity: int
    monitor_index: int = 0
    width: int = 0
    height: int = 0


@dataclass(frozen=True)
class EncoderConfig:
    """NVIDIA device and the only encoding value allowed to vary: target bitrate."""

    codec: str
    gpu_id: int
    bitrates_bps: tuple[int, ...]

    def validate(self) -> None:
        if self.codec not in {"h264", "hevc", "av1"}:
            raise ValueError("codec must be h264, hevc, or av1")

        if not self.bitrates_bps or any(value <= 0 for value in self.bitrates_bps):
            raise ValueError("bitrates_bps must contain positive integer bitrates")

        if len(set(self.bitrates_bps)) != len(self.bitrates_bps):
            raise ValueError("bitrates_bps must not contain duplicates")


@dataclass(frozen=True)
class ModelConfig:
    """Architecture settings shared by training and ONNX export."""

    channels: int
    blocks: int
    residual_limit: float

    def validate(self) -> None:
        if self.channels <= 0 or self.blocks <= 0:
            raise ValueError("model channels and blocks must be positive")

        if not 0.0 < self.residual_limit < 1.0:
            raise ValueError("residual_limit must be between zero and one")


@dataclass(frozen=True)
class PreviewConfig:
    """Optional two-pipeline visual preview settings."""

    enabled: bool
    fps: int
    panel_width: int

    def validate(self) -> None:
        if self.fps <= 0 or self.panel_width <= 0:
            raise ValueError("preview fps and panel_width must be positive")


@dataclass(frozen=True)
class TrainingConfig:
    """Online optimizer, replay, and output settings."""

    gpu_id: int
    batch_size: int
    patch_size: int
    halo: int
    replay_windows: int
    minimum_windows: int
    learning_rate: float
    weight_decay: float
    gradient_accumulation: int
    gradient_clip: float
    steps: int
    save_every: int
    validation_every: int
    validation_batches: int
    output_dir: str
    charbonnier_weight: float
    gradient_weight: float
    temporal_weight: float
    residual_weight: float

    def validate(self, width: int, height: int) -> None:
        if self.batch_size <= 0 or self.patch_size <= 0:
            raise ValueError("batch_size and patch_size must be positive")

        if self.halo < 0 or (self.patch_size + 2 * self.halo) > min(width, height):
            raise ValueError(
                "patch_size plus both halos must fit inside a captured frame"
            )

        if self.minimum_windows < 2 or self.replay_windows < self.minimum_windows:
            raise ValueError(
                "replay_windows must be at least minimum_windows and minimum_windows must be at least two"
            )

        if self.gradient_accumulation <= 0 or self.steps <= 0:
            raise ValueError("gradient_accumulation and steps must be positive")

        if (
            self.save_every <= 0
            or self.validation_every <= 0
            or self.validation_batches <= 0
        ):
            raise ValueError("checkpoint and validation intervals must be positive")

        if (
            min(
                self.charbonnier_weight,
                self.gradient_weight,
                self.temporal_weight,
                self.residual_weight,
            )
            < 0
        ):
            raise ValueError("loss weights cannot be negative")


@dataclass(frozen=True)
class TrainingSettings:
    """Complete validated configuration for one capture-resolution run."""

    capture: CaptureConfig
    encoder: EncoderConfig
    model: ModelConfig
    training: TrainingConfig
    preview: PreviewConfig

    @classmethod
    def load(cls, path: str | Path) -> TrainingSettings:
        with Path(path).open("rb") as stream:
            raw = tomllib.load(stream)

        try:
            capture = CaptureConfig(**raw["capture"])
            encoder = EncoderConfig(**raw["encoder"])
            model = ModelConfig(**raw["model"])
            training = TrainingConfig(**raw["training"])
            preview = PreviewConfig(
                **raw.get("preview", {"enabled": False, "fps": 4, "panel_width": 480})
            )
        except (KeyError, TypeError) as error:
            raise ValueError(f"invalid training configuration: {error}") from error

        if capture.monitor_index == 0 or (capture.width == 0 and capture.height == 0):
            monitors = _monitor_bounds()

            if capture.monitor_index == 0:
                primary = next(
                    (
                        (index, width, height)
                        for index, (is_primary, width, height) in enumerate(
                            monitors, start=1
                        )
                        if is_primary
                    ),
                    None,
                )

                if primary is None:
                    raise RuntimeError("Windows did not report a primary monitor")

                index, width, height = primary

                if capture.width == 0 and capture.height == 0:
                    capture = replace(
                        capture,
                        monitor_index=index,
                        width=width,
                        height=height,
                    )
                else:
                    capture = replace(capture, monitor_index=index)
            elif capture.width == 0 and capture.height == 0:
                if capture.monitor_index > len(monitors):
                    raise ValueError(
                        f"monitor_index {capture.monitor_index} does not exist; "
                        f"found {len(monitors)} active monitors"
                    )

                _, width, height = monitors[capture.monitor_index - 1]
                capture = replace(capture, width=width, height=height)

        encoder = EncoderConfig(
            **{
                **asdict(encoder),
                "bitrates_bps": tuple(encoder.bitrates_bps),
            }
        )
        settings = cls(
            capture=capture,
            encoder=encoder,
            model=model,
            training=training,
            preview=preview,
        )
        settings.validate()
        return settings

    def validate(self) -> None:
        capture = self.capture
        encoder = self.encoder
        model = self.model
        training = self.training
        preview = self.preview

        if capture.monitor_index < 0:
            raise ValueError(
                "monitor_index must be zero for primary or a positive WGC index"
            )

        if (
            capture.width <= 0
            or capture.height <= 0
            or capture.width % 2
            or capture.height % 2
        ):
            raise ValueError(
                "capture width and height must be resolved positive even numbers; "
                "automatic sizing is available only for the primary monitor"
            )

        if capture.fps <= 0 or capture.queue_capacity <= 0:
            raise ValueError("capture fps and queue_capacity must be positive")

        if (
            encoder.gpu_id < 0
            or training.gpu_id < 0
            or encoder.gpu_id != training.gpu_id
        ):
            raise ValueError(
                "encoding, decoding, and training must use the same non-negative GPU"
            )

        encoder.validate()
        model.validate()
        training.validate(capture.width, capture.height)
        preview.validate()

    def as_dict(self) -> dict[str, Any]:
        """Return a JSON-compatible representation stored beside checkpoints."""

        return asdict(self)
