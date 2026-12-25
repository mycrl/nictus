#pragma once

#include "CoreMinimal.h"

/**
 * Bidirectional byte-mode Named Pipe client with length-prefixed framing.
 *
 * One thread may read while another writes. Stop wakes both directions and
 * cancels pending overlapped operations without closing the pipe handle until
 * the owning bridge has joined its workers.
 */
class FNamedPipeClient final
{
  public:
    FNamedPipeClient();
    ~FNamedPipeClient();

    FNamedPipeClient(const FNamedPipeClient &) = delete;
    FNamedPipeClient &operator=(const FNamedPipeClient &) = delete;

    bool Connect(const FString &PipeName, uint32 TimeoutMs, FString &OutError);

    /**
     * Reads one 4-byte little-endian length followed by its UTF-8 JSON payload.
     * Pass 0xffffffff to wait without a timeout.
     */
    bool ReadFrame(uint32 TimeoutMs, TArray<uint8> &OutPayload, FString &OutError);

    /** Writes one framed JSON payload. */
    bool WriteFrame(TArrayView<const uint8> Payload, uint32 TimeoutMs, FString &OutError);

    /** Cancels blocked I/O and causes Connect, ReadFrame, and WriteFrame to return. */
    void RequestStop();

    /** Returns whether RequestStop has been called. */
    bool WasStopped() const;

  private:
    struct FImpl;

    TUniquePtr<FImpl> Impl;
};
