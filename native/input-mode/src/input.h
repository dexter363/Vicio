#pragma once

#include "settings.h"
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace controls::input {
struct Hook {
    size_t rva;
    void* detour;
    void** original;
    std::vector<uint8_t> prefix;
};
// Keep frontend work bounded while allowing the maintained hook manifest.
constexpr size_t max_hook_count = 32;
// End of the furthest title data the input hooks touch: the live root's source token.
constexpr size_t data_end = 0xab7b190 + 0x3848;
void initialize(uintptr_t base);
std::vector<Hook> hooks();
std::vector<size_t> native_calls();
std::vector<Hook> native_prefixes();
void request_disable() noexcept;
bool drained() noexcept;
// A generation loaded into a running title: its mappings exist, so policy
// changes rebuild them.
void resume_running_title() noexcept;
// Unclips and shows the cursor and removes this image's window subclass when
// it is still the outermost one.
void release_window() noexcept;
std::string status();
}
