/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef VICTORY_NATIVE_INPUT_HOST_H
#define VICTORY_NATIVE_INPUT_HOST_H

#include "native_input.h"

#ifdef __cplusplus
extern "C" {
#endif

/* The reload host owns every title hook. A code image registers its detours
 * through create_hook and receives the host's stable trampoline as the
 * original; enable_hooks then routes each hooked target to this generation.
 * Targets the generation did not register fall through to the title code. */
typedef struct NativeInputHost {
    uint32_t size;
    uint32_t version;
    uint32_t generation;
    int32_t start_enabled;
    void* context;
    int32_t (*create_hook)(void* context, void* target, void* detour, void** original);
    int32_t (*enable_hooks)(void* context);
    int32_t (*owns_hook)(void* context, const void* target);
} NativeInputHost;

#define NATIVE_INPUT_HOST_VERSION 1

typedef int32_t (*NativeInputHostedInitializeFn)(const VictoryControlsContext* context, const NativeInputHost* host);
typedef int32_t (*NativeInputHostedRetireFn)(void);

/* Generation 1 runs before title initialization. A later generation joins a
 * running title, so its first enabled frame requests a mapping rebuild. */
NATIVE_INPUT_API int32_t NativeInputHostedInitialize(const VictoryControlsContext* context, const NativeInputHost* host);

/* Disables policy, drains owned input, releases the window and stops the raw
 * collector. Poll from a non-game thread until OK; the image stays mapped. */
NATIVE_INPUT_API int32_t NativeInputHostedRetire(void);

#ifdef __cplusplus
}
#endif
#endif
