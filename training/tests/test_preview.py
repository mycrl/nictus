import numpy as np
import torch
from nictus_training.preview import PreviewMailbox


def test_preview_keeps_only_latest_frames_and_copies_decoded_rgb() -> None:
    mailbox = PreviewMailbox(profile_count=1, fps=4)
    mailbox.publish_raw(torch.zeros((4, 6, 4), dtype=torch.uint8))
    mailbox.publish_decoded(0, torch.zeros((1, 3, 4, 6)))
    assert mailbox.snapshot().raw_bgra is None
    assert mailbox.snapshot().decoded_rgb[0] is None

    mailbox.enable()
    raw = torch.ones((4, 6, 4), dtype=torch.uint8)
    mailbox.publish_raw(raw)
    plane = torch.tensor([[0.0, 1.0], [0.5, 0.25]])
    mailbox.publish_decoded(0, torch.stack((plane, plane, plane)).unsqueeze(0))
    snapshot = mailbox.snapshot()
    assert snapshot.raw_bgra is raw
    decoded = snapshot.decoded_rgb[0]
    assert decoded is not None
    assert decoded.shape == (2, 2, 3)
    assert decoded.dtype == np.uint8
