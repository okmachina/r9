// Native C FILE bridge for the actual pinned LLVM printf core. The
// C ABI's native streams are deliberately one-thread-per-process.
#include "src/stdio/printf_core/core_structs.h"
#include "src/stdio/printf_core/error_mapper.h"
#include "src/stdio/printf_core/printf_main.h"
#include "src/stdio/printf_core/writer.h"
#include "src/__support/arg_list.h"
#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdarg.h>

namespace {
int write_native(LIBC_NAMESPACE::cpp::string_view bytes, void* opaque) {
    auto* stream=static_cast<FILE*>(opaque);
    int saved_errno = errno;
    errno = 0;
    if (fwrite(bytes.data(), 1, bytes.size(), stream) != bytes.size())
        return -(errno ? errno : EIO);
    errno = saved_errno;
    return LIBC_NAMESPACE::printf_core::WRITE_OK;
}
}

extern "C" int vfprintf(FILE* stream, const char* fmt, va_list list) {
    using namespace LIBC_NAMESPACE;
    if (!stream) { errno=EINVAL; return -1; }
    internal::ArgList args(list);
    char buffer[1024];
    printf_core::FlushingBuffer write_buffer(buffer, sizeof(buffer), &write_native, stream);
    printf_core::Writer writer(write_buffer);
    auto result=printf_core::printf_main(&writer, fmt, args);
    if (!result.has_value()) {
        errno=printf_core::internal_error_to_errno(result.error());
        return -1;
    }
    int flush=write_buffer.flush_to_stream();
    if (flush != printf_core::WRITE_OK) {
        errno=printf_core::internal_error_to_errno(-flush);
        return -1;
    }
    if (result.value() > INT_MAX) {
        errno=EOVERFLOW;
        return -1;
    }
    return static_cast<int>(result.value());
}
extern "C" int fprintf(FILE* stream, const char* fmt, ...) {
    va_list args; va_start(args,fmt);
    int result=vfprintf(stream,fmt,args); va_end(args); return result;
}
extern "C" int printf(const char* fmt, ...) {
    va_list args; va_start(args,fmt);
    int result=vfprintf(stdout,fmt,args); va_end(args); return result;
}
