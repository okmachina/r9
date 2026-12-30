/* SPDX-License-Identifier: MIT
 * r9 shim (#209): stands in for upstream CMake's
 * generate_export_header(LibGC EXPORT_MACRO_NAME GC_API
 * EXPORT_FILE_NAME "Export.h") output (see the vendored
 * ladybird/Libraries/LibGC/CMakeLists.txt) for a static LibGC, where
 * GC_API is empty. Not upstream code; the vendored LibGC
 * headers that include <LibGC/Export.h> are byte-identical
 * to the pin. Mirrors libcore_shim/LibCore/Export.h (#191). */
#pragma once
#define GC_API
