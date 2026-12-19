#ifndef NICTUS_RTX_VIDEO_H
#define NICTUS_RTX_VIDEO_H

#include <stdint.h>
#include <wchar.h>

#ifdef __cplusplus
extern "C"
{
#endif

    // Creates one NVIDIA RTX Video Super Resolution session on the supplied
    // D3D11 device and immediate context. Both pointers are borrowed for the
    // duration of the session.
    int nictus_rtx_session_create(void *device,
                                  void *context,
                                  const wchar_t *app_data_path,
                                  const wchar_t *runtime_dir,
                                  void **out_session);

    // Applies VSR from an RGBA/BGRA input resource into an RGBA/BGRA output
    // resource. Output should have D3D11_BIND_UNORDERED_ACCESS. Quality is in
    // the NVIDIA NGX range 1 (Low) through 4 (Ultra).
    int nictus_rtx_session_evaluate(void *session,
                                    void *input,
                                    void *output,
                                    uint32_t input_width,
                                    uint32_t input_height,
                                    uint32_t output_width,
                                    uint32_t output_height,
                                    uint32_t quality);

    // Releases the feature and the last shared NGX initialization. Passing
    // NULL is allowed.
    void nictus_rtx_session_destroy(void *session);

    // Returns the calling thread's last error description. The pointer remains
    // valid until the next RTX Video call on the same thread.
    const char *nictus_rtx_last_error(void);

#ifdef __cplusplus
}
#endif

#endif
