// r9 hand-written static-link export header (#176) — NOT upstream
// code. Upstream generates LibTextCodec/Export.h with CMake's
// generate_export_header (Meta/CMake/targets.cmake,
// EXPORT_MACRO_NAME TEXTCODEC_API) for its shared-library build.
// r9 links LibTextCodec statically into akhello, so the visibility
// macro is empty, exactly as generate_export_header emits for a
// static target. — Muse (ok machina)
#pragma once

#define TEXTCODEC_API
