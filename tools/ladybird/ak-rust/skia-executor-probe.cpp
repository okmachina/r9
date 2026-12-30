// Actual upstream SkExecutor/SkSemaphore, restricted native profile.
// Nothing crosses the legacy AK C++ ABI except C integers and booleans.
#include "include/core/SkExecutor.h"
#include "include/private/base/SkSemaphore.h"
#include <cstdint>
#include <functional>

extern "C" bool r9_skia_executor_check()
{
    int value = 0;
    auto& executor = SkExecutor::GetDefault();
    executor.add([&] { value = 3; });
    executor.add([&] { value *= 7; }, 5);
    if (value != 21 || executor.discardAllPendingWork() != 0)
        return false;

    SkSemaphore semaphore(2);
    semaphore.wait();
    semaphore.wait();
    if (semaphore.try_wait())
        return false;
    semaphore.signal(3);
    // A weak CAS may fail spuriously. The real blocking-free wait takes
    // the other two tokens; test try_wait with a bounded retry.
    bool acquired = false;
    for (int i = 0; i < 32 && !acquired; ++i)
        acquired = semaphore.try_wait();
    if (!acquired)
        return false;
    semaphore.wait();
    semaphore.wait();
    return !semaphore.try_wait();
}

extern "C" void r9_skia_unsupported_runtime(uint32_t mode)
{
    switch (mode) {
    case 0: {
        SkSemaphore semaphore;
        semaphore.wait();
        break;
    }
    case 1:
        (void)SkExecutor::MakeFIFOThreadPool(1, false);
        break;
    case 2:
        (void)SkExecutor::MakeLIFOThreadPool(1, false);
        break;
    case 3:
        (void)SkExecutor::MakeMultiListFIFOThreadPool(2, 1, false);
        break;
    case 4:
        (void)SkExecutor::MakeMultiListLIFOThreadPool(2, 1, false);
        break;
    case 5: {
        // Genuine libc++ contract violation; custom verbose abort must
        // terminate, not return or call an unlinked host C++ library.
        std::function<void()> empty;
        empty();
        break;
    }
    }
}
