"""GPU-only conversions between captured BGRA, NV12, and model luminance."""

from __future__ import annotations

import torch

_LUMA = (0.2126, 0.7152, 0.0722)
_BT709_LIMITED_RED = (0.182586, -0.100644, 0.439215)
_BT709_LIMITED_GREEN = (0.614231, -0.338572, -0.398942)
_BT709_LIMITED_BLUE = (0.062007, 0.439215, -0.040273)


class CapturePreprocessor:
    """Create one reusable NV12 input and the clean luminance target."""

    def prepare(self, bgra: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor]:
        """Convert uint8 HWC BGRA on the CUDA device to NV12 and FP32 luma."""

        if bgra.ndim != 3 or bgra.shape[2] != 4 or bgra.dtype != torch.uint8:
            raise ValueError(
                "captured frame must be uint8 BGRA with shape [height, width, 4]"
            )

        if not bgra.is_cuda:
            raise ValueError("captured frame must be uploaded before pixel conversion")

        height, width, _ = bgra.shape

        if height % 2 or width % 2:
            raise ValueError("NV12 requires even height and width")

        rgb = bgra[:, :, [2, 1, 0]].to(torch.float32).mul_(1.0 / 255.0)
        luminance = (
            rgb[:, :, 0] * _LUMA[0] + rgb[:, :, 1] * _LUMA[1] + rgb[:, :, 2] * _LUMA[2]
        )
        nv12 = torch.empty(
            (height + height // 2, width), dtype=torch.uint8, device=bgra.device
        )

        red, green, blue = rgb[:, :, 0], rgb[:, :, 1], rgb[:, :, 2]
        nv12[:height].copy_(
            self._as_byte(
                16.0 + 219.0 * (red * _LUMA[0] + green * _LUMA[1] + blue * _LUMA[2])
            )
        )

        chroma_rgb = rgb.reshape(height // 2, 2, width // 2, 2, 3).mean(dim=(1, 3))
        red, green, blue = chroma_rgb[:, :, 0], chroma_rgb[:, :, 1], chroma_rgb[:, :, 2]
        cb = 128.0 + 224.0 * (
            red * _BT709_LIMITED_RED[1]
            + green * _BT709_LIMITED_GREEN[1]
            + blue * _BT709_LIMITED_BLUE[1]
        )
        cr = 128.0 + 224.0 * (
            red * _BT709_LIMITED_RED[2]
            + green * _BT709_LIMITED_GREEN[2]
            + blue * _BT709_LIMITED_BLUE[2]
        )
        nv12[height:].copy_(
            self._as_byte(torch.stack((cb, cr), dim=-1).reshape(height // 2, width))
        )
        return nv12, luminance

    @staticmethod
    def _as_byte(values: torch.Tensor) -> torch.Tensor:
        return values.round_().clamp_(0, 255).to(torch.uint8)


class DecodedLuma:
    """Convert NVDEC RGB output into the exact luminance seen by core."""

    def from_rgb(self, rgb: torch.Tensor) -> torch.Tensor:
        """Return FP16 H/W luminance from an NVDEC RGB tensor."""

        if not rgb.is_cuda:
            raise ValueError("decoded RGB must remain in CUDA memory")

        if rgb.dtype == torch.uint8:
            rgb = rgb.to(torch.float32).mul_(1.0 / 255.0)
        else:
            rgb = rgb.to(torch.float32)

        if rgb.ndim == 3:
            if rgb.shape[0] == 3:
                rgb = rgb.unsqueeze(0)
            elif rgb.shape[-1] == 3:
                rgb = rgb.permute(2, 0, 1).unsqueeze(0)

        if rgb.ndim != 4:
            raise ValueError(
                f"decoded RGB must have shape [1,3,H,W], [3,H,W], or [H,W,3]; "
                f"received shape={tuple(rgb.shape)}, dtype={rgb.dtype}"
            )

        if rgb.shape[1] != 3 and rgb.shape[-1] == 3:
            rgb = rgb.permute(0, 3, 1, 2)

        if rgb.shape[0] == 1:
            rgb = rgb[0]

        if rgb.shape[0] != 3:
            raise ValueError(
                f"NVDEC RGB output must use three channels; "
                f"received shape={tuple(rgb.shape)}, dtype={rgb.dtype}"
            )

        return (
            (rgb[0] * _LUMA[0] + rgb[1] * _LUMA[1] + rgb[2] * _LUMA[2])
            .half()
            .contiguous()
        )
