/**
 * Engine-side D3D12 shared texture ring consumed by Nictus Core.
 *
 * Core uses a D3D11 device on the same adapter. This ring copies an Unreal
 * render target into persistent BGRA8 shared textures and exports one shared
 * fence for both source completion and conversion completion.
 */

#ifndef NICTUS_D3D12_SHARED_RING_H
#define NICTUS_D3D12_SHARED_RING_H
#pragma once

#include <d3d12.h>
#include <wrl/client.h>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <vector>

namespace nictus::core::native
{

/** One shared texture submission returned to the engine adapter. */
struct SharedTextureSubmission
{
    /** Zero-based ring slot identifier. */
    std::uint64_t slot_id = 0;
    /** Fence value Core waits for before reading the shared texture. */
    std::uint64_t wait_fence_value = 0;
    /** Fence value Core signals after conversion finishes. */
    std::uint64_t release_fence_value = 0;
};

/**
 * Persistent D3D12 copy ring and shared fence.
 *
 * The render thread calls submit. The game thread normally calls release when
 * Core emits TextureReleased. Slot availability is atomic so those two threads
 * may advance independently.
 */
class D3D12SharedRing final
{
  public:
    static constexpr std::size_t DefaultSlotCount = 4;

    D3D12SharedRing() = default;
    ~D3D12SharedRing();

    D3D12SharedRing(const D3D12SharedRing &) = delete;
    D3D12SharedRing &operator=(const D3D12SharedRing &) = delete;

    /**
     * Creates the command queue, shared textures, shared fence, allocators,
     * and command lists.
     */
    HRESULT initialize(ID3D12Device *device,
                       std::uint32_t width,
                       std::uint32_t height,
                       std::size_t slot_count = DefaultSlotCount);

    /**
     * Copies one engine resource into a free shared slot.
     *
     * source_fence and source_fence_value identify when the engine queue has
     * completed writes to source. source_state is restored after CopyResource.
     * Returns nullopt when all slots are occupied or a D3D operation fails.
     */
    std::optional<SharedTextureSubmission> submit(ID3D12Resource *source,
                                                  D3D12_RESOURCE_STATES source_state,
                                                  ID3D12Fence *source_fence,
                                                  std::uint64_t source_fence_value,
                                                  std::uint64_t timestamp_ns);

    /** Makes a slot available after Core reports TextureReleased. */
    void release(std::uint64_t slot_id);

    /**
     * Releases a reserved slot when Core rejected a submission.
     *
     * The ring waits for its copy command and signals the reserved release
     * value before accepting that slot again.
     */
    void cancel(std::uint64_t slot_id);

    /** Returns the shared texture handle for one slot. */
    HANDLE texture_handle(std::uint64_t slot_id) const;

    /** Returns the shared fence handle used by every slot. */
    HANDLE fence_handle() const
    {
        return FenceHandle;
    }

    /** Returns whether the ring GPU queue has completed the fence value. */
    bool is_fence_complete(std::uint64_t value) const
    {
        return Fence != nullptr && Fence->GetCompletedValue() >= value;
    }

    /** Returns the configured width. */
    std::uint32_t width() const noexcept
    {
        return Width;
    }

    /** Returns the configured height. */
    std::uint32_t height() const noexcept
    {
        return Height;
    }

    /** Returns the number of shared slots. */
    std::size_t slot_count() const noexcept
    {
        return Slots.size();
    }

    /** Returns whether initialization completed. */
    explicit operator bool() const noexcept
    {
        return Queue != nullptr;
    }

  private:
    struct Slot
    {
        Microsoft::WRL::ComPtr<ID3D12Resource> Texture;
        Microsoft::WRL::ComPtr<ID3D12CommandAllocator> Allocator;
        Microsoft::WRL::ComPtr<ID3D12GraphicsCommandList> Commands;
        HANDLE SharedHandle = nullptr;
        std::uint64_t NextReleaseValue = 0;
        std::uint64_t SubmittedWaitValue = 0;
        std::atomic_bool Available{true};
    };

    void close();

    Microsoft::WRL::ComPtr<ID3D12Device> Device;
    Microsoft::WRL::ComPtr<ID3D12CommandQueue> Queue;
    Microsoft::WRL::ComPtr<ID3D12Fence> Fence;
    HANDLE FenceHandle = nullptr;
    std::uint32_t Width = 0;
    std::uint32_t Height = 0;
    std::uint64_t NextFenceValue = 0;
    std::vector<std::unique_ptr<Slot>> Slots;
};

namespace detail
{

constexpr auto SharedTextureFlags =
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS;

inline void transition(ID3D12GraphicsCommandList *commands,
                       ID3D12Resource *resource,
                       D3D12_RESOURCE_STATES before,
                       D3D12_RESOURCE_STATES after)
{
    if (before == after)
    {
        return;
    }

    D3D12_RESOURCE_BARRIER barrier = {};
    barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    barrier.Transition.pResource = resource;
    barrier.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
    barrier.Transition.StateBefore = before;
    barrier.Transition.StateAfter = after;
    commands->ResourceBarrier(1, &barrier);
}

} // namespace detail

inline D3D12SharedRing::~D3D12SharedRing()
{
    close();
}

inline HRESULT D3D12SharedRing::initialize(ID3D12Device *device,
                                           std::uint32_t width,
                                           std::uint32_t height,
                                           std::size_t slot_count)
{
    close();
    if (device == nullptr || width == 0 || height == 0 || slot_count == 0)
    {
        return E_INVALIDARG;
    }

    Device = device;
    Width = width;
    Height = height;

    D3D12_COMMAND_QUEUE_DESC queue_description = {};
    queue_description.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
    queue_description.Priority = D3D12_COMMAND_QUEUE_PRIORITY_NORMAL;
    HRESULT result = Device->CreateCommandQueue(&queue_description, IID_PPV_ARGS(&Queue));
    if (FAILED(result))
    {
        close();

        return result;
    }

    result = Device->CreateFence(0, D3D12_FENCE_FLAG_SHARED, IID_PPV_ARGS(&Fence));
    if (FAILED(result))
    {
        close();

        return result;
    }

    result = Device->CreateSharedHandle(Fence.Get(), nullptr, GENERIC_ALL, nullptr, &FenceHandle);
    if (FAILED(result))
    {
        close();

        return result;
    }

    D3D12_HEAP_PROPERTIES heap = {};
    heap.Type = D3D12_HEAP_TYPE_DEFAULT;

    D3D12_RESOURCE_DESC description = {};
    description.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    description.Width = width;
    description.Height = height;
    description.DepthOrArraySize = 1;
    description.MipLevels = 1;
    description.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    description.SampleDesc.Count = 1;
    description.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
    description.Flags = detail::SharedTextureFlags;

    Slots.reserve(slot_count);
    for (std::size_t index = 0; index < slot_count; ++index)
    {
        Slots.push_back(std::make_unique<Slot>());
        auto &slot = *Slots.back();
        result = Device->CreateCommittedResource(&heap,
                                                 D3D12_HEAP_FLAG_SHARED,
                                                 &description,
                                                 D3D12_RESOURCE_STATE_COMMON,
                                                 nullptr,
                                                 IID_PPV_ARGS(&slot.Texture));
        if (FAILED(result))
        {
            close();

            return result;
        }

        result = Device->CreateSharedHandle(slot.Texture.Get(), nullptr, GENERIC_ALL, nullptr, &slot.SharedHandle);
        if (FAILED(result))
        {
            close();

            return result;
        }

        result = Device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&slot.Allocator));
        if (FAILED(result))
        {
            close();

            return result;
        }

        result = Device->CreateCommandList(
            0, D3D12_COMMAND_LIST_TYPE_DIRECT, slot.Allocator.Get(), nullptr, IID_PPV_ARGS(&slot.Commands));
        if (FAILED(result))
        {
            close();

            return result;
        }

        result = slot.Commands->Close();
        if (FAILED(result))
        {
            close();

            return result;
        }
    }

    return S_OK;
}

inline std::optional<SharedTextureSubmission> D3D12SharedRing::submit(ID3D12Resource *source,
                                                                      D3D12_RESOURCE_STATES source_state,
                                                                      ID3D12Fence *source_fence,
                                                                      std::uint64_t source_fence_value,
                                                                      std::uint64_t timestamp_ns)
{
    (void)timestamp_ns;
    if (source == nullptr)
    {
        return std::nullopt;
    }

    std::size_t slot_index = 0;
    for (; slot_index < Slots.size(); ++slot_index)
    {
        bool expected = true;
        if (Slots[slot_index]->Available.compare_exchange_strong(
                expected, false, std::memory_order_acq_rel, std::memory_order_acquire))
        {
            break;
        }
    }
    if (slot_index == Slots.size())
    {
        return std::nullopt;
    }

    auto &slot = *Slots[slot_index];
    auto release_reservation = [&slot]()
    {
        slot.Available.store(true, std::memory_order_release);
    };

    if (FAILED(slot.Allocator->Reset()) || FAILED(slot.Commands->Reset(slot.Allocator.Get(), nullptr)))
    {
        release_reservation();

        return std::nullopt;
    }

    if (slot.NextReleaseValue != 0)
    {
        Queue->Wait(Fence.Get(), slot.NextReleaseValue);
    }

    if (source_fence != nullptr)
    {
        Queue->Wait(source_fence, source_fence_value);
    }

    detail::transition(slot.Commands.Get(), source, source_state, D3D12_RESOURCE_STATE_COPY_SOURCE);
    detail::transition(
        slot.Commands.Get(), slot.Texture.Get(), D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST);
    slot.Commands->CopyResource(slot.Texture.Get(), source);
    detail::transition(slot.Commands.Get(), source, D3D12_RESOURCE_STATE_COPY_SOURCE, source_state);
    detail::transition(
        slot.Commands.Get(), slot.Texture.Get(), D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON);

    if (FAILED(slot.Commands->Close()))
    {
        release_reservation();

        return std::nullopt;
    }

    ID3D12CommandList *command_lists[] = {slot.Commands.Get()};
    Queue->ExecuteCommandLists(1, command_lists);
    const auto wait_value = ++NextFenceValue;
    if (FAILED(Queue->Signal(Fence.Get(), wait_value)))
    {
        release_reservation();

        return std::nullopt;
    }

    slot.SubmittedWaitValue = wait_value;
    slot.NextReleaseValue = ++NextFenceValue;

    return SharedTextureSubmission{
        static_cast<std::uint64_t>(slot_index),
        wait_value,
        slot.NextReleaseValue,
    };
}

inline void D3D12SharedRing::release(std::uint64_t slot_id)
{
    if (slot_id < Slots.size())
    {
        Slots[static_cast<std::size_t>(slot_id)]->Available.store(true, std::memory_order_release);
    }
}

inline void D3D12SharedRing::cancel(std::uint64_t slot_id)
{
    if (slot_id >= Slots.size())
    {
        return;
    }

    auto &slot = *Slots[static_cast<std::size_t>(slot_id)];
    if (slot.Available.load(std::memory_order_acquire))
    {
        return;
    }

    Queue->Wait(Fence.Get(), slot.SubmittedWaitValue);
    Queue->Signal(Fence.Get(), slot.NextReleaseValue);
    slot.Available.store(true, std::memory_order_release);
}

inline HANDLE D3D12SharedRing::texture_handle(std::uint64_t slot_id) const
{
    if (slot_id >= Slots.size())
    {
        return nullptr;
    }

    return Slots[static_cast<std::size_t>(slot_id)]->SharedHandle;
}

inline void D3D12SharedRing::close()
{
    if (Queue != nullptr && Fence != nullptr)
    {
        const auto value = ++NextFenceValue;
        if (SUCCEEDED(Queue->Signal(Fence.Get(), value)))
        {
            HANDLE event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
            if (event != nullptr)
            {
                if (SUCCEEDED(Fence->SetEventOnCompletion(value, event)))
                {
                    WaitForSingleObject(event, 5000);
                }
                CloseHandle(event);
            }
        }
    }

    for (auto &slot_pointer : Slots)
    {
        auto &slot = *slot_pointer;
        if (slot.SharedHandle != nullptr)
        {
            CloseHandle(slot.SharedHandle);
            slot.SharedHandle = nullptr;
        }
    }
    if (FenceHandle != nullptr)
    {
        CloseHandle(FenceHandle);
        FenceHandle = nullptr;
    }

    Slots.clear();
    Fence.Reset();
    Queue.Reset();
    Device.Reset();
    NextFenceValue = 0;
    Width = 0;
    Height = 0;
}

} // namespace nictus::core::native

#endif
