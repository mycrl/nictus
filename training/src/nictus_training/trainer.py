"""CUDA patch sampling, optimizer loop, validation, and checkpoints."""

from __future__ import annotations

import json
import math
import random
import time
from dataclasses import asdict
from pathlib import Path
from typing import TYPE_CHECKING

import torch

from nictus_training.config import ModelConfig, TrainingSettings
from nictus_training.loss import LumaEnhancementLoss, LumaLossTerms, LumaLossWeights
from nictus_training.model import LumaResidualNetwork
from nictus_training.pipeline import LiveTrainingPipeline
from nictus_training.replay import TrainingWindow

if TYPE_CHECKING:
    from nictus_training.preview_window import PreviewWindow


class GpuPatchSampler:
    """Build aligned two-frame patch batches without leaving CUDA memory."""

    def __init__(self, settings: TrainingSettings, device: torch.device) -> None:
        self.settings = settings
        self.device = device
        self.side = settings.training.patch_size + 2 * settings.training.halo
        self.random = random.Random()

    def batch(
        self,
        windows: dict[int, tuple[TrainingWindow, ...]],
        batch_size: int,
    ) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor]:
        """Return previous/current compressed inputs and clean targets."""

        available = [profile for profile, values in windows.items() if values]

        if not available:
            raise RuntimeError("no training windows are available")

        previous_compressed = []
        current_compressed = []
        previous_target = []
        current_target = []

        for _ in range(batch_size):
            profile = self.random.choice(available)
            window = self.random.choice(windows[profile])
            height, width = window.current_target.shape
            top = self.random.randint(0, height - self.side)
            left = self.random.randint(0, width - self.side)
            rows = slice(top, top + self.side)
            columns = slice(left, left + self.side)
            previous_compressed.append(window.previous_compressed[rows, columns])
            current_compressed.append(window.current_compressed[rows, columns])
            previous_target.append(window.previous_target[rows, columns])
            current_target.append(window.current_target[rows, columns])

        return (
            torch.stack(previous_compressed)
            .unsqueeze(1)
            .to(self.device, non_blocking=True),
            torch.stack(current_compressed)
            .unsqueeze(1)
            .to(self.device, non_blocking=True),
            torch.stack(previous_target)
            .unsqueeze(1)
            .to(self.device, non_blocking=True),
            torch.stack(current_target).unsqueeze(1).to(self.device, non_blocking=True),
        )


class OnlineTrainer:
    """Run live optimizer steps against the bounded replay buffer."""

    def __init__(self, settings: TrainingSettings) -> None:
        self.settings = settings
        self.device = torch.device("cuda", settings.training.gpu_id)
        self.model = LumaResidualNetwork(settings.model).to(self.device)
        self.weights = LumaLossWeights(
            reconstruction=settings.training.charbonnier_weight,
            gradient=settings.training.gradient_weight,
            temporal=settings.training.temporal_weight,
            residual=settings.training.residual_weight,
        )
        self.loss = LumaEnhancementLoss(self.weights, settings.training.halo).to(
            self.device
        )
        self.pipeline = LiveTrainingPipeline(settings)
        self.sampler = GpuPatchSampler(settings, self.device)
        self.preview_window: PreviewWindow | None = None

    def train(self, resume: Path | None = None, start_new: bool = False) -> Path:
        """Continue the existing model by default, or explicitly start a new one."""

        training = self.settings.training

        if resume is not None:
            checkpoint_path = self._resolve_resume_path(resume)
        elif start_new:
            checkpoint_path = None
        else:
            checkpoint_path = self._find_existing_checkpoint(Path(training.output_dir))

        output = (
            checkpoint_path.parent
            if checkpoint_path is not None
            else self._create_output_directory()
        )
        optimizer = torch.optim.AdamW(
            self.model.parameters(),
            lr=training.learning_rate,
            weight_decay=training.weight_decay,
        )
        scaler = torch.amp.GradScaler("cuda")
        step = 0
        best_validation = math.inf

        if checkpoint_path is not None:
            checkpoint = torch.load(
                checkpoint_path, map_location=self.device, weights_only=False
            )
            self._validate_resume_checkpoint(checkpoint)
            self.model.load_state_dict(checkpoint["model"])
            optimizer.load_state_dict(checkpoint["optimizer"])
            scaler.load_state_dict(checkpoint["scaler"])
            step = int(checkpoint["step"])

            if "python_random_state" in checkpoint:
                self.sampler.random.setstate(checkpoint["python_random_state"])

            best_validation = self._saved_best_validation(output)

            if step >= training.steps:
                print(
                    f"checkpoint already reached step {step}; "
                    f"increase training.steps above {step} to continue"
                )
                return checkpoint_path

            print(f"resuming {checkpoint_path} at step {step} toward {training.steps}")

        self._write_json(output / "configuration.json", self.settings.as_dict())
        self.pipeline.start()
        run_start_step = step
        running = torch.zeros(5, device=self.device)
        started = time.perf_counter()
        latest = output / "latest.pt"

        try:
            while step < training.steps:
                self._pump_preview()

                if self.preview_window is not None and self.preview_window.closed:
                    print("preview closed; stopping live training")
                    break

                self.pipeline.check()
                windows = self.pipeline.replay.training_snapshot()

                if (
                    sum(len(values) for values in windows.values())
                    < training.minimum_windows
                ):
                    time.sleep(0.05)
                    self._pump_preview()
                    continue

                optimizer.zero_grad(set_to_none=True)

                for _ in range(training.gradient_accumulation):
                    previous, current, previous_target, current_target = (
                        self.sampler.batch(windows, training.batch_size)
                    )

                    with torch.amp.autocast("cuda", dtype=torch.float16):
                        residuals = self.model(torch.cat((previous, current), dim=0))
                        previous_residual, current_residual = residuals.chunk(2)
                        terms = self.loss(
                            previous,
                            current,
                            previous_target,
                            current_target,
                            previous_residual,
                            current_residual,
                        )

                    scaler.scale(
                        terms.total / training.gradient_accumulation
                    ).backward()
                    running += torch.stack(
                        (
                            terms.total,
                            terms.reconstruction,
                            terms.gradient,
                            terms.temporal,
                            terms.residual,
                        )
                    )
                scaler.unscale_(optimizer)
                torch.nn.utils.clip_grad_norm_(
                    self.model.parameters(), training.gradient_clip
                )
                scaler.step(optimizer)
                scaler.update()
                step += 1
                self._pump_preview()

                if step % 20 == 0:
                    values = (running / (20 * training.gradient_accumulation)).tolist()
                    running.zero_()
                    elapsed = time.perf_counter() - started
                    stats = self.pipeline.stats()
                    print(
                        f"step={step} loss={values[0]:.5f} reconstruction={values[1]:.5f} "
                        f"gradient={values[2]:.5f} temporal={values[3]:.5f} residual={values[4]:.5f} "
                        f"samples/s={(step - run_start_step) * training.batch_size / max(elapsed, 1e-6):.1f} "
                        f"windows={stats['training_windows']} dropped={stats['capture_dropped'] + stats['ingest_dropped']}"
                    )

                validation_due = step % training.validation_every == 0

                if validation_due or step % training.save_every == 0:
                    checkpoint = self._checkpoint(step, optimizer, scaler)
                    self._atomic_torch_save(checkpoint, latest)

                if validation_due:
                    validation = self._validate_batches(training.validation_batches)

                    if validation is not None:
                        print(f"validation step={step} loss={validation['total']:.5f}")

                        if validation["total"] < best_validation:
                            best_validation = validation["total"]
                            self._write_json(
                                output / "validation.json", {"step": step, **validation}
                            )
                            self._atomic_torch_save(checkpoint, output / "best.pt")

        except KeyboardInterrupt:
            print("training interrupted; saving the latest checkpoint")
        finally:
            if step > 0:
                self._atomic_torch_save(
                    self._checkpoint(step, optimizer, scaler), latest
                )

            stats = self.pipeline.stats()
            self.pipeline.stop()

            if self.preview_window is not None:
                self.preview_window.close()

            self._write_json(output / "statistics.json", stats)

        return latest

    def validate(self, checkpoint: Path, batches: int) -> dict[str, float]:
        """Evaluate one checkpoint against live reserved windows."""

        self._load_checkpoint(checkpoint)
        self.pipeline.start()

        try:
            deadline = time.monotonic() + 60.0

            while (
                not self.pipeline.replay.validation_snapshot()
                and time.monotonic() < deadline
            ):
                self.pipeline.check()
                time.sleep(0.05)

            result = self._validate_batches(batches)

            if result is None:
                raise RuntimeError("no validation windows arrived before timeout")

            return result
        finally:
            self.pipeline.stop()

    def _validate_batches(self, batches: int) -> dict[str, float] | None:
        windows = self.pipeline.replay.validation_snapshot()

        if not windows:
            return None

        totals = torch.zeros(5, device=self.device)
        self.model.eval()

        with torch.inference_mode(), torch.amp.autocast("cuda", dtype=torch.float16):
            for _ in range(batches):
                previous, current, previous_target, current_target = self.sampler.batch(
                    windows, self.settings.training.batch_size
                )
                residuals = self.model(torch.cat((previous, current), dim=0))
                previous_residual, current_residual = residuals.chunk(2)
                terms: LumaLossTerms = self.loss(
                    previous,
                    current,
                    previous_target,
                    current_target,
                    previous_residual,
                    current_residual,
                )
                totals += torch.stack(
                    (
                        terms.total,
                        terms.reconstruction,
                        terms.gradient,
                        terms.temporal,
                        terms.residual,
                    )
                )

        self.model.train()
        values = (totals / batches).tolist()
        return dict(
            zip(
                ("total", "reconstruction", "gradient", "temporal", "residual"),
                values,
                strict=True,
            )
        )

    def _checkpoint(
        self,
        step: int,
        optimizer: torch.optim.Optimizer,
        scaler: torch.amp.GradScaler,
    ) -> dict:
        return {
            "step": step,
            "model": self.model.state_dict(),
            "optimizer": optimizer.state_dict(),
            "scaler": scaler.state_dict(),
            "python_random_state": self.sampler.random.getstate(),
            "model_config": asdict(self.settings.model),
            "settings": self.settings.as_dict(),
        }

    def _load_checkpoint(self, path: Path) -> None:
        checkpoint = torch.load(path, map_location=self.device, weights_only=False)
        self.model.load_state_dict(checkpoint["model"])

    def _create_output_directory(self) -> Path:
        root = Path(self.settings.training.output_dir)
        root.mkdir(parents=True, exist_ok=True)
        output = root
        suffix = 1

        if (output / "latest.pt").exists() or (output / "best.pt").exists():
            output = root / time.strftime("new-%Y%m%d-%H%M%S")

        while output.exists() and output != root:
            output = root / f"{output.name}-{suffix}"
            suffix += 1

        output.mkdir(parents=True, exist_ok=True)
        return output

    @staticmethod
    def _find_existing_checkpoint(output_root: Path) -> Path | None:
        """Prefer the canonical model and fall back to the newest legacy run."""

        for name in ("latest.pt", "best.pt"):
            canonical = output_root / name

            if canonical.is_file():
                return canonical.resolve()

        legacy = sorted(
            output_root.glob("run-*/latest.pt"),
            key=lambda path: path.stat().st_mtime,
            reverse=True,
        )
        return legacy[0].resolve() if legacy else None

    @staticmethod
    def _resolve_resume_path(path: Path) -> Path:
        resolved = path / "latest.pt" if path.is_dir() else path

        if not resolved.is_file():
            raise FileNotFoundError(f"resume checkpoint does not exist: {resolved}")

        return resolved.resolve()

    def _validate_resume_checkpoint(self, checkpoint: dict) -> None:
        if ModelConfig(**checkpoint["model_config"]) != self.settings.model:
            raise ValueError(
                "resume checkpoint model settings do not match the current configuration"
            )

        previous = checkpoint["settings"]
        current = self.settings.as_dict()
        immutable = (
            ("capture", "width"),
            ("capture", "height"),
        )

        for section, key in immutable:
            if previous[section][key] != current[section][key]:
                raise ValueError(
                    f"resume checkpoint {section}.{key}={previous[section][key]!r} "
                    f"does not match current value {current[section][key]!r}"
                )

    @staticmethod
    def _saved_best_validation(output: Path) -> float:
        validation_path = output / "validation.json"

        if not validation_path.is_file():
            return math.inf

        try:
            return float(
                json.loads(validation_path.read_text(encoding="utf-8"))["total"]
            )
        except (KeyError, TypeError, ValueError, json.JSONDecodeError):
            return math.inf

    @staticmethod
    def _atomic_torch_save(value: dict, path: Path) -> None:
        temporary = path.with_suffix(path.suffix + ".tmp")
        torch.save(value, temporary)
        temporary.replace(path)

    @staticmethod
    def _write_json(path: Path, value: dict) -> None:
        path.write_text(json.dumps(value, indent=2), encoding="utf-8")

    def _pump_preview(self) -> None:
        if self.preview_window is not None:
            self.preview_window.pump()


def load_model_from_checkpoint(
    path: str | Path, device: str | torch.device = "cpu"
) -> tuple[LumaResidualNetwork, dict]:
    """Restore an exported architecture without requiring the live pipeline."""

    checkpoint = torch.load(path, map_location=device, weights_only=False)
    model = LumaResidualNetwork(ModelConfig(**checkpoint["model_config"]))
    model.load_state_dict(checkpoint["model"])
    model.to(device).eval()
    return model, checkpoint
