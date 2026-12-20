"""Export a trained residual network to the core-compatible FP16 ONNX contract."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

import numpy as np
import onnx
import onnxruntime as ort
import torch
from onnxconverter_common import float16

from nictus_training.codec import FIXED_NVENC_OPTIONS
from nictus_training.trainer import load_model_from_checkpoint


def export_checkpoint(
    checkpoint_path: str | Path, output: str | Path | None = None
) -> Path:
    """Write FP32/FP16 ONNX models, compare their outputs, and write a manifest."""

    checkpoint_path = Path(checkpoint_path)
    model, checkpoint = load_model_from_checkpoint(checkpoint_path)
    settings = checkpoint["settings"]
    width, height = (
        int(settings["capture"]["width"]),
        int(settings["capture"]["height"]),
    )
    output_directory = (
        Path(output) if output is not None else checkpoint_path.parent / "export"
    )
    output_directory.mkdir(parents=True, exist_ok=True)
    fp32_path = output_directory / "model-fp32.onnx"
    fp16_path = output_directory / "model.onnx"
    sample = torch.linspace(0.0, 1.0, height * width, dtype=torch.float32).reshape(
        1, 1, height, width
    )

    torch.onnx.export(
        model,
        (sample,),
        fp32_path,
        input_names=["luminance"],
        output_names=["residual"],
        opset_version=18,
        do_constant_folding=True,
        dynamo=False,
    )
    onnx.checker.check_model(onnx.load(fp32_path))
    converted = float16.convert_float_to_float16(
        onnx.load(fp32_path), keep_io_types=False
    )
    onnx.checker.check_model(converted)
    onnx.save(converted, fp16_path)

    with torch.inference_mode():
        reference = model(sample).numpy()

    session = ort.InferenceSession(str(fp16_path), providers=["CPUExecutionProvider"])
    runtime = session.run(None, {session.get_inputs()[0].name: sample.half().numpy()})[
        0
    ]
    maximum_error = float(
        np.max(np.abs(reference.astype(np.float32) - runtime.astype(np.float32)))
    )

    if maximum_error > 0.02:
        raise RuntimeError(
            f"FP16 ONNX residual differs from PyTorch by {maximum_error:.6f}"
        )

    manifest = {
        "format": "nictus.luminance-residual.v1",
        "model": fp16_path.name,
        "sha256": hashlib.sha256(fp16_path.read_bytes()).hexdigest(),
        "input": {
            "name": "luminance",
            "shape": [1, 1, height, width],
            "layout": "NCHW",
            "dtype": "float16",
            "range": [0.0, 1.0],
            "formula": "0.2126*R + 0.7152*G + 0.0722*B",
        },
        "output": {
            "name": "residual",
            "shape": [1, 1, height, width],
            "layout": "NCHW",
            "dtype": "float16",
            "semantics": "clamp(luminance + residual, 0, 1)",
            "limit": settings["model"]["residual_limit"],
        },
        "training": {
            "step": checkpoint.get("step"),
            "codec": settings["encoder"]["codec"],
            "bitrates_bps": settings["encoder"]["bitrates_bps"],
            "nvenc_profile": FIXED_NVENC_OPTIONS[settings["encoder"]["codec"]],
            "fp16_maximum_error": maximum_error,
        },
        "model_config": checkpoint["model_config"],
    }
    (output_directory / "manifest.json").write_text(
        json.dumps(manifest, indent=2), encoding="utf-8"
    )
    return output_directory
