/* SPDX-License-Identifier: MIT
 * r9 shim (#179): stands in for upstream CMake's
 * generate_export_header output for a static LibCore, where
 * CORE_API is empty. Not upstream code. */
#pragma once
#define CORE_API
