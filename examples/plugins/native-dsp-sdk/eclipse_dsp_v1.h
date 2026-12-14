#ifndef ECLIPSE_DSP_V1_H
#define ECLIPSE_DSP_V1_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define ECLIPSE_DSP_ABI_VERSION 1u

typedef struct EclipseDspV1Descriptor {
    uint32_t abi_version;
    uint32_t param_count;
    void* (*create)(uint32_t sample_rate, uint16_t channels);
    void (*destroy)(void* instance);
    void (*reset)(void* instance, uint32_t sample_rate, uint16_t channels);
    void (*set_param)(void* instance, uint32_t index, float value);
    void (*process_interleaved)(void* instance, float* samples, uint32_t frames, uint16_t channels);
} EclipseDspV1Descriptor;

#ifdef _WIN32
__declspec(dllexport)
#endif
const EclipseDspV1Descriptor* eclipse_dsp_v1_descriptor(void);

#ifdef __cplusplus
}
#endif

#endif /* ECLIPSE_DSP_V1_H */
