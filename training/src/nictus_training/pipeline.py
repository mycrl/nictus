"""Threaded live WGC -> NVENC -> NVDEC -> CUDA replay pipeline."""

from __future__ import annotations

import queue
import threading
import time
from collections import deque
from dataclasses import dataclass

import torch

from nictus_training.capture import WgcCapture
from nictus_training.codec import CudaContext, NvidiaCodecProfile
from nictus_training.config import TrainingSettings
from nictus_training.luma import CapturePreprocessor, DecodedLuma
from nictus_training.preview import PreviewMailbox
from nictus_training.replay import GpuReplayBuffer, PairedFrame


@dataclass(frozen=True)
class RawGpuFrame:
    """One captured frame converted once and shared by every bitrate stream."""

    frame_id: int
    timestamp_us: int
    nv12: torch.Tensor
    target_luma: torch.Tensor
    ready: torch.cuda.Event


class LiveTrainingPipeline:
    """Own capture, codec workers, and a non-blocking CUDA replay buffer."""

    _STOP = object()

    def __init__(self, settings: TrainingSettings) -> None:
        self.settings = settings
        self.replay = GpuReplayBuffer(
            profile_count=len(settings.encoder.bitrates_bps),
            window_capacity=settings.training.replay_windows,
        )
        self.preview = PreviewMailbox(
            profile_count=len(settings.encoder.bitrates_bps),
            fps=settings.preview.fps,
        )
        self._capture = WgcCapture(settings.capture)
        self._queues = [
            queue.Queue(maxsize=settings.capture.queue_capacity)
            for _ in settings.encoder.bitrates_bps
        ]
        self._workers: list[threading.Thread] = []
        self._ingest: threading.Thread | None = None
        self._stop = threading.Event()
        self._error: BaseException | None = None
        self._error_lock = threading.Lock()
        self._ingest_drops = 0
        self._pairing_errors = 0
        self._published_pairs = [0] * len(settings.encoder.bitrates_bps)

    def start(self) -> None:
        """Initialize every NVENC/NVDEC session before starting WGC."""

        try:
            ready = [threading.Event() for _ in self._queues]

            for index, bitrate in enumerate(self.settings.encoder.bitrates_bps):
                worker = threading.Thread(
                    target=self._run_profile,
                    args=(index, bitrate, ready[index]),
                    name=f"nvenc-profile-{bitrate}",
                    daemon=True,
                )
                self._workers.append(worker)
                worker.start()

            deadline = time.monotonic() + 30.0

            for event in ready:
                if not event.wait(max(0.0, deadline - time.monotonic())):
                    raise RuntimeError(
                        "timed out while initializing NVENC/NVDEC sessions"
                    )

            self._raise_if_failed()
            self._ingest = threading.Thread(
                target=self._run_ingest, name="cuda-ingest", daemon=True
            )
            self._ingest.start()
            self._capture.start()
        except BaseException:
            self.stop()
            raise

    def stop(self) -> None:
        """Stop workers without waiting on a training consumer."""

        self._capture.stop()
        self._stop.set()

        for messages in self._queues:
            try:
                messages.put_nowait(self._STOP)
            except queue.Full:
                try:
                    messages.get_nowait()
                    messages.put_nowait(self._STOP)
                except (queue.Empty, queue.Full):
                    pass

        if self._ingest is not None and self._ingest is not threading.current_thread():
            self._ingest.join(timeout=2.0)

        for worker in self._workers:
            if worker is not threading.current_thread():
                worker.join(timeout=5.0)

    def check(self) -> None:
        """Raise a producer error without consuming replay data."""

        self._raise_if_failed()
        self._capture.raise_if_failed()

    def stats(self) -> dict[str, int]:
        """Combine capture, replay, and codec counters."""

        return {
            **self._capture.stats(),
            **self.replay.stats(),
            "ingest_dropped": self._ingest_drops,
            "pairing_errors": self._pairing_errors,
            "paired_frames": sum(self._published_pairs),
        }

    def _run_ingest(self) -> None:
        try:
            context = CudaContext(self.settings.encoder.gpu_id)
            stream = torch.cuda.Stream(device=context.device)
            preprocessor = CapturePreprocessor()

            while not self._stop.is_set():
                try:
                    captured = self._capture.frames.get(timeout=0.1)
                except queue.Empty:
                    self._capture.raise_if_failed()
                    continue

                self.preview.publish_raw(captured.pixels)

                if any(messages.full() for messages in self._queues):
                    self._ingest_drops += 1
                    continue

                bgra = captured.pixels.to(context.device)

                with torch.cuda.stream(stream):
                    nv12, target_luma = preprocessor.prepare(bgra)
                    ready = torch.cuda.Event()
                    ready.record(stream)

                raw = RawGpuFrame(
                    frame_id=captured.frame_id,
                    timestamp_us=captured.timestamp_us,
                    nv12=nv12,
                    target_luma=target_luma,
                    ready=ready,
                )

                for messages in self._queues:
                    messages.put_nowait(raw)

        except BaseException as error:  # noqa: BLE001
            self._set_error(error)

    def _run_profile(self, index: int, bitrate: int, ready: threading.Event) -> None:
        session: NvidiaCodecProfile | None = None

        try:
            session = NvidiaCodecProfile(
                config=self.settings.encoder,
                bitrate=bitrate,
                width=self.settings.capture.width,
                height=self.settings.capture.height,
                fps=self.settings.capture.fps,
            )
            ready.set()
            pending: deque[RawGpuFrame] = deque()
            luma = DecodedLuma()
            next_preview = 0.0

            while not self._stop.is_set():
                raw = self._queues[index].get()

                if raw is self._STOP:
                    break

                session.stream.wait_event(raw.ready)
                pending.append(raw)
                packets = session.encode(raw.nv12)

                for packet in packets:
                    decoded = session.decode(packet)

                    for rgb in decoded:
                        if not pending:
                            self._pairing_errors += 1
                            continue

                        original = pending.popleft()

                        if self.preview.enabled and time.monotonic() >= next_preview:
                            self.preview.publish_decoded(index, rgb)
                            next_preview = time.monotonic() + self.preview.interval

                        self.replay.publish(
                            PairedFrame(
                                profile_index=index,
                                frame_id=original.frame_id,
                                timestamp=original.timestamp_us,
                                target=original.target_luma,
                                compressed=luma.from_rgb(rgb),
                            )
                        )
                        self._published_pairs[index] += 1

        except BaseException as error:  # noqa: BLE001
            ready.set()
            self._set_error(error)

    def _set_error(self, error: BaseException) -> None:
        with self._error_lock:
            if self._error is None:
                self._error = error

        self._stop.set()

    def _raise_if_failed(self) -> None:
        with self._error_lock:
            error = self._error

        if error is not None:
            raise RuntimeError("live NVIDIA training pipeline failed") from error
