/* SPDX-License-Identifier: MIT
 * r9 shim (#214): stands in for upstream CMake's
 * generate_export_header output for a static LibCore, where
 * CORE_API is empty. Not upstream code. #191 carries the same
 * shim under libcore_shim/; deduplicate when it lands. */
#pragma once
#define CORE_API
