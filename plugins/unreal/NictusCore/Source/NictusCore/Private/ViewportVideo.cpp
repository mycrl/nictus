#include "NictusCore/ViewportVideo.h"

#include "Engine/Engine.h"
#include "Engine/GameViewportClient.h"
#include "Framework/Application/SlateApplication.h"
#include "ID3D12DynamicRHI.h"
#include "NictusCoreModule.h"
#include "RHICommandList.h"
#include "Rendering/SlateRenderer.h"
#include "RenderingThread.h"
#include "Slate/SlateViewportProvider.h"
#include "UnrealClient.h"
#include "Widgets/SWindow.h"

namespace
{
constexpr uint32 SlotCount = 4;
} // namespace

FNictusCoreViewportVideo::~FNictusCoreViewportVideo()
{
    Shutdown();
}

bool FNictusCoreViewportVideo::Initialize(FNictusCoreRawSession &InSession,
                                          uint32 InWidth,
                                          uint32 InHeight,
                                          uint32 InFps,
                                          FString &OutError)
{
    Shutdown();

    if (!IsRHID3D12())
    {
        OutError = TEXT("Nictus Unreal viewport capture requires the D3D12 RHI.");

        return false;
    }

    if (InWidth == 0 || InHeight == 0 || InFps == 0)
    {
        OutError = TEXT("The video session requires non-zero width, height, and frame rate.");

        return false;
    }

    if (GEngine == nullptr || GEngine->GameViewport == nullptr || GEngine->GameViewport->Viewport == nullptr ||
        !FSlateApplication::IsInitialized() || FSlateApplication::Get().GetRenderer() == nullptr)
    {
        OutError = TEXT("The Unreal game viewport is unavailable.");

        return false;
    }

    const TSharedPtr<SWindow> Window = GEngine->GameViewport->GetWindow();
    if (!Window.IsValid())
    {
        OutError = TEXT("The Unreal game viewport window is unavailable.");

        return false;
    }

    const FIntPoint CurrentExtent = GEngine->GameViewport->Viewport->GetSizeXY();
    if (CurrentExtent.X != static_cast<int32>(InWidth) || CurrentExtent.Y != static_cast<int32>(InHeight))
    {
        const FString Command = FString::Printf(TEXT("r.SetRes %ux%u"), InWidth, InHeight);
        if (!GEngine->Exec(GEngine->GetWorld(), *Command))
        {
            OutError = FString::Printf(TEXT("Unreal rejected the video resolution request '%s'."), *Command);

            return false;
        }
    }

    NativeSession = InSession.GetNativeSession();
    if (NativeSession == nullptr)
    {
        OutError = TEXT("The Nictus Core raw session is not initialized.");

        return false;
    }

    Width = InWidth;
    Height = InHeight;
    Fps = InFps;
    ViewportWindow = Window;
    NextFenceValue = 0;
    NextCaptureSeconds = 0.0;
    bReportedFormatMismatch = false;
    bVideoInitializationFailed = false;
    BackBufferHandle = FSlateApplication::Get().GetRenderer()->OnBackBufferReadyToPresent().AddRaw(
        this, &FNictusCoreViewportVideo::OnBackBufferReady);

    return true;
}

bool FNictusCoreViewportVideo::InitializeVideoResources(FRHITexture *Source)
{
    const EPixelFormat SourcePixelFormat = Source->GetDesc().Format;
    if (SourcePixelFormat == PF_B8G8R8A8)
    {
        SharedFormat = DXGI_FORMAT_B8G8R8A8_UNORM;
    }
    else if (SourcePixelFormat == PF_A2B10G10R10)
    {
        SharedFormat = DXGI_FORMAT_R10G10B10A2_UNORM;
    }
    else
    {
        UE_LOG(LogNictusCore,
               Error,
               TEXT("Unsupported Unreal back-buffer pixel format %d for the Nictus video session."),
               static_cast<int32>(SourcePixelFormat));

        return false;
    }

    Device = GetID3D12DynamicRHI()->RHIGetDevice(0);
    std::uint64_t SharedFenceHandle = 0;
    auto Status = NativeSession->shared_fence(SharedFenceHandle);
    if (Status != NictusCoreStatusOk || SharedFenceHandle == 0)
    {
        UE_LOG(LogNictusCore, Error, TEXT("Core could not create the shared fence: %d"), static_cast<int32>(Status));
        Device.Reset();

        return false;
    }

    HRESULT Result = Device->OpenSharedHandle(reinterpret_cast<HANDLE>(static_cast<uintptr_t>(SharedFenceHandle)),
                                              IID_PPV_ARGS(&Fence));
    if (FAILED(Result))
    {
        UE_LOG(LogNictusCore, Error, TEXT("Failed to open Core's shared fence in D3D12: 0x%08x"), Result);
        Fence.Reset();
        Device.Reset();

        return false;
    }

    D3D12_HEAP_PROPERTIES Heap = {};
    Heap.Type = D3D12_HEAP_TYPE_DEFAULT;

    D3D12_RESOURCE_DESC Description = {};
    Description.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    Description.Width = Width;
    Description.Height = Height;
    Description.DepthOrArraySize = 1;
    Description.MipLevels = 1;
    Description.Format = SharedFormat;
    Description.SampleDesc.Count = 1;
    Description.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS;

    Slots.SetNum(SlotCount);
    for (uint32 SlotId = 0; SlotId < SlotCount; ++SlotId)
    {
        FSlot &Slot = Slots[SlotId];
        Result = Device->CreateCommittedResource(&Heap,
                                                 D3D12_HEAP_FLAG_SHARED,
                                                 &Description,
                                                 D3D12_RESOURCE_STATE_COMMON,
                                                 nullptr,
                                                 IID_PPV_ARGS(&Slot.Texture));
        if (FAILED(Result))
        {
            UE_LOG(LogNictusCore, Error, TEXT("Failed to create shared video slot %u: 0x%08x"), SlotId, Result);
            Slots.Reset();
            Fence.Reset();
            Device.Reset();

            return false;
        }

        HANDLE TextureHandle = nullptr;
        Result = Device->CreateSharedHandle(Slot.Texture.Get(), nullptr, GENERIC_ALL, nullptr, &TextureHandle);
        if (FAILED(Result))
        {
            UE_LOG(LogNictusCore, Error, TEXT("Failed to share video slot %u: 0x%08x"), SlotId, Result);
            Slots.Reset();
            Fence.Reset();
            Device.Reset();

            return false;
        }

        Status = NativeSession->bind_texture(
            SlotId, reinterpret_cast<uint64>(TextureHandle), static_cast<uint32>(SharedFormat), Width, Height);
        CloseHandle(TextureHandle);
        if (Status != NictusCoreStatusOk)
        {
            UE_LOG(LogNictusCore,
                   Error,
                   TEXT("Core rejected shared video slot %u: %d"),
                   SlotId,
                   static_cast<int32>(Status));
            Slots.Reset();
            Fence.Reset();
            Device.Reset();

            return false;
        }

        Slot.RHI = GetID3D12DynamicRHI()->RHICreateTexture2DFromResource(SourcePixelFormat,
                                                                         TexCreate_Shared | TexCreate_RenderTargetable |
                                                                             TexCreate_ShaderResource,
                                                                         FClearValueBinding::None,
                                                                         Slot.Texture.Get());
        if (!Slot.RHI.IsValid())
        {
            UE_LOG(LogNictusCore, Error, TEXT("Unreal could not wrap shared video slot %u as an RHI texture."), SlotId);
            Slots.Reset();
            Fence.Reset();
            Device.Reset();

            return false;
        }
    }

    SourceFormat = SourcePixelFormat;
    UE_LOG(LogNictusCore,
           Log,
           TEXT("Nictus video capture is ready at %ux%u with format %d."),
           Width,
           Height,
           static_cast<int32>(SourceFormat));

    return true;
}

void FNictusCoreViewportVideo::Shutdown()
{
    if (BackBufferHandle.IsValid() && FSlateApplication::IsInitialized())
    {
        if (FSlateRenderer *Renderer = FSlateApplication::Get().GetRenderer())
        {
            Renderer->OnBackBufferReadyToPresent().Remove(BackBufferHandle);
            FlushRenderingCommands();
        }
    }
    BackBufferHandle.Reset();

    for (FSlot &Slot : Slots)
    {
        Slot.RHI.SafeRelease();
        Slot.Texture.Reset();
    }

    Slots.Reset();
    Fence.Reset();
    Device.Reset();
    NativeSession = nullptr;
    ViewportWindow.Reset();
    NextFenceValue = 0;
    NextCaptureSeconds = 0.0;
    Width = 0;
    Height = 0;
    Fps = 0;
    SourceFormat = PF_Unknown;
    SharedFormat = DXGI_FORMAT_UNKNOWN;
    bReportedFormatMismatch = false;
    bVideoInitializationFailed = false;
}

void FNictusCoreViewportVideo::OnBackBufferReady(SWindow &Window, ISlateViewportProvider &ViewportProvider)
{
    if (ViewportWindow.Pin().Get() != &Window || NativeSession == nullptr)
    {
        return;
    }

    FRHITexture *Source = ViewportProvider.GetBackBufferResource();
    if (Source == nullptr)
    {
        return;
    }

    const FIntPoint Extent = Source->GetDesc().Extent;
    if (Extent.X != static_cast<int32>(Width) || Extent.Y != static_cast<int32>(Height))
    {
        return;
    }

    if (Slots.IsEmpty())
    {
        if (bVideoInitializationFailed || !InitializeVideoResources(Source))
        {
            bVideoInitializationFailed = true;

            return;
        }
    }

    if (Source->GetDesc().Format != SourceFormat)
    {
        if (!bReportedFormatMismatch)
        {
            bReportedFormatMismatch = true;
            UE_LOG(LogNictusCore,
                   Error,
                   TEXT("The final Unreal back buffer uses format %d; the Nictus video session uses format %d."),
                   static_cast<int32>(Source->GetDesc().Format),
                   static_cast<int32>(SourceFormat));
        }

        return;
    }

    const double Now = FPlatformTime::Seconds();
    if (Now < NextCaptureSeconds)
    {
        return;
    }

    FSlot *Available = nullptr;
    for (FSlot &Slot : Slots)
    {
        if (!Slot.bSubmitted || Fence->GetCompletedValue() >= Slot.ReleaseFenceValue)
        {
            Available = &Slot;

            break;
        }
    }
    if (Available == nullptr)
    {
        return;
    }

    const uint64 ReadyValue = ++NextFenceValue;
    const uint64 ReleaseValue = ++NextFenceValue;
    FRHICommandListImmediate &RHICmdList = FRHICommandListExecutor::GetImmediateCommandList();
    RHICmdList.CopyTexture(Source, Available->RHI, FRHICopyTextureInfo());
    RHICmdList.EnqueueLambda(TEXT("NictusSignalSharedFence"),
                             [NativeFence = Fence.Get(), ReadyValue](FRHICommandList &ExecutingCmdList)
                             {
                                 GetID3D12DynamicRHI()->RHISignalManualFence(ExecutingCmdList, NativeFence, ReadyValue);
                             });

    const uint32 SlotId = static_cast<uint32>(Available - Slots.GetData());
    const auto Status = NativeSession->submit_video(
        SlotId, ReadyValue, ReleaseValue, static_cast<uint64>(FMath::RoundToInt64(Now * 1'000'000'000.0)));
    if (Status == NictusCoreStatusOk)
    {
        Available->ReleaseFenceValue = ReleaseValue;
        Available->bSubmitted = true;
        NextCaptureSeconds = Now + 1.0 / static_cast<double>(Fps);
    }
    else
    {
        UE_LOG(LogNictusCore, Warning, TEXT("Core rejected the captured video slot: %d"), static_cast<int32>(Status));
    }
}
