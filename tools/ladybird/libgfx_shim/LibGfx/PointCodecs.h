/* SPDX-License-Identifier: MIT
 * r9 shim (#239): labelled ABSENCE, not a codec. Upstream
 * LibGfx/Point.h unconditionally includes this header, which
 * upstream generates with compile_ipc (LibGfx/CMakeLists.txt,
 * vendored for provenance) defining IPC::encode/decode for
 * Gfx::Point. That generation needs the LibIPC Encoder/Decoder
 * surface (Dot #216, then #235), which does not exist on r9 yet,
 * so no encode/decode is declared here and any use of the codec
 * fails to compile rather than silently using a hand-faked wire
 * format. Delete this shim when #235 lands the real generated
 * header. Nothing here is upstream code. */
#pragma once
