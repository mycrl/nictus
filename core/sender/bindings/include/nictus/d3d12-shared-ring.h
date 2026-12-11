/**
 * Engine-neutral D3D12 shared texture ring used by the Unreal and Unity
 * adapter layers.
 *
 * The ring copies a source render target into persistent BGRA8 shared
 * resources. Nictus Core opens those resources through D3D11 and uses the same
 * shared fence to wait for source writes and signal conversion completion.
 */

#ifndef NICTUS_D3D12_SHARED_RING_H
#define NICTUS_D3D12_SHARED_RING_H
#pragma once

#include <d3d12.h>
#include <wrl/client.h>

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <vector>

namespace nictus::core::native
{

/**
 * One submitted shared texture.
 */
struct SharedTextureSubmission
{
    /** Zero-based ring slot. */
    std::uint64_t slot_id = 0;
    /** Fence value Core must wait for before reading. */
    std::uint64_t wait_fence_value = 0;
    /** Fence value Core signals after conversion. */
    std::uint64_t release_fence_value = 0;
};

/**
 * Persistent D3D12 copy ring and shared fence.
 *
 * One render thread should call submit. Core release events may arrive on a
 * worker thread and call release.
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
     * Creates the queue, shared textures, shared fence, command allocators, and
     * command lists.
     */
    HRESULT initialize(ID3D12Device *device,
                       std::uint32_t width,
                       std::uint32_t height,
                       std::size_t slot_count = DefaultSlotCount);

    /**
     * Copies source into a free shared slot and returns synchronization data.
     *
     * source_fence and source_fence_value identify when the engine queue has
     * completed writes to source. source_state is the state source will be in
     * after that fence reaches source_fence_value. The ring restores source to
     * the same state after CopyResource.
     */
    std::optional<SharedTextureSubmission> submit(ID3D12Resource *source,
                                                  D3D12_RESOURCE_STATES source_state,
                                                  ID3D12Fence *source_fence,
                                                  std::uint64_t source_fence_value,
                                                  std::uint64_t timestamp_ns);

    /**
     * Marks a slot available after Core reports TextureReleased.
     */
    void release(std::uint64_t slot_id);

    /**
     * Releases a slot whose Core submission was rejected locally.
     *
     * The ring waits for its copy to finish and signals the reserved Core
     * release value before making the slot available again.
     */
    void cancel(std::uint64_t slot_id);

    /**
     * Returns the shared texture handle for one slot.
     */
    HANDLE texture_handle(std::uint64_t slot_id) const;

    /**
     * Returns the shared fence handle.
     */
    HANDLE fence_handle() const
    {
        return fence_handle_;
    }

    /**
     * Returns the configured width.
     */
    std::uint32_t width() const noexcept
    {
        return width_;
    }

    /**
     * Returns the configured height.
     */
    std::uint32_t height() const noexcept
    {
        return height_;
    }

    /**
     * Returns the configured slot count.
     */
    std::size_t slot_count() const noexcept
    {
        return slots_.size();
    }

    /**
     * Returns whether initialization completed.
     */
    explicit operator bool() const noexcept
    {
        return queue_ != nullptr;
    }

  private:
    struct Slot
    {
        Microsoft::WRL::ComPtr<ID3D12Resource> texture;
        Microsoft::WRL::ComPtr<ID3D12CommandAllocator> allocator;
        Microsoft::WRL::ComPtr<ID3D12GraphicsCommandList> commands;
        HANDLE shared_handle = nullptr;
        std::uint64_t next_release_value = 0;
        std::uint64_t submitted_wait_value = 0;
        bool available = true;
    };

    void close();

    Microsoft::WRL::ComPtr<ID3D12Device> device_;
    Microsoft::WRL::ComPtr<ID3D12CommandQueue> queue_;
    Microsoft::WRL::ComPtr<ID3D12Fence> fence_;
    HANDLE fence_handle_ = nullptr;
    std::uint32_t width_ = 0;
    std::uint32_t height_ = 0;
    std::uint64_t next_fence_value_ = 0;
    std::vector<Slot> slots_;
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

    device_ = device;
    width_ = width;
    height_ = height;

    D3D12_COMMAND_QUEUE_DESC queue_desc = {};
    queue_desc.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
    queue_desc.Priority = D3D12_COMMAND_QUEUE_PRIORITY_NORMAL;
    HRESULT result = device_->CreateCommandQueue(&queue_desc, IID_PPV_ARGS(&queue_));
    if (FAILED(result))
    {
        close();

        return result;
    }

    result = device_->CreateFence(0, D3D12_FENCE_FLAG_SHARED, IID_PPV_ARGS(&fence_));
    if (FAILED(result))
    {
        close();

        return result;
    }

    result = device_->CreateSharedHandle(fence_.Get(), nullptr, GENERIC_ALL, nullptr, &fence_handle_);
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

    slots_.resize(slot_count);
    for (auto &slot : slots_)
    {
        result = device_->CreateCommittedResource(&heap,
                                                  D3D12_HEAP_FLAG_SHARED,
                                                  &description,
                                                  D3D12_RESOURCE_STATE_COMMON,
                                                  nullptr,
                                                  IID_PPV_ARGS(&slot.texture));
        if (FAILED(result))
        {
            close();

            return result;
        }

        result = device_->CreateSharedHandle(slot.texture.Get(), nullptr, GENERIC_ALL, nullptr, &slot.shared_handle);
        if (FAILED(result))
        {
            close();

            return result;
        }

        result = device_->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&slot.allocator));
        if (FAILED(result))
        {
            close();

            return result;
        }

        result = device_->CreateCommandList(
            0, D3D12_COMMAND_LIST_TYPE_DIRECT, slot.allocator.Get(), nullptr, IID_PPV_ARGS(&slot.commands));
        if (FAILED(result))
        {
            close();

            return result;
        }

        result = slot.commands->Close();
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

    auto found = std::find_if(slots_.begin(),
                              slots_.end(),
                              [](const Slot &slot)
                              {
                                  return slot.available;
                              });
    if (found == slots_.end())
    {
        return std::nullopt;
    }

    const auto slot_id = static_cast<std::uint64_t>(std::distance(slots_.begin(), found));
    auto &slot = *found;
    if (FAILED(slot.allocator->Reset()) || FAILED(slot.commands->Reset(slot.allocator.Get(), nullptr)))
    {
        return std::nullopt;
    }

    if (slot.next_release_value != 0)
    {
        queue_->Wait(fence_.Get(), slot.next_release_value);
    }

    if (source_fence != nullptr)
    {
        queue_->Wait(source_fence, source_fence_value);
    }

    detail::transition(slot.commands.Get(), source, source_state, D3D12_RESOURCE_STATE_COPY_SOURCE);
    detail::transition(
        slot.commands.Get(), slot.texture.Get(), D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST);
    slot.commands->CopyResource(slot.texture.Get(), source);
    detail::transition(slot.commands.Get(), source, D3D12_RESOURCE_STATE_COPY_SOURCE, source_state);
    detail::transition(
        slot.commands.Get(), slot.texture.Get(), D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON);

    if (FAILED(slot.commands->Close()))
    {
        return std::nullopt;
    }

    ID3D12CommandList *lists[] = {slot.commands.Get()};
    queue_->ExecuteCommandLists(1, lists);
    const auto wait_value = ++next_fence_value_;
    if (FAILED(queue_->Signal(fence_.Get(), wait_value)))
    {
        return std::nullopt;
    }

    slot.submitted_wait_value = wait_value;
    slot.next_release_value = ++next_fence_value_;
    slot.available = false;

    return SharedTextureSubmission{
        slot_id,
        wait_value,
        slot.next_release_value,
    };
}

inline void D3D12SharedRing::release(std::uint64_t slot_id)
{
    if (slot_id < slots_.size())
    {
        slots_[static_cast<std::size_t>(slot_id)].available = true;
    }
}

inline void D3D12SharedRing::cancel(std::uint64_t slot_id)
{
    if (slot_id >= slots_.size())
    {
        return;
    }

    auto &slot = slots_[static_cast<std::size_t>(slot_id)];
    if (slot.available)
    {
        return;
    }

    queue_->Wait(fence_.Get(), slot.submitted_wait_value);
    queue_->Signal(fence_.Get(), slot.next_release_value);
    slot.available = true;
}

inline HANDLE D3D12SharedRing::texture_handle(std::uint64_t slot_id) const
{
    if (slot_id >= slots_.size())
    {
        return nullptr;
    }

    return slots_[static_cast<std::size_t>(slot_id)].shared_handle;
}

inline void D3D12SharedRing::close()
{
    if (queue_ != nullptr && fence_ != nullptr)
    {
        const auto value = ++next_fence_value_;
        if (SUCCEEDED(queue_->Signal(fence_.Get(), value)))
        {
            HANDLE event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
            if (event != nullptr)
            {
                if (SUCCEEDED(fence_->SetEventOnCompletion(value, event)))
                {
                    WaitForSingleObject(event, 5000);
                }
                CloseHandle(event);
            }
        }
    }

    for (auto &slot : slots_)
    {
        if (slot.shared_handle != nullptr)
        {
            CloseHandle(slot.shared_handle);
            slot.shared_handle = nullptr;
        }
    }
    if (fence_handle_ != nullptr)
    {
        CloseHandle(fence_handle_);
        fence_handle_ = nullptr;
    }

    slots_.clear();
    fence_.Reset();
    queue_.Reset();
    device_.Reset();
    next_fence_value_ = 0;
    width_ = 0;
    height_ = 0;
}

} // namespace nictus::core::native

#endif
