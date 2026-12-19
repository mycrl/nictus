#include "rtx_video.h"

#include <d3d11_4.h>
#include <nvsdk_ngx.h>
#include <nvsdk_ngx_defs.h>
#include <nvsdk_ngx_defs_vsr.h>
#include <nvsdk_ngx_params.h>
#include <wrl/client.h>

#include <cstdio>
#include <exception>
#include <mutex>
#include <string>

using Microsoft::WRL::ComPtr;

namespace
{
constexpr int kOk = 0;
constexpr int kUnavailable = 1;
constexpr int kInvalidArgument = 2;
constexpr int kCreateFailed = 3;
constexpr int kEvaluateFailed = 4;

thread_local std::string g_last_error;

void clear_error()
{
    g_last_error.clear();
}

int fail(int code, const char *message)
{
    g_last_error = message ? message : "unknown RTX Video error";
    return code;
}

int fail_result(int code, const char *operation, NVSDK_NGX_Result result)
{
    char buffer[256] = {};
    std::snprintf(buffer, sizeof(buffer), "%s failed (0x%08X)", operation, static_cast<unsigned int>(result));
    g_last_error = buffer;
    return code;
}

class MultithreadGuard
{
  public:
    explicit MultithreadGuard(ID3D11DeviceContext *context)
    {
        if (SUCCEEDED(context->QueryInterface(__uuidof(ID3D10Multithread), &m_multithread)) && m_multithread)
        {
            m_multithread->Enter();
            m_entered = true;
        }
    }

    ~MultithreadGuard()
    {
        if (m_entered && m_multithread)
        {
            m_multithread->Leave();
        }
    }

    MultithreadGuard(const MultithreadGuard &) = delete;
    MultithreadGuard &operator=(const MultithreadGuard &) = delete;

  private:
    ComPtr<ID3D10Multithread> m_multithread;
    bool m_entered = false;
};

struct SharedRuntime
{
    std::mutex mutex;
    ID3D11Device *device = nullptr;
    NVSDK_NGX_Parameter *parameters = nullptr;
    ComPtr<ID3D11Buffer> scratch;
    size_t session_count = 0;
};

SharedRuntime &runtime()
{
    static SharedRuntime *instance = new SharedRuntime;
    return *instance;
}

struct Session
{
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    NVSDK_NGX_Handle *feature = nullptr;
    bool registered = false;
};

void release_runtime_locked(SharedRuntime &shared)
{
    if (shared.parameters)
    {
        NVSDK_NGX_D3D11_Shutdown1(shared.device);
        NVSDK_NGX_D3D11_DestroyParameters(shared.parameters);
    }

    shared.parameters = nullptr;
    shared.device = nullptr;
    shared.scratch.Reset();
}

int initialize_runtime(SharedRuntime &shared, ID3D11Device *device, const wchar_t *runtime_dir)
{
    std::wstring feature_path;
    const wchar_t *paths[1] = {};
    NVSDK_NGX_FeatureCommonInfo common = {};

    if (runtime_dir && runtime_dir[0] != L'\0')
    {
        feature_path = runtime_dir;
        paths[0] = feature_path.c_str();
        common.PathListInfo.Path = paths;
        common.PathListInfo.Length = 1;
    }

    common.LoggingInfo.MinimumLoggingLevel = NVSDK_NGX_LOGGING_LEVEL_OFF;

    NVSDK_NGX_Result result = NVSDK_NGX_D3D11_Init(0, L".", device, &common, NVSDK_NGX_Version_API);
    if (NVSDK_NGX_FAILED(result))
    {
        return fail_result(kUnavailable, "NVSDK_NGX_D3D11_Init", result);
    }

    NVSDK_NGX_Parameter *parameters = nullptr;
    result = NVSDK_NGX_D3D11_GetCapabilityParameters(&parameters);
    if (NVSDK_NGX_FAILED(result) || !parameters)
    {
        NVSDK_NGX_D3D11_Shutdown1(device);
        return NVSDK_NGX_FAILED(result)
                   ? fail_result(kUnavailable, "NVSDK_NGX_D3D11_GetCapabilityParameters", result)
                   : fail(kUnavailable, "NVSDK_NGX_D3D11_GetCapabilityParameters returned no parameters");
    }

    int available = 0;
    result = parameters->Get(NVSDK_NGX_Parameter_VSR_Available, &available);
    if (NVSDK_NGX_FAILED(result) || available == 0)
    {
        NVSDK_NGX_D3D11_Shutdown1(device);
        NVSDK_NGX_D3D11_DestroyParameters(parameters);
        return NVSDK_NGX_FAILED(result) ? fail_result(kUnavailable, "VSR availability query", result)
                                        : fail(kUnavailable, "VSR is not available on this GPU or driver");
    }

    size_t scratch_size = 0;
    result = NVSDK_NGX_D3D11_GetScratchBufferSize(NVSDK_NGX_Feature_VSR, parameters, &scratch_size);
    if (NVSDK_NGX_FAILED(result))
    {
        NVSDK_NGX_D3D11_Shutdown1(device);
        NVSDK_NGX_D3D11_DestroyParameters(parameters);
        return fail_result(kCreateFailed, "NVSDK_NGX_D3D11_GetScratchBufferSize", result);
    }

    ComPtr<ID3D11Buffer> scratch;
    if (scratch_size != 0)
    {
        D3D11_BUFFER_DESC description = {};
        description.ByteWidth = static_cast<UINT>(scratch_size);
        description.Usage = D3D11_USAGE_DEFAULT;

        const HRESULT status = device->CreateBuffer(&description, nullptr, &scratch);
        if (FAILED(status))
        {
            NVSDK_NGX_D3D11_Shutdown1(device);
            NVSDK_NGX_D3D11_DestroyParameters(parameters);
            return fail(kCreateFailed, "failed to allocate the RTX Video scratch buffer");
        }

        parameters->Set(NVSDK_NGX_Parameter_Scratch, static_cast<void *>(scratch.Get()));
        parameters->Set(NVSDK_NGX_Parameter_Scratch_SizeInBytes, static_cast<unsigned long long>(scratch_size));
    }

    shared.device = device;
    shared.parameters = parameters;
    shared.scratch = scratch;
    return kOk;
}
} // namespace

extern "C" int nictus_rtx_session_create(void *device_ptr,
                                         void *context_ptr,
                                         const wchar_t *app_data_path,
                                         const wchar_t *runtime_dir,
                                         void **out_session)
{
    clear_error();

    if (!device_ptr || !context_ptr || !app_data_path || !out_session)
    {
        return fail(kInvalidArgument, "invalid RTX Video session arguments");
    }

    *out_session = nullptr;

    try
    {
        auto *session = new Session;
        session->device = static_cast<ID3D11Device *>(device_ptr);
        session->context = static_cast<ID3D11DeviceContext *>(context_ptr);

        SharedRuntime &shared = runtime();
        std::lock_guard<std::mutex> lock(shared.mutex);

        if (shared.session_count == 0)
        {
            const int status = initialize_runtime(shared, session->device.Get(), runtime_dir);
            if (status != kOk)
            {
                delete session;
                return status;
            }
        }
        else if (shared.device != session->device.Get())
        {
            delete session;
            return fail(kUnavailable, "RTX Video SDK is already initialized on another D3D11 device");
        }

        {
            MultithreadGuard guard(session->context.Get());
            const NVSDK_NGX_Result result = NVSDK_NGX_D3D11_CreateFeature(
                session->context.Get(), NVSDK_NGX_Feature_VSR, shared.parameters, &session->feature);
            if (NVSDK_NGX_FAILED(result) || !session->feature)
            {
                if (session->feature)
                {
                    NVSDK_NGX_D3D11_ReleaseFeature(session->feature);
                    session->feature = nullptr;
                }

                if (shared.session_count == 0)
                {
                    release_runtime_locked(shared);
                }

                delete session;
                return NVSDK_NGX_FAILED(result)
                           ? fail_result(kCreateFailed, "NVSDK_NGX_D3D11_CreateFeature", result)
                           : fail(kCreateFailed, "NVSDK_NGX_D3D11_CreateFeature returned no feature");
            }
        }

        ++shared.session_count;
        session->registered = true;
        *out_session = session;
        return kOk;
    }
    catch (const std::exception &error)
    {
        return fail(kCreateFailed, error.what());
    }
}

extern "C" int nictus_rtx_session_evaluate(void *session_ptr,
                                           void *input_ptr,
                                           void *output_ptr,
                                           uint32_t input_width,
                                           uint32_t input_height,
                                           uint32_t output_width,
                                           uint32_t output_height,
                                           uint32_t quality)
{
    clear_error();

    if (!session_ptr || !input_ptr || !output_ptr || input_width == 0 || input_height == 0 || output_width == 0 ||
        output_height == 0 || quality < 1 || quality > 4)
    {
        return fail(kInvalidArgument, "invalid RTX Video evaluation arguments");
    }

    try
    {
        auto *session = static_cast<Session *>(session_ptr);
        SharedRuntime &shared = runtime();
        std::lock_guard<std::mutex> lock(shared.mutex);

        if (!session->registered || !shared.parameters || !session->feature)
        {
            return fail(kUnavailable, "RTX Video session is not initialized");
        }

        MultithreadGuard guard(session->context.Get());
        NVSDK_NGX_Parameter_SetD3d11Resource(
            shared.parameters, NVSDK_NGX_Parameter_Input1, static_cast<ID3D11Resource *>(input_ptr));
        NVSDK_NGX_Parameter_SetD3d11Resource(
            shared.parameters, NVSDK_NGX_Parameter_Output, static_cast<ID3D11Resource *>(output_ptr));
        NVSDK_NGX_Parameter_SetUI(shared.parameters, NVSDK_NGX_Parameter_Rect_X, 0);
        NVSDK_NGX_Parameter_SetUI(shared.parameters, NVSDK_NGX_Parameter_Rect_Y, 0);
        NVSDK_NGX_Parameter_SetUI(shared.parameters, NVSDK_NGX_Parameter_Rect_W, input_width);
        NVSDK_NGX_Parameter_SetUI(shared.parameters, NVSDK_NGX_Parameter_Rect_H, input_height);
        NVSDK_NGX_Parameter_SetUI(shared.parameters, NVSDK_NGX_Parameter_OutRect_X, 0);
        NVSDK_NGX_Parameter_SetUI(shared.parameters, NVSDK_NGX_Parameter_OutRect_Y, 0);
        NVSDK_NGX_Parameter_SetUI(shared.parameters, NVSDK_NGX_Parameter_OutRect_W, output_width);
        NVSDK_NGX_Parameter_SetUI(shared.parameters, NVSDK_NGX_Parameter_OutRect_H, output_height);
        NVSDK_NGX_Parameter_SetUI(shared.parameters, NVSDK_NGX_Parameter_VSR_QualityLevel, quality);

        const NVSDK_NGX_Result result =
            NVSDK_NGX_D3D11_EvaluateFeature_C(session->context.Get(), session->feature, shared.parameters, nullptr);
        if (NVSDK_NGX_FAILED(result))
        {
            return fail_result(kEvaluateFailed, "NVSDK_NGX_D3D11_EvaluateFeature", result);
        }

        return kOk;
    }
    catch (const std::exception &error)
    {
        return fail(kEvaluateFailed, error.what());
    }
}

extern "C" void nictus_rtx_session_destroy(void *session_ptr)
{
    if (!session_ptr)
    {
        return;
    }

    auto *session = static_cast<Session *>(session_ptr);

    try
    {
        SharedRuntime &shared = runtime();
        std::lock_guard<std::mutex> lock(shared.mutex);

        if (session->registered)
        {
            {
                MultithreadGuard guard(session->context.Get());
                NVSDK_NGX_D3D11_ReleaseFeature(session->feature);
            }

            session->feature = nullptr;
            session->registered = false;
            --shared.session_count;

            if (shared.session_count == 0)
            {
                release_runtime_locked(shared);
            }
        }
    }
    catch (...)
    {
    }

    delete session;
}

extern "C" const char *nictus_rtx_last_error(void)
{
    return g_last_error.c_str();
}
