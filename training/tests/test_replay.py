import torch
from nictus_training.replay import GpuReplayBuffer, PairedFrame


def _pair(frame_id: int) -> PairedFrame:
    return PairedFrame(
        profile_index=0,
        frame_id=frame_id,
        timestamp=frame_id * 16_667,
        target=torch.full((8, 8), float(frame_id)),
        compressed=torch.full((8, 8), float(frame_id) - 0.25, dtype=torch.float16),
    )


def test_buffer_pairs_only_consecutive_frames_and_separates_validation() -> None:
    replay = GpuReplayBuffer(profile_count=1, window_capacity=8, validation_capacity=2)
    replay.publish(_pair(0))
    replay.publish(_pair(1))
    replay.publish(_pair(3))
    assert sum(len(value) for value in replay.training_snapshot().values()) == 1
    assert replay.stats()["non_consecutive_pairs"] == 1

    for frame_id in range(4, 37):
        replay.publish(_pair(frame_id))

    assert replay.validation_snapshot()[0]
    assert replay.training_snapshot()[0]
