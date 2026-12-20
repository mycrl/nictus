"""PyNvVideoCodec NVENC/NVDEC sessions on the PyTorch CUDA primary context."""

from __future__ import annotations

import ctypes

import torch

from nictus_training.config import EncoderConfig

FIXED_NVENC_OPTIONS = {
    "h264": {
        "preset": "P2",
        "profile": "MAIN",
    },
    "hevc": {
        "preset": "P3",
        "profile": "MAIN",
    },
    "av1": {
        "preset": "P3",
    },
}
_NVIDIA_CODECS = {
    "h264": "H264",
    "hevc": "HEVC",
    "av1": "AV1",
}


class CudaContext:
    """Resolve the primary context and current stream used by PyTorch."""

    def __init__(self, device: int) -> None:
        if not torch.cuda.is_available():
            raise RuntimeError(
                "CUDA is unavailable; the Nictus NVIDIA training path requires a CUDA device"
            )

        self.device = torch.device("cuda", device)
        torch.cuda.set_device(self.device)
        torch.cuda.init()
        torch.empty(1, device=self.device)
        torch.cuda.synchronize(self.device)

        context = ctypes.c_void_p()
        driver = ctypes.WinDLL("nvcuda.dll")
        result = driver.cuCtxGetCurrent(ctypes.byref(context))

        if result != 0 or not context.value:
            raise RuntimeError(f"cuCtxGetCurrent failed with CUresult {result}")

        self.pointer = int(context.value)


class _CudaPlane:
    """One CUDA-array-interface plane."""

    def __init__(self, interface: dict) -> None:
        self.__cuda_array_interface__ = interface


class Nv12CudaFrame:
    """Expose the two NV12 plane descriptors expected by GPU-mode ENCODE."""

    def __init__(self, tensor: torch.Tensor, width: int, height: int) -> None:
        self._tensor = tensor
        pointer = tensor.data_ptr()
        self._planes = [
            _CudaPlane(
                {
                    "shape": (height, width, 1),
                    "strides": (width, 1, 1),
                    "data": (pointer, False),
                    "typestr": "|u1",
                    "version": 3,
                }
            ),
            _CudaPlane(
                {
                    "shape": (height // 2, width // 2, 2),
                    "strides": (width, 2, 1),
                    "data": (pointer + width * height, False),
                    "typestr": "|u1",
                    "version": 3,
                }
            ),
        ]

    def cuda(self) -> list[_CudaPlane]:
        """Return CUDA plane views while ``_tensor`` keeps storage alive."""

        return self._planes


class NvidiaCodecProfile:
    """One persistent NVENC session followed by its NVDEC reconstruction."""

    def __init__(
        self, config: EncoderConfig, bitrate: int, width: int, height: int, fps: int
    ) -> None:
        if bitrate not in config.bitrates_bps:
            raise ValueError(
                "bitrate is not present in the frozen encoder configuration"
            )

        try:
            import PyNvVideoCodec as nv
        except ImportError as error:
            raise RuntimeError(
                "PyNvVideoCodec is unavailable in the Nictus Conda environment"
            ) from error

        self._nv = nv
        self.config = config
        self.bitrate = bitrate
        self.width = width
        self.height = height
        self.fps = fps
        self.context = CudaContext(config.gpu_id)
        self.stream = torch.cuda.Stream(device=self.context.device)
        self._frame_index = 0
        profile = FIXED_NVENC_OPTIONS[config.codec]

        parameters = {
            "codec": config.codec,
            "preset": profile["preset"],
            "tuning_info": "ultra_low_latency",
            "gop": fps * 2,
            "bf": 0,
            "frame_rate": fps,
            "bitrate": str(bitrate),
            "maxbitrate": str(bitrate),
            "vbvbufsize": str(bitrate // 8),
            "rc": "cbr",
            "multipass": "qres",
            "aq": 4,
            "temporalaq": 0,
            "lookahead": 0,
            "low_latency": 1,
            "extra_output_delay": 0,
            "cudacontext": self.context.pointer,
            "cudastream": int(self.stream.cuda_stream),
        }

        if "profile" in profile:
            parameters["profile"] = profile["profile"]

        with torch.cuda.stream(self.stream):
            self.encoder = nv.CreateEncoder(width, height, "NV12", False, **parameters)
            self.decoder = nv.CreateDecoder(
                gpuid=config.gpu_id,
                codec=getattr(nv.cudaVideoCodec, _NVIDIA_CODECS[config.codec]),
                cudacontext=self.context.pointer,
                cudastream=int(self.stream.cuda_stream),
                usedevicememory=True,
                maxwidth=width,
                maxheight=height,
                outputColorType=nv.OutputColorType.RGB,
                latency=nv.DisplayDecodeLatencyType.LOW,
            )

    def encode(self, nv12: torch.Tensor) -> list[bytes]:
        """Encode on this profile's CUDA stream and return ordered packet bytes."""

        with torch.cuda.stream(self.stream):
            picture = self._nv.NV_ENC_PIC_PARAMS()
            picture.inputWidth = self.width
            picture.inputHeight = self.height
            picture.inputPitch = self.width
            picture.inputTimeStamp = self._frame_index
            picture.inputDuration = 1
            picture.frameIdx = self._frame_index

            if self._frame_index == 0:
                picture.encodePicFlags = int(self._nv.FORCEIDR)

            self._frame_index += 1
            packets = self.encoder.Encode(
                Nv12CudaFrame(nv12, self.width, self.height), picture
            )

        return [bytes(packet["data"]) for packet in packets]

    def decode(self, packet: bytes) -> list[torch.Tensor]:
        """Decode on NVDEC and return ordered RGB CUDA tensors."""

        packet_data = self._nv.PacketData()
        bitstream = ctypes.create_string_buffer(packet, len(packet))
        packet_data.bsl = len(packet)
        packet_data.bsl_data = ctypes.addressof(bitstream)

        with torch.cuda.stream(self.stream):
            frames = self.decoder.Decode(packet_data)
            decoded: list[torch.Tensor] = []

            for frame in frames:
                rgb = torch.from_dlpack(frame).clone()

                if not isinstance(rgb, torch.Tensor) or not rgb.is_cuda:
                    raise RuntimeError("NVDEC did not return a CUDA PyTorch tensor")

                decoded.append(rgb)

            self.stream.synchronize()

        return decoded
