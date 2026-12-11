// Unity Native Plugin API copyright (c) 2015 Unity Technologies ApS
// Licensed under the Unity Companion License.

#pragma once

#include "IUnityInterface.h"

typedef enum UnityGfxRenderer
{
    kUnityGfxRendererD3D11 = 2,
    kUnityGfxRendererD3D12 = 18,
} UnityGfxRenderer;

typedef enum UnityGfxDeviceEventType
{
    kUnityGfxDeviceEventInitialize = 0,
    kUnityGfxDeviceEventShutdown = 1,
} UnityGfxDeviceEventType;

typedef void(UNITY_INTERFACE_API *IUnityGraphicsDeviceEventCallback)(UnityGfxDeviceEventType eventType);

struct IUnityGraphics : IUnityInterface
{
    UnityGfxRenderer(UNITY_INTERFACE_API *GetRenderer)();
    void(UNITY_INTERFACE_API *RegisterDeviceEventCallback)(IUnityGraphicsDeviceEventCallback callback);
    void(UNITY_INTERFACE_API *UnregisterDeviceEventCallback)(IUnityGraphicsDeviceEventCallback callback);
    int(UNITY_INTERFACE_API *ReserveEventIDRange)(int count);
};
