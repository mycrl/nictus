#include "BridgeTransport.h"

#include <atomic>
#include <memory>

// clang-format off
#include "Windows/AllowWindowsPlatformTypes.h"
#include <windows.h>
#include "Windows/HideWindowsPlatformTypes.h"
// clang-format on

namespace
{

constexpr uint32 InfiniteTimeoutMs = 0xffffffffu;
constexpr uint32 MaxFrameBytes = 1024u * 1024u;
constexpr uint32 ConnectRetryMs = 25u;

FString DescribeWin32Error(const TCHAR *Operation, DWORD Error)
{
    return FString::Printf(TEXT("%s failed: Windows error %lu"), Operation, Error);
}

uint32 RemainingWaitMs(uint32 TimeoutMs, uint64 Deadline)
{
    if (TimeoutMs == InfiniteTimeoutMs)
    {
        return InfiniteTimeoutMs;
    }

    const uint64 Now = GetTickCount64();
    if (Now >= Deadline)
    {
        return 0u;
    }

    return static_cast<uint32>(FMath::Min<uint64>(Deadline - Now, 0xfffffffeull));
}

} // namespace

struct FNamedPipeClient::FImpl final
{
    std::atomic<HANDLE> Handle{INVALID_HANDLE_VALUE};
    std::atomic_bool bStopped{false};
    HANDLE StopEvent = nullptr;
    HANDLE ReadEvent = nullptr;
    HANDLE WriteEvent = nullptr;

    FImpl()
    {
        StopEvent = CreateEventW(nullptr, true, false, nullptr);
        ReadEvent = CreateEventW(nullptr, true, false, nullptr);
        WriteEvent = CreateEventW(nullptr, true, false, nullptr);
    }

    ~FImpl()
    {
        RequestStop();

        const HANDLE OpenHandle = Handle.exchange(INVALID_HANDLE_VALUE);
        if (OpenHandle != INVALID_HANDLE_VALUE && OpenHandle != nullptr)
        {
            CloseHandle(OpenHandle);
        }

        if (StopEvent != nullptr)
        {
            CloseHandle(StopEvent);
        }

        if (ReadEvent != nullptr)
        {
            CloseHandle(ReadEvent);
        }

        if (WriteEvent != nullptr)
        {
            CloseHandle(WriteEvent);
        }
    }

    bool AreEventsReady(FString &OutError) const
    {
        if (StopEvent == nullptr || ReadEvent == nullptr || WriteEvent == nullptr)
        {
            OutError = TEXT("Failed to allocate Named Pipe synchronization events.");

            return false;
        }

        return true;
    }

    bool IsConnected(FString &OutError) const
    {
        if (!AreEventsReady(OutError))
        {
            return false;
        }

        if (Handle.load() == INVALID_HANDLE_VALUE)
        {
            OutError = TEXT("Named Pipe is not connected.");

            return false;
        }

        return true;
    }

    void RequestStop()
    {
        bStopped.store(true);
        if (StopEvent != nullptr)
        {
            SetEvent(StopEvent);
        }

        const HANDLE OpenHandle = Handle.load();
        if (OpenHandle != INVALID_HANDLE_VALUE && OpenHandle != nullptr)
        {
            CancelIoEx(OpenHandle, nullptr);
        }
    }

    bool WaitForOperation(HANDLE OperationEvent, uint32 TimeoutMs, uint64 Deadline, FString &OutError) const
    {
        const uint32 WaitMs = RemainingWaitMs(TimeoutMs, Deadline);
        if (WaitMs == 0u)
        {
            OutError = TEXT("Named Pipe operation timed out.");

            return false;
        }

        const HANDLE Events[2] = {OperationEvent, StopEvent};
        const DWORD WaitResult =
            WaitForMultipleObjects(2, Events, false, WaitMs == InfiniteTimeoutMs ? INFINITE : WaitMs);
        if (WaitResult == WAIT_OBJECT_0)
        {
            return true;
        }

        if (WaitResult == WAIT_OBJECT_0 + 1)
        {
            OutError = TEXT("Named Pipe operation stopped.");

            return false;
        }

        if (WaitResult == WAIT_TIMEOUT)
        {
            OutError = TEXT("Named Pipe operation timed out.");

            return false;
        }

        OutError = DescribeWin32Error(TEXT("Waiting for Named Pipe I/O"), GetLastError());

        return false;
    }

    bool ReadExact(uint8 *Destination, uint32 Size, uint32 TimeoutMs, FString &OutError)
    {
        const HANDLE OpenHandle = Handle.load();
        if (OpenHandle == INVALID_HANDLE_VALUE)
        {
            OutError = TEXT("Named Pipe is not connected.");

            return false;
        }

        const uint64 Deadline = TimeoutMs == InfiniteTimeoutMs ? 0u : GetTickCount64() + TimeoutMs;
        uint32 Total = 0;
        while (Total < Size)
        {
            ResetEvent(ReadEvent);
            OVERLAPPED Overlapped = {};
            Overlapped.hEvent = ReadEvent;

            DWORD BytesRead = 0;
            const BOOL Started = ReadFile(OpenHandle, Destination + Total, Size - Total, &BytesRead, &Overlapped);
            if (!Started)
            {
                const DWORD Error = GetLastError();
                if (Error != ERROR_IO_PENDING)
                {
                    OutError = DescribeWin32Error(TEXT("Reading from Named Pipe"), Error);

                    return false;
                }

                if (!WaitForOperation(ReadEvent, TimeoutMs, Deadline, OutError))
                {
                    CancelIoEx(OpenHandle, &Overlapped);
                    DWORD Ignored = 0;
                    GetOverlappedResult(OpenHandle, &Overlapped, &Ignored, true);

                    return false;
                }

                if (!GetOverlappedResult(OpenHandle, &Overlapped, &BytesRead, true))
                {
                    OutError = DescribeWin32Error(TEXT("Completing Named Pipe read"), GetLastError());

                    return false;
                }
            }

            if (BytesRead == 0)
            {
                OutError = TEXT("The Agent closed the Named Pipe.");

                return false;
            }

            Total += BytesRead;
        }

        return true;
    }

    bool WriteExact(const uint8 *Source, uint32 Size, uint32 TimeoutMs, FString &OutError)
    {
        const HANDLE OpenHandle = Handle.load();
        if (OpenHandle == INVALID_HANDLE_VALUE)
        {
            OutError = TEXT("Named Pipe is not connected.");

            return false;
        }

        const uint64 Deadline = TimeoutMs == InfiniteTimeoutMs ? 0u : GetTickCount64() + TimeoutMs;
        uint32 Total = 0;
        while (Total < Size)
        {
            ResetEvent(WriteEvent);
            OVERLAPPED Overlapped = {};
            Overlapped.hEvent = WriteEvent;

            DWORD BytesWritten = 0;
            const BOOL Started = WriteFile(OpenHandle, Source + Total, Size - Total, &BytesWritten, &Overlapped);
            if (!Started)
            {
                const DWORD Error = GetLastError();
                if (Error != ERROR_IO_PENDING)
                {
                    OutError = DescribeWin32Error(TEXT("Writing to Named Pipe"), Error);

                    return false;
                }

                if (!WaitForOperation(WriteEvent, TimeoutMs, Deadline, OutError))
                {
                    CancelIoEx(OpenHandle, &Overlapped);
                    DWORD Ignored = 0;
                    GetOverlappedResult(OpenHandle, &Overlapped, &Ignored, true);

                    return false;
                }

                if (!GetOverlappedResult(OpenHandle, &Overlapped, &BytesWritten, true))
                {
                    OutError = DescribeWin32Error(TEXT("Completing Named Pipe write"), GetLastError());

                    return false;
                }
            }

            if (BytesWritten == 0)
            {
                OutError = TEXT("The Agent closed the Named Pipe.");

                return false;
            }

            Total += BytesWritten;
        }

        return true;
    }
};

FNamedPipeClient::FNamedPipeClient() : Impl(MakeUnique<FImpl>())
{
}

FNamedPipeClient::~FNamedPipeClient() = default;

bool FNamedPipeClient::Connect(const FString &PipeName, uint32 TimeoutMs, FString &OutError)
{
    if (TimeoutMs == 0u || TimeoutMs == InfiniteTimeoutMs)
    {
        OutError = TEXT("A finite Named Pipe connection timeout is required.");

        return false;
    }

    if (!Impl->AreEventsReady(OutError))
    {
        return false;
    }

    FString FullPipeName = PipeName;
    FullPipeName.TrimStartAndEndInline();
    if (!FullPipeName.StartsWith(TEXT("\\\\.\\pipe\\"), ESearchCase::IgnoreCase))
    {
        FullPipeName = TEXT("\\\\.\\pipe\\") + FullPipeName;
    }

    const uint64 Deadline = GetTickCount64() + TimeoutMs;
    while (!Impl->bStopped.load())
    {
        const HANDLE Created = CreateFileW(
            *FullPipeName, GENERIC_READ | GENERIC_WRITE, 0, nullptr, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, nullptr);
        if (Created != INVALID_HANDLE_VALUE)
        {
            DWORD Mode = PIPE_READMODE_BYTE;
            if (!SetNamedPipeHandleState(Created, &Mode, nullptr, nullptr))
            {
                const DWORD Error = GetLastError();
                CloseHandle(Created);
                OutError = DescribeWin32Error(TEXT("Configuring Named Pipe"), Error);

                return false;
            }

            Impl->Handle.store(Created);

            return true;
        }

        const DWORD Error = GetLastError();
        if (Error != ERROR_FILE_NOT_FOUND && Error != ERROR_PIPE_BUSY)
        {
            OutError = DescribeWin32Error(TEXT("Connecting to Named Pipe"), Error);

            return false;
        }

        const uint64 Now = GetTickCount64();
        if (Now >= Deadline)
        {
            OutError = FString::Printf(TEXT("Timed out waiting for Named Pipe %s."), *FullPipeName);

            return false;
        }

        const uint32 WaitMs = static_cast<uint32>(FMath::Min<uint64>(Deadline - Now, ConnectRetryMs));
        if (WaitForSingleObject(Impl->StopEvent, WaitMs) == WAIT_OBJECT_0)
        {
            OutError = TEXT("Named Pipe connection stopped.");

            return false;
        }
    }

    OutError = TEXT("Named Pipe connection stopped.");

    return false;
}

bool FNamedPipeClient::ReadFrame(uint32 TimeoutMs, TArray<uint8> &OutPayload, FString &OutError)
{
    if (!Impl->IsConnected(OutError))
    {
        return false;
    }

    uint8 Header[4] = {};
    if (!Impl->ReadExact(Header, sizeof(Header), TimeoutMs, OutError))
    {
        return false;
    }

    const uint32 Size = static_cast<uint32>(Header[0]) | (static_cast<uint32>(Header[1]) << 8) |
                        (static_cast<uint32>(Header[2]) << 16) | (static_cast<uint32>(Header[3]) << 24);
    if (Size == 0 || Size > MaxFrameBytes)
    {
        OutError = FString::Printf(TEXT("Invalid Named Pipe frame size: %u bytes."), Size);

        return false;
    }

    OutPayload.SetNumUninitialized(static_cast<int32>(Size));

    return Impl->ReadExact(OutPayload.GetData(), Size, TimeoutMs, OutError);
}

bool FNamedPipeClient::WriteFrame(TArrayView<const uint8> Payload, uint32 TimeoutMs, FString &OutError)
{
    if (!Impl->IsConnected(OutError))
    {
        return false;
    }

    if (Payload.Num() == 0 || Payload.Num() > static_cast<int32>(MaxFrameBytes))
    {
        OutError = FString::Printf(TEXT("Invalid Named Pipe frame size: %d bytes."), Payload.Num());

        return false;
    }

    const uint32 Size = static_cast<uint32>(Payload.Num());
    const uint8 Header[4] = {
        static_cast<uint8>(Size & 0xffu),
        static_cast<uint8>((Size >> 8) & 0xffu),
        static_cast<uint8>((Size >> 16) & 0xffu),
        static_cast<uint8>((Size >> 24) & 0xffu),
    };

    if (!Impl->WriteExact(Header, sizeof(Header), TimeoutMs, OutError))
    {
        return false;
    }

    return Impl->WriteExact(Payload.GetData(), Size, TimeoutMs, OutError);
}

void FNamedPipeClient::RequestStop()
{
    Impl->RequestStop();
}

bool FNamedPipeClient::WasStopped() const
{
    return Impl->bStopped.load();
}
