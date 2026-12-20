"""Command line interface for live training, validation, diagnostics, and export."""

from __future__ import annotations

import argparse
import json
from dataclasses import replace
from pathlib import Path

from nictus_training.config import TrainingSettings
from nictus_training.diagnostics import environment_report
from nictus_training.export import export_checkpoint
from nictus_training.trainer import OnlineTrainer


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="nictus-training", description=__doc__)
    subcommands = parser.add_subparsers(dest="command", required=True)

    doctor = subcommands.add_parser(
        "doctor", help="inspect the Conda, CUDA, WGC, and codec environment"
    )
    doctor.add_argument("--config", type=Path, required=True)
    doctor.add_argument("--probe-codecs", action="store_true")

    train = subcommands.add_parser(
        "train", help="start live capture and online training"
    )
    train.add_argument("--config", type=Path, required=True)
    resume = train.add_mutually_exclusive_group()
    resume.add_argument(
        "--resume",
        type=Path,
        help="continue a .pt checkpoint or a run directory containing latest.pt",
    )
    resume.add_argument(
        "--new",
        action="store_true",
        help="ignore existing models and start a separately initialized run",
    )
    preview = train.add_mutually_exclusive_group()
    preview.add_argument(
        "--preview",
        dest="preview",
        action="store_const",
        const=True,
        default=None,
        help="show the live WGC and decoded preview window",
    )
    preview.add_argument(
        "--no-preview",
        dest="preview",
        action="store_const",
        const=False,
        help="disable the preview window for this run",
    )

    validate = subcommands.add_parser(
        "validate", help="evaluate a checkpoint against live retained windows"
    )
    validate.add_argument("--config", type=Path, required=True)
    validate.add_argument("--checkpoint", type=Path, required=True)
    validate.add_argument("--batches", type=int, default=16)

    export = subcommands.add_parser(
        "export", help="export a checkpoint to FP16 ONNX without truncation"
    )
    export.add_argument("--checkpoint", type=Path, required=True)
    export.add_argument("--output", type=Path)
    return parser


def main(arguments: list[str] | None = None) -> None:
    """Dispatch one command and propagate validation failures as process errors."""

    args = _parser().parse_args(arguments)

    if args.command == "doctor":
        print(
            json.dumps(
                environment_report(
                    TrainingSettings.load(args.config), args.probe_codecs
                ),
                indent=2,
            )
        )
    elif args.command == "train":
        settings = TrainingSettings.load(args.config)

        if args.preview is not None:
            settings = replace(
                settings,
                preview=replace(settings.preview, enabled=args.preview),
            )

        trainer = OnlineTrainer(settings)

        if settings.preview.enabled:
            from nictus_training.preview_window import PreviewWindow

            trainer.preview_window = PreviewWindow(trainer.pipeline.preview, settings)

        try:
            checkpoint = trainer.train(args.resume, start_new=args.new)
        finally:
            if trainer.preview_window is not None:
                trainer.preview_window.close()

        print(f"latest checkpoint: {checkpoint}")
    elif args.command == "validate":
        if args.batches <= 0:
            raise ValueError("--batches must be positive")

        result = OnlineTrainer(TrainingSettings.load(args.config)).validate(
            args.checkpoint, args.batches
        )
        print(json.dumps(result, indent=2))
    elif args.command == "export":
        print(export_checkpoint(args.checkpoint, args.output))


if __name__ == "__main__":
    main()
