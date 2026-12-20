"""Environment checks for the isolated CUDA training installation."""

from __future__ import annotations

import platform
import sys
from typing import Any

from nictus_training.config import TrainingSettings


def environment_report(
    settings: TrainingSettings, probe_codecs: bool = False
) -> dict[str, Any]:
    """Inspect Python, CUDA, WGC, and optional persistent codec creation."""

    import torch

    report: dict[str, Any] = {
        "python": sys.version,
        "platform": platform.platform(),
        "executable": sys.executable,
        "torch": torch.__version__,
        "torch_cuda": torch.version.cuda,
        "cuda_available": torch.cuda.is_available(),
        "configured_gpu": settings.encoder.gpu_id,
        "capture": {
            "size": [settings.capture.width, settings.capture.height],
            "fps": settings.capture.fps,
            "monitor_index": settings.capture.monitor_index,
        },
        "bitrates_bps": settings.encoder.bitrates_bps,
    }

    if torch.cuda.is_available():
        index = settings.encoder.gpu_id
        report["gpu"] = {
            "name": torch.cuda.get_device_name(index),
            "memory_bytes": torch.cuda.get_device_properties(index).total_memory,
            "capability": torch.cuda.get_device_capability(index),
        }

    try:
        import PyNvVideoCodec

        report["pynvvideocodec"] = PyNvVideoCodec.__version__
    except Exception as error:  # noqa: BLE001
        report["pynvvideocodec_error"] = str(error)

    try:
        import windows_capture

        report["windows_capture"] = getattr(windows_capture, "__version__", "2.0.1")
    except Exception as error:  # noqa: BLE001
        report["windows_capture_error"] = str(error)

    if probe_codecs:
        if not torch.cuda.is_available():
            raise RuntimeError("cannot probe NVENC/NVDEC without CUDA")

        from nictus_training.codec import NvidiaCodecProfile

        report["codec_sessions"] = {}
        sessions = []

        for bitrate in settings.encoder.bitrates_bps:
            codec = NvidiaCodecProfile(
                settings.encoder,
                bitrate,
                settings.capture.width,
                settings.capture.height,
                settings.capture.fps,
            )
            sessions.append(codec)
            report["codec_sessions"][bitrate] = "created"

        del sessions

    return report
