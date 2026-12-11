// Unity Native Plugin API copyright (c) 2015 Unity Technologies ApS
// Licensed under the Unity Companion License.

#pragma once

#include "IUnityInterface.h"

#include <d3d12.h>
#include <dxgi.h>

struct UnityGraphicsD3D12ResourceState
{
    ID3D12Resource *resource;
    D3D12_RESOURCE_STATES expected;
    D3D12_RESOURCE_STATES current;
};

struct UnityGraphicsD3D12PluginEventConfig
{
    int graphicsQueueAccess;
    UINT32 flags;
    bool ensureActiveRenderTextureIsBound;
};

struct IUnityGraphicsD3D12v6 : IUnityInterface
{
    ID3D12Device *(UNITY_INTERFACE_API *GetDevice)();
    ID3D12Fence *(UNITY_INTERFACE_API *GetFrameFence)();
    UINT64(UNITY_INTERFACE_API *GetNextFrameFenceValue)();
    UINT64(UNITY_INTERFACE_API *ExecuteCommandList)(ID3D12GraphicsCommandList *commandList,
                                                    int stateCount,
                                                    UnityGraphicsD3D12ResourceState *states);
    void(UNITY_INTERFACE_API *SetPhysicalVideoMemoryControlValues)(const void *memInfo);
    ID3D12CommandQueue *(UNITY_INTERFACE_API *GetCommandQueue)();
    ID3D12Resource *(UNITY_INTERFACE_API *TextureFromRenderBuffer)(UnityRenderBuffer rb);
    ID3D12Resource *(UNITY_INTERFACE_API *TextureFromNativeTexture)(UnityTextureID texture);
    void(UNITY_INTERFACE_API *ConfigureEvent)(int eventID, const UnityGraphicsD3D12PluginEventConfig *config);
    bool(UNITY_INTERFACE_API *CommandRecordingState)(void *state);
};

constexpr unsigned long long UnityD3D12v6GuidHigh = 0xA396DCE58CAC4D78ULL;
constexpr unsigned long long UnityD3D12v6GuidLow = 0xAFDD9B281F20B840ULL;

struct IUnityGraphicsD3D12v5 : IUnityInterface
{
    ID3D12Device *(UNITY_INTERFACE_API *GetDevice)();
    ID3D12Fence *(UNITY_INTERFACE_API *GetFrameFence)();
    UINT64(UNITY_INTERFACE_API *GetNextFrameFenceValue)();
    UINT64(UNITY_INTERFACE_API *ExecuteCommandList)(ID3D12GraphicsCommandList *commandList,
                                                    int stateCount,
                                                    UnityGraphicsD3D12ResourceState *states);
    void(UNITY_INTERFACE_API *SetPhysicalVideoMemoryControlValues)(const void *memInfo);
    ID3D12CommandQueue *(UNITY_INTERFACE_API *GetCommandQueue)();
    ID3D12Resource *(UNITY_INTERFACE_API *TextureFromRenderBuffer)(UnityRenderBuffer rb);
};

constexpr unsigned long long UnityD3D12v5GuidHigh = 0xF5C8D8A37D37BC42ULL;
constexpr unsigned long long UnityD3D12v5GuidLow = 0xB02DFE93B5064A27ULL;
