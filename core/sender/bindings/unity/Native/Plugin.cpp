#include "Unity/IUnityGraphics.h"
#include "Unity/IUnityGraphicsD3D12.h"

#include "nictus/d3d12-shared-ring.h"

#include <Windows.h>

#include <cstdint>
#include <limits>
#include <memory>
#include <mutex>

using nictus::core::native::D3D12SharedRing;
using nictus::core::native::SharedTextureSubmission;

namespace
{

IUnityInterfaces *GUnityInterfaces = nullptr;
IUnityGraphics *GGraphics = nullptr;
IUnityGraphicsD3D12v6 *GD3D12v6 = nullptr;
IUnityGraphicsD3D12v5 *GD3D12v5 = nullptr;
std::mutex GRingLock;

struct UnityRing
{
    D3D12SharedRing Ring;
};

ID3D12Device *GetDevice()
{
    if (GD3D12v6 != nullptr)
    {
        return GD3D12v6->GetDevice();
    }

    if (GD3D12v5 != nullptr)
    {
        return GD3D12v5->GetDevice();
    }

    return nullptr;
}

ID3D12Fence *GetFrameFence()
{
    if (GD3D12v6 != nullptr)
    {
        return GD3D12v6->GetFrameFence();
    }

    if (GD3D12v5 != nullptr)
    {
        return GD3D12v5->GetFrameFence();
    }

    return nullptr;
}

std::uint64_t GetNextFrameFenceValue()
{
    if (GD3D12v6 != nullptr)
    {
        return GD3D12v6->GetNextFrameFenceValue();
    }

    if (GD3D12v5 != nullptr)
    {
        return GD3D12v5->GetNextFrameFenceValue();
    }

    return 0;
}

void RefreshInterfaces()
{
    GD3D12v6 = nullptr;
    GD3D12v5 = nullptr;
    if (GUnityInterfaces == nullptr)
    {
        return;
    }

    GD3D12v6 = static_cast<IUnityGraphicsD3D12v6 *>(
        GUnityInterfaces->GetInterfaceSplit(UnityD3D12v6GuidHigh, UnityD3D12v6GuidLow));
    if (GD3D12v6 == nullptr)
    {
        GD3D12v5 = static_cast<IUnityGraphicsD3D12v5 *>(
            GUnityInterfaces->GetInterfaceSplit(UnityD3D12v5GuidHigh, UnityD3D12v5GuidLow));
    }
}

} // namespace

extern "C" void UNITY_INTERFACE_EXPORT UNITY_INTERFACE_API UnityPluginLoad(IUnityInterfaces *unityInterfaces)
{
    GUnityInterfaces = unityInterfaces;
    if (GUnityInterfaces != nullptr)
    {
        GGraphics = static_cast<IUnityGraphics *>(
            GUnityInterfaces->GetInterfaceSplit(0x7CBA0A9CA4DDB544ULL, 0x8C5AD4926EB17B11ULL));
    }

    RefreshInterfaces();
}

extern "C" void UNITY_INTERFACE_EXPORT UNITY_INTERFACE_API UnityPluginUnload()
{
    GGraphics = nullptr;
    GD3D12v6 = nullptr;
    GD3D12v5 = nullptr;
    GUnityInterfaces = nullptr;
}

extern "C" __declspec(dllexport) int nictus_core_unity_get_renderer()
{
    return GGraphics == nullptr ? -1 : static_cast<int>(GGraphics->GetRenderer());
}

extern "C" __declspec(dllexport) int nictus_core_unity_get_adapter_luid(std::uint32_t *low, std::int32_t *high)
{
    if (low == nullptr || high == nullptr)
    {
        return E_INVALIDARG;
    }

    RefreshInterfaces();
    auto *device = GetDevice();
    if (device == nullptr)
    {
        return E_NOINTERFACE;
    }

    const LUID luid = device->GetAdapterLuid();
    *low = luid.LowPart;
    *high = luid.HighPart;

    return S_OK;
}

extern "C" __declspec(dllexport) int nictus_core_unity_ring_create(std::uint32_t width,
                                                                   std::uint32_t height,
                                                                   std::uint32_t slot_count,
                                                                   void **out_ring)
{
    if (out_ring == nullptr)
    {
        return E_INVALIDARG;
    }

    *out_ring = nullptr;

    RefreshInterfaces();
    auto *device = GetDevice();
    if (device == nullptr)
    {
        return E_NOINTERFACE;
    }

    auto ring = std::make_unique<UnityRing>();
    const HRESULT result = ring->Ring.initialize(device, width, height, slot_count);
    if (FAILED(result))
    {
        return result;
    }

    *out_ring = ring.release();

    return S_OK;
}

extern "C" __declspec(dllexport) void nictus_core_unity_ring_destroy(void *ring)
{
    delete static_cast<UnityRing *>(ring);
}

extern "C" __declspec(dllexport) std::uint64_t nictus_core_unity_ring_fence_handle(void *ring)
{
    if (ring == nullptr)
    {
        return 0;
    }

    return reinterpret_cast<std::uint64_t>(static_cast<UnityRing *>(ring)->Ring.fence_handle());
}

extern "C" __declspec(dllexport) std::uint64_t nictus_core_unity_ring_texture_handle(void *ring, std::uint64_t slot_id)
{
    if (ring == nullptr)
    {
        return 0;
    }

    return reinterpret_cast<std::uint64_t>(static_cast<UnityRing *>(ring)->Ring.texture_handle(slot_id));
}

extern "C" __declspec(dllexport) int nictus_core_unity_ring_submit(void *ring,
                                                                   ID3D12Resource *source,
                                                                   int source_state,
                                                                   std::uint64_t timestamp_ns,
                                                                   std::uint64_t *slot_id,
                                                                   std::uint64_t *wait_value,
                                                                   std::uint64_t *release_value)
{
    if (ring == nullptr || source == nullptr || slot_id == nullptr || wait_value == nullptr || release_value == nullptr)
    {
        return E_INVALIDARG;
    }

    RefreshInterfaces();
    const auto frame_fence = GetFrameFence();
    const auto frame_value = GetNextFrameFenceValue();
    std::lock_guard<std::mutex> guard(GRingLock);
    const auto submission = static_cast<UnityRing *>(ring)->Ring.submit(
        source, static_cast<D3D12_RESOURCE_STATES>(source_state), frame_fence, frame_value, timestamp_ns);
    if (!submission)
    {
        return HRESULT_FROM_WIN32(ERROR_NOT_ENOUGH_MEMORY);
    }

    *slot_id = submission->slot_id;
    *wait_value = submission->wait_fence_value;
    *release_value = submission->release_fence_value;

    return S_OK;
}

extern "C" __declspec(dllexport) void nictus_core_unity_ring_release(void *ring, std::uint64_t slot_id)
{
    if (ring == nullptr)
    {
        return;
    }

    std::lock_guard<std::mutex> guard(GRingLock);
    static_cast<UnityRing *>(ring)->Ring.release(slot_id);
}

extern "C" __declspec(dllexport) void nictus_core_unity_ring_cancel(void *ring, std::uint64_t slot_id)
{
    if (ring == nullptr)
    {
        return;
    }

    std::lock_guard<std::mutex> guard(GRingLock);
    static_cast<UnityRing *>(ring)->Ring.cancel(slot_id);
}
