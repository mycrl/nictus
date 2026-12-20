from pathlib import Path

import torch
from nictus_training.config import ModelConfig, TrainingSettings
from nictus_training.export import export_checkpoint
from nictus_training.model import LumaResidualNetwork


def test_checkpoint_exports_fp16_onnx(tmp_path: Path) -> None:
    settings = TrainingSettings.load(
        Path(__file__).parents[1] / "config.example.toml"
    ).as_dict()
    settings["capture"].update(width=64, height=64)
    settings["training"].update(patch_size=24, halo=4)
    model_config = ModelConfig(channels=4, blocks=1, residual_limit=0.25)
    checkpoint = {
        "step": 1,
        "model": LumaResidualNetwork(model_config).state_dict(),
        "model_config": model_config.__dict__,
        "settings": settings,
    }
    checkpoint_path = tmp_path / "model.pt"
    torch.save(checkpoint, checkpoint_path)
    output = export_checkpoint(checkpoint_path)
    assert (output / "model.onnx").is_file()
    assert (output / "manifest.json").is_file()
