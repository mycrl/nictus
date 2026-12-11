// Unity Native Plugin API copyright (c) 2015 Unity Technologies ApS
// Licensed under the Unity Companion License.

#pragma once

#if defined(_WIN32) || defined(__CYGWIN32__)
#define UNITY_INTERFACE_API __stdcall
#define UNITY_INTERFACE_EXPORT __declspec(dllexport)
#else
#define UNITY_INTERFACE_API
#define UNITY_INTERFACE_EXPORT __attribute__((visibility("default")))
#endif

struct UnityInterfaceGUID
{
    UnityInterfaceGUID(unsigned long long high, unsigned long long low) : m_GUIDHigh(high), m_GUIDLow(low)
    {
    }

    unsigned long long m_GUIDHigh;
    unsigned long long m_GUIDLow;
};

struct IUnityInterface
{
};

typedef struct IUnityInterfaces
{
    IUnityInterface *(UNITY_INTERFACE_API *GetInterface)(UnityInterfaceGUID guid);
    void(UNITY_INTERFACE_API *RegisterInterface)(UnityInterfaceGUID guid, IUnityInterface *ptr);
    IUnityInterface *(UNITY_INTERFACE_API *GetInterfaceSplit)(unsigned long long high, unsigned long long low);
    void(UNITY_INTERFACE_API *RegisterInterfaceSplit)(unsigned long long high,
                                                      unsigned long long low,
                                                      IUnityInterface *ptr);
} IUnityInterfaces;

extern "C" void UNITY_INTERFACE_EXPORT UNITY_INTERFACE_API UnityPluginLoad(IUnityInterfaces *unityInterfaces);

extern "C" void UNITY_INTERFACE_EXPORT UNITY_INTERFACE_API UnityPluginUnload();

struct RenderSurfaceBase;
typedef struct RenderSurfaceBase *UnityRenderBuffer;
typedef unsigned int UnityTextureID;
