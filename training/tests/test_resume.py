import json
from pathlib import Path

from nictus_training.trainer import OnlineTrainer


def test_resume_directory_resolves_latest_checkpoint(tmp_path: Path) -> None:
    latest = tmp_path / "latest.pt"
    latest.write_bytes(b"checkpoint")
    assert OnlineTrainer._resolve_resume_path(tmp_path) == latest.resolve()


def test_saved_best_validation_is_read_from_run_directory(tmp_path: Path) -> None:
    (tmp_path / "validation.json").write_text(
        json.dumps({"step": 1200, "total": 0.125}),
        encoding="utf-8",
    )
    assert OnlineTrainer._saved_best_validation(tmp_path) == 0.125


def test_existing_checkpoint_search_prefers_canonical_and_falls_back_to_legacy(
    tmp_path: Path,
) -> None:
    legacy = tmp_path / "run-old"
    legacy.mkdir()
    legacy_checkpoint = legacy / "latest.pt"
    legacy_checkpoint.write_bytes(b"legacy")
    assert (
        OnlineTrainer._find_existing_checkpoint(tmp_path) == legacy_checkpoint.resolve()
    )

    canonical = tmp_path / "latest.pt"
    canonical.write_bytes(b"canonical")
    assert OnlineTrainer._find_existing_checkpoint(tmp_path) == canonical.resolve()
