/* SPDX-License-Identifier: MIT
 * r9 shim (#184): sys/select.h subset so pinned upstream
 * LibCore/EventLoopImplementationUnix.cpp parses. It includes
 * this header but calls no select() — readiness is
 * Core::System::poll over the native waitread syscall
 * (libcore_shim.cpp), not select(2), and no fd_set surface is
 * offered for other code to mistake for a working select. */
#ifndef R9_LIBCORE_SHIM_SYS_SELECT_H
#define R9_LIBCORE_SHIM_SYS_SELECT_H
#include <sys/types.h>
#endif
