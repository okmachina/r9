/* SPDX-License-Identifier: MIT
 * r9 shim (#239): sys/mman.h subset for LibCore/AnonymousBuffer.cpp.
 * r9 has no mmap and no shared-memory segments yet, so mmap/munmap
 * fail with ENOSYS (see libcore_shim.cpp) instead of heap-faking a
 * mapping that would not be shared. Constants are the usual Linux
 * values, named only so upstream code compiles. */
#ifndef R9_LIBCORE_SHIM_SYS_MMAN_H
#define R9_LIBCORE_SHIM_SYS_MMAN_H
#include <stddef.h>
#include <sys/types.h>
#define PROT_NONE 0
#define PROT_READ 1
#define PROT_WRITE 2
#define PROT_EXEC 4
#define MAP_SHARED 1
#define MAP_PRIVATE 2
#define MAP_ANONYMOUS 0x20
#define MAP_FAILED ((void*)-1)
#ifdef __cplusplus
extern "C" {
#endif
void* mmap(void*, size_t, int, int, int, off_t);
int munmap(void*, size_t);
#ifdef __cplusplus
}
#endif
#endif
