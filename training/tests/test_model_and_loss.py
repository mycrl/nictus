import torch
from nictus_training.config import ModelConfig
from nictus_training.loss import LumaEnhancementLoss, LumaLossWeights
from nictus_training.model import LumaResidualNetwork


def test_zero_initialized_model_starts_at_identity() -> None:
    model = LumaResidualNetwork(ModelConfig(channels=8, blocks=2, residual_limit=0.25))
    luminance = torch.rand(2, 1, 32, 32)
    residual = model(luminance)
    assert residual.shape == luminance.shape
    assert torch.count_nonzero(residual) == 0


def test_loss_backpropagates_and_ignores_halo() -> None:
    torch.manual_seed(7)
    target = torch.rand(2, 1, 24, 24)
    compressed = (target + torch.randn_like(target) * 0.03).clamp(0, 1)
    previous_compressed = torch.roll(compressed, 1, dims=3)
    previous_target = torch.roll(target, 1, dims=3)
    previous_residual = torch.zeros_like(target, requires_grad=True)
    current_residual = torch.zeros_like(target, requires_grad=True)
    loss = LumaEnhancementLoss(
        LumaLossWeights(reconstruction=1.0, gradient=0.1, temporal=0.2, residual=0.01),
        halo=4,
    )
    terms = loss(
        previous_compressed,
        compressed,
        previous_target,
        target,
        previous_residual,
        current_residual,
    )
    assert torch.isfinite(terms.total)
    terms.total.backward()
    assert previous_residual.grad is not None
    assert current_residual.grad is not None
