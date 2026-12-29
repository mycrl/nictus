#pragma once

#include "CoreMinimal.h"
#include "Delegates/IDelegateInstance.h"
#include "NictusCore/RawSession.h"
#include "RHIResources.h"

#include <d3d12.h>
#include <wrl/client.h>

class ISlateViewportProvider;
class FRHITexture;
class SWindow;

/**
 * Copies Unreal's final composed back buffer into Nictus Core shared textures.
 *
 * The copies are recorded on Unreal's D3D12 command queue. Core reads the
 * shared textures after a shared fence is signaled, and signals the same fence
 * when a slot can be reused.
 */
class NICTUSCORE_API FNictusCoreViewportVideo final
{
  public:
    FNictusCoreViewportVideo() = default;
    ~FNictusCoreViewportVideo();

    FNictusCoreViewportVideo(const FNictusCoreViewportVideo &) = delete;
    FNictusCoreViewportVideo &operator=(const FNictusCoreViewportVideo &) = delete;

    /**
     * Binds to Unreal's final-back-buffer callback for the game viewport.
     *
     * When the current viewport does not match the requested size, the plugin
     * requests a render-resolution change through Unreal. Frames whose final
     * back buffer still has another size are discarded until the requested
     * resolution is active.
     *
     * Shared D3D12 slots are created lazily from the first rendered frame, so
     * offscreen viewports do not need a pre-existing FSceneViewport render
     * target during session startup.
     */
    bool Initialize(FNictusCoreRawSession &InSession, uint32 Width, uint32 Height, uint32 Fps, FString &OutError);

    void Shutdown();

  private:
    struct FSlot
    {
        Microsoft::WRL::ComPtr<ID3D12Resource> Texture;
        FTextureRHIRef RHI;
        uint64 ReleaseFenceValue = 0;
        bool bSubmitted = false;
    };

    bool InitializeVideoResources(FRHITexture *Source);
    void OnBackBufferReady(SWindow &Window, ISlateViewportProvider &ViewportProvider);

    nictus::core::RawSession *NativeSession = nullptr;
    Microsoft::WRL::ComPtr<ID3D12Device> Device;
    Microsoft::WRL::ComPtr<ID3D12Fence> Fence;
    TArray<FSlot> Slots;
    FDelegateHandle BackBufferHandle;
    TWeakPtr<SWindow> ViewportWindow;
    uint64 NextFenceValue = 0;
    double NextCaptureSeconds = 0.0;
    uint32 Width = 0;
    uint32 Height = 0;
    uint32 Fps = 0;
    EPixelFormat SourceFormat = PF_Unknown;
    DXGI_FORMAT SharedFormat = DXGI_FORMAT_UNKNOWN;
    bool bReportedFormatMismatch = false;
    bool bVideoInitializationFailed = false;
};
