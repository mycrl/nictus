"""Small fully-convolutional luminance residual network."""

from __future__ import annotations

import torch
from torch import nn

from nictus_training.config import ModelConfig


class DepthwiseResidualBlock(nn.Module):
    """A local depthwise-separable block with an identity skip."""

    def __init__(self, channels: int) -> None:
        super().__init__()
        self.depthwise = nn.Conv2d(channels, channels, 3, padding=1, groups=channels)
        self.pointwise = nn.Conv2d(channels, channels, 1)
        self.activation = nn.LeakyReLU(0.1, inplace=True)

    def forward(self, inputs: torch.Tensor) -> torch.Tensor:
        return inputs + self.pointwise(self.activation(self.depthwise(inputs)))


class LumaResidualNetwork(nn.Module):
    """Predict a bounded residual for one normalized luminance plane."""

    def __init__(self, config: ModelConfig) -> None:
        super().__init__()
        config.validate()
        self.config = config
        self.stem = nn.Conv2d(1, config.channels, 3, padding=1)
        self.activation = nn.LeakyReLU(0.1, inplace=True)
        self.blocks = nn.ModuleList(
            DepthwiseResidualBlock(config.channels) for _ in range(config.blocks)
        )
        self.head = nn.Conv2d(config.channels, 1, 3, padding=1)
        nn.init.zeros_(self.head.weight)
        nn.init.zeros_(self.head.bias)

    def forward(self, luminance: torch.Tensor) -> torch.Tensor:
        """Return a residual with the same shape as ``luminance``."""

        if not torch.onnx.is_in_onnx_export() and (
            luminance.ndim != 4 or luminance.shape[1] != 1
        ):
            raise ValueError("luminance must have shape [batch, 1, height, width]")

        features = self.activation(self.stem(luminance))

        for block in self.blocks:
            features = block(features)

        residual = self.head(features)
        return residual.clamp(-self.config.residual_limit, self.config.residual_limit)
