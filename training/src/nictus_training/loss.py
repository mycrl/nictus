"""Reconstruction and temporal-consistency losses for luminance training."""

from __future__ import annotations

from dataclasses import dataclass

import torch
from torch import nn


@dataclass(frozen=True)
class LumaLossWeights:
    """Weights copied into a run so checkpoint evaluation stays reproducible."""

    reconstruction: float
    gradient: float
    temporal: float
    residual: float


@dataclass(frozen=True)
class LumaLossTerms:
    """Detached scalar values used in logs and validation."""

    total: torch.Tensor
    reconstruction: torch.Tensor
    gradient: torch.Tensor
    temporal: torch.Tensor
    residual: torch.Tensor


class LumaEnhancementLoss(nn.Module):
    """Supervise clean targets and the first temporal difference."""

    def __init__(self, weights: LumaLossWeights, halo: int) -> None:
        super().__init__()
        if halo < 0:
            raise ValueError("halo cannot be negative")

        if (
            min(
                weights.reconstruction,
                weights.gradient,
                weights.temporal,
                weights.residual,
            )
            < 0
        ):
            raise ValueError("loss weights cannot be negative")

        self.weights = weights
        self.halo = halo

    def forward(
        self,
        previous_compressed: torch.Tensor,
        current_compressed: torch.Tensor,
        previous_target: torch.Tensor,
        current_target: torch.Tensor,
        previous_residual: torch.Tensor,
        current_residual: torch.Tensor,
    ) -> LumaLossTerms:
        """Calculate losses away from patch boundaries."""

        previous_enhanced = (previous_compressed + previous_residual).clamp(0, 1)
        current_enhanced = (current_compressed + current_residual).clamp(0, 1)

        previous_enhanced, current_enhanced, previous_target, current_target = (
            self._loss_region(previous_enhanced),
            self._loss_region(current_enhanced),
            self._loss_region(previous_target),
            self._loss_region(current_target),
        )
        previous_residual, current_residual = (
            self._loss_region(previous_residual),
            self._loss_region(current_residual),
        )

        reconstruction = 0.5 * (
            self._charbonnier(previous_enhanced, previous_target)
            + self._charbonnier(current_enhanced, current_target)
        )
        gradient = 0.5 * (
            self._gradient(previous_enhanced, previous_target)
            + self._gradient(current_enhanced, current_target)
        )
        temporal = self._charbonnier(
            current_enhanced - previous_enhanced, current_target - previous_target
        )
        residual = torch.cat((previous_residual, current_residual)).abs().mean()
        total = (
            self.weights.reconstruction * reconstruction
            + self.weights.gradient * gradient
            + self.weights.temporal * temporal
            + self.weights.residual * residual
        )
        return LumaLossTerms(
            total=total,
            reconstruction=reconstruction.detach(),
            gradient=gradient.detach(),
            temporal=temporal.detach(),
            residual=residual.detach(),
        )

    def _loss_region(self, tensor: torch.Tensor) -> torch.Tensor:
        if self.halo == 0:
            return tensor

        return tensor[:, :, self.halo : -self.halo, self.halo : -self.halo]

    def _charbonnier(
        self, difference: torch.Tensor, target: torch.Tensor | None = None
    ) -> torch.Tensor:
        error = difference if target is None else difference - target
        return torch.sqrt(error.square() + 1.0e-6).mean()

    def _gradient(self, prediction: torch.Tensor, target: torch.Tensor) -> torch.Tensor:
        prediction_x, prediction_y = (
            prediction[:, :, :, 1:] - prediction[:, :, :, :-1],
            prediction[:, :, 1:, :] - prediction[:, :, :-1, :],
        )
        target_x, target_y = (
            target[:, :, :, 1:] - target[:, :, :, :-1],
            target[:, :, 1:, :] - target[:, :, :-1, :],
        )
        return torch.sqrt(
            (prediction_x - target_x).square().mean()
            + (prediction_y - target_y).square().mean()
            + 1.0e-6
        )
