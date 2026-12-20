from pathlib import Path

from nictus_training.config import TrainingSettings


def test_example_configuration_loads() -> None:
    settings = TrainingSettings.load(Path(__file__).parents[1] / "config.example.toml")
    assert settings.capture.fps > 0
    assert settings.capture.monitor_index > 0
    assert settings.capture.width > 0
    assert settings.capture.height > 0
    assert settings.encoder.bitrates_bps == (250_000, 500_000, 1_000_000)
    assert settings.encoder.gpu_id == settings.training.gpu_id
