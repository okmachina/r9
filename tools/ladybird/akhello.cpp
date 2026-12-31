// Real upstream Ladybird AK on r9 (#166, epic #88, follow-up to
// #131): AK::Vector, AK::ErrorOr/TRY, AK::Optional, AK::StringView,
// AK::Checked and AK::Variant from the pinned okmachina/ladybird submodule in
// ladybird/ (BSD-2-Clause, unmodified), allocating through upstream
// AK/kmalloc.cpp onto r9's one shared native heap. Exact output is
// asserted in the aarch64 guest smoke (xtask) as /bin/akhello.
// The r9-side hook surface is ak_shim.cpp; what does not work yet
// is listed in provenance/GAPS.md.
// — Muse (ok machina)
#include <AK/Checked.h>
#include <AK/Error.h>
#include <AK/Optional.h>
#include <AK/Random.h>
#include <AK/Format.h>
#include <AK/String.h>
#include <AK/StringBuilder.h>
#include <AK/StringView.h>
#include <AK/Utf16FlyString.h>
#include <AK/Utf16StringBuilder.h>
#include <AK/Utf8View.h>
#include <AK/Variant.h>
#include <AK/Vector.h>
#include <LibCore/ElapsedTimer.h>
#include <LibCore/File.h>
#include <LibCore/System.h>
// LibCore EventLoop closure (#184): pinned upstream EventLoop /
// EventLoopImplementationUnix / ThreadEventQueue / EventReceiver /
// Timer / Notifier, polling through Core::System::poll over the
// native waitread syscall (libcore_shim.cpp). Read notifiers on
// pipes and /net files, timers and deferred invocation run;
// write notifiers, signals and process-exit handlers do not
// (provenance/GAPS.md).
#include <AK/RWLock.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Notifier.h>
#include <LibCore/Timer.h>
// LibThreading closure (#214, #309): upstream Thread/ThreadPOSIX
// and AK Mutex/ConditionVariable/Queue over the real pthread C ABI
// (RFMEM threads, kernel wordwait/wordwake). Threads really start;
// the proof below asserts mutex/cond/TLS/guard/join behaviour.
#include <AK/ConditionVariable.h>
#include <AK/Mutex.h>
#include <AK/MutexProtected.h>
#include <AK/Queue.h>
#include <AK/Time.h>
#include <LibThreading/Thread.h>
#include <LibThreading/ThreadPool.h>
#include <LibWeb/DOM/MutationType.h>
#include <LibWebCommon/CSS/PreferredColorScheme.h>
// LibWebCommon rendering prerequisites (#266): PixelUnits.h
// (CSSPixels fixed-point + DevicePixels + CSSPixel geometry over
// vendored LibGfx Point/Rect/Size; PixelUnitsCodecs.h is generated
// by the pinned compile_ipc step, declarations only here —
// PixelUnits.cpp and the generated codec implementations need the
// LibIPC Encoder/Decoder closure and are not linked in akhello)
// and CSS/SystemColor.cpp (real TU, canvas/selection colours over
// LibGfx Color + PreferredColorScheme). No layout, style
// computation, painting or rendering runs yet — provenance/GAPS.md.
#include <LibWebCommon/CSS/SystemColor.h>
#include <LibWebCommon/PixelUnits.h>
// LibWeb CSS Units (#270): generated/LibWeb/CSS/Units.h is a build
// product of the pinned upstream generator over vendored Units.json
// (CMakeLists.txt); LengthUnit + ratio/classification only, no
// Length TU, CSSOM or layout yet.
#include <LibWeb/CSS/Units.h>
// LibWeb CSS Keyword (#276): generated/LibWeb/CSS/Keyword.h is a
// build product of the pinned upstream generator over vendored
// Keywords.json (CMakeLists.txt); keyword table + name mapping
// only, no CSS parser, CSSOM or style computation yet.
#include <LibWeb/CSS/Keyword.h>
// LibWeb CSS PseudoElement (#281): generated LibWebCommon enum header
// + generated/LibWeb/CSS/PseudoElement.h are build products of the
// pinned upstream generator over vendored PseudoElements.json
// (CMakeLists.txt); pseudo-element name/category table only, no CSS
// parser, CSSOM or style computation yet.
#include <LibWeb/CSS/PseudoElement.h>
// LibWeb CSS TransformFunctions (#288): generated/LibWeb/CSS/
// TransformFunctions.h is a build product of the pinned upstream
// generator over vendored TransformFunctions.json (CMakeLists.txt);
// header-only TransformFunction enum, no CSS parser, CSSOM, style
// computation or transform application yet.
#include <LibWeb/CSS/TransformFunctions.h>
// LibWeb CSS PseudoClass (#290): generated/LibWeb/CSS/PseudoClass.h
// is a build product of the pinned upstream generator over vendored
// PseudoClasses.json (CMakeLists.txt); header-only PseudoClass enum,
// no CSS parser, CSSOM, selector matching or style computation yet.
#include <LibWeb/CSS/PseudoClass.h>
// LibWeb Forward-closure subset (#293): byte-identical vendored
// LibWebCommon/Forward.h + LibCompositing/Forward.h +
// LibWeb/CSS/StyleEngineIdentifiers.h + LibWeb/CSS/StyleRecordID.h
// — the compilable remainder of LibWeb/Forward.h's closure, which
// the generated DescriptorID.h includes. LibWeb/Forward.h itself
// and DescriptorID stay blocked on generated
// LibWeb/Bindings/Forward.h (full IDL bindings generation); see
// upstream/GAPS.md (#293). Forward declarations + distinct-numeric
// style IDs only, no CSS parser, CSSOM or style computation yet.
#include <LibCompositing/Forward.h>
#include <LibWeb/CSS/StyleEngineIdentifiers.h>
// LibWebCommon HTML AutoplayPolicy (#296): byte-identical vendored
// AutoplayPolicy.h/.cpp TU, the smallest remaining LibWebCommon TU
// whose closure (AK Optional/Types/Utf16View + generated
// LibWebCommon/Export.h) is already native. Name mapping only; no
// media element, autoplay decision or HTML parser consumes it yet.
#include <LibWebCommon/HTML/AutoplayPolicy.h>
#include <LibWeb/CSS/StyleRecordID.h>
#include <LibWebCommon/Forward.h>
#include <LibGC/Cell.h>
#include <LibGC/Member.h>
#include <LibGC/NanBoxedValue.h>
#include <LibGC/Ptr.h>
// LibGfx groundwork (#233): pinned upstream Color header closure
// (AK/Math.h + LibIPC/Forward.h declarations only) and the first
// LibGfx TU in the guest, RasterizerData.cpp. No Color.cpp (its
// IPC codec/to_string surface is linked separately in stdipc
// under #235), no Font/rendering — provenance/GAPS.md.
// LibGfx Bitmap closure (#239): Bitmap + Point/Rect/Size +
// LibCore/AnonymousBuffer TUs, byte-identical at the pin. IPC
// codec declarations are generated in this build (#235); the
// codec TUs and Color.cpp are exercised in stdipc. Shareable
// bitmaps fail closed ENOSYS (no anon_create/mmap).
#include <LibGfx/AffineTransform.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/Rect.h>
#include <LibGfx/Color.h>
#include <LibGfx/ColorFilterType.h>
#include <LibGfx/CompositingAndBlendingOperator.h>
#include <LibGfx/ExportFormat.h>
#include <LibGfx/Forward.h>
#include <LibGfx/FourCC.h>
#include <LibGfx/GradientInterpolation.h>
#include <LibGfx/InterpolationColorSpace.h>
#include <LibGfx/Matrix4x4.h>
#include <LibGfx/PixelRange.h>
#include <LibGfx/RasterizerData.h>
#include <LibGfx/ScalingMode.h>
#include <LibGfx/StrokeStyle.h>
#include <LibGfx/Vector3.h>
#include <LibGfx/WindingRule.h>

extern "C" void ladybird_gfx_rasterizer_data_destroy(void*);

#include <compare>
#include <errno.h>
#include <fcntl.h>
#include <limits>
#include <AK/Math.h>
#include <cmath>
#include <math.h>
#include <type_traits>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <pthread.h>
#include <sched.h>
#include <time.h>
#include <sys/stat.h>

// cabi secure-random entry (user/cabi/src/fd.rs, #c/random).
extern "C" int r9_secure_random(void*, size_t);

namespace {

[[noreturn]] void fail(char const* message)
{
    fputs("akhello: FAIL: ", stderr);
    fputs(message, stderr);
    fputc('\n', stderr);
    abort();
}

void expect(bool condition, char const* message)
{
    if (!condition)
        fail(message);
}

void print_line(char const* line)
{
    fputs(line, stdout);
    fputc('\n', stdout);
}


// --- Real-thread proof (#309) ---------------------------------------
// Two pthreads share a mutex-protected counter, ping-pong on a
// condition variable, keep distinct TLS (pthread key + errno), race
// a function-local static's __cxa_guard, and return join values. A
// third, detached thread reports through the same cond. Everything
// is checked in main after the joins; threads never print (C stdio
// is not thread-safe yet).
struct ThreadProof {
    pthread_mutex_t mutex = PTHREAD_MUTEX_INITIALIZER;
    pthread_cond_t cond = PTHREAD_COND_INITIALIZER;
    pthread_key_t key = 0;
    long counter = 0;
    int turn = 0; // ping-pong: thread i waits for turn == i
    int pings[2] = { 0, 0 };
    int detached_done = 0;
    pthread_t ids[2] = { 0, 0 };
    int tls_seen[2] = { 0, 0 };
    int errno_at_entry[2] = { -1, -1 };
    int errno_seen[2] = { 0, 0 };
    int guard_seen[2] = { 0, 0 };
};

int guard_init_count = 0;
int& guarded_value()
{
    static int value = (__atomic_add_fetch(&guard_init_count, 1, __ATOMIC_SEQ_CST), 42);
    return value;
}


struct ProofArg {
    ThreadProof* proof;
    int index;
};

void* proof_worker(void* raw)
{
    auto* arg = static_cast<ProofArg*>(raw);
    ThreadProof* proof = arg->proof;
    int index = arg->index;
    proof->ids[index] = pthread_self();
    // A new thread starts with errno 0, even on a reused slot.
    proof->errno_at_entry[index] = errno;
    // Distinct TLS: same key, different value per thread.
    pthread_setspecific(proof->key, reinterpret_cast<void*>(static_cast<uintptr_t>(index + 100)));
    // Distinct errno.
    errno = 1000 + index;
    // Raced guard static: initialized exactly once.
    proof->guard_seen[index] = guarded_value();
    for (int i = 0; i < 10000; ++i) {
        pthread_mutex_lock(&proof->mutex);
        ++proof->counter;
        pthread_mutex_unlock(&proof->mutex);
    }
    // Condvar ping-pong: 50 turns each, strictly alternating.
    for (int i = 0; i < 50; ++i) {
        pthread_mutex_lock(&proof->mutex);
        while (proof->turn != index)
            pthread_cond_wait(&proof->cond, &proof->mutex);
        ++proof->pings[index];
        proof->turn = 1 - index;
        pthread_cond_broadcast(&proof->cond);
        pthread_mutex_unlock(&proof->mutex);
    }
    proof->tls_seen[index] = static_cast<int>(reinterpret_cast<uintptr_t>(pthread_getspecific(proof->key)));
    proof->errno_seen[index] = errno;
    return reinterpret_cast<void*>(static_cast<uintptr_t>(index + 7));
}

void* proof_detached(void* raw)
{
    auto* proof = static_cast<ThreadProof*>(raw);
    pthread_mutex_lock(&proof->mutex);
    proof->detached_done = 1;
    pthread_cond_broadcast(&proof->cond);
    pthread_mutex_unlock(&proof->mutex);
    return nullptr;
}

// Slot-reuse probe (#309 review): a detached large-stack thread
// dirties its errno/key, then a joinable large-stack thread on
// the reused slot must start clean (errno 0, key NULL) and its
// heap stack must not be freed by a delayed reaper of the first.
struct ReuseProbe {
    ThreadProof* proof;
    int errno_at_entry;
    void* specific_at_entry;
};

void* reuse_detached(void* raw)
{
    auto* probe = static_cast<ReuseProbe*>(raw);
    errno = 777;
    pthread_setspecific(probe->proof->key, reinterpret_cast<void*>(static_cast<uintptr_t>(999)));
    pthread_mutex_lock(&probe->proof->mutex);
    probe->proof->detached_done = 1;
    pthread_cond_broadcast(&probe->proof->cond);
    pthread_mutex_unlock(&probe->proof->mutex);
    return nullptr;
}

void* reuse_joinable(void* raw)
{
    auto* probe = static_cast<ReuseProbe*>(raw);
    probe->errno_at_entry = errno;
    probe->specific_at_entry = pthread_getspecific(probe->proof->key);
    errno = 888;
    return reinterpret_cast<void*>(static_cast<uintptr_t>(123));
}

// Thread-name churn (#309 re-review): alternates a long name
// (truncated to 15 bytes) with a short one while main reads it
// back concurrently; every snapshot must be NUL-terminated
// within 15 bytes, never 16 nonzero bytes.
void* name_worker(void* raw)
{
    for (int i = 0; i < 2000; ++i) {
        pthread_setname_np(pthread_self(),
            i % 2 ? "a-very-long-thread-name" : "hi");
    }
    __atomic_store_n(static_cast<int*>(raw), 1, __ATOMIC_SEQ_CST);
    return nullptr;
}

// Monotonic timedwait signaller (#309): signals after a delay so
// the waiter's timedwait returns 0 well before its deadline.
struct TimedProbe {
    pthread_mutex_t* mutex;
    pthread_cond_t* cond;
    int* flag;
};

void* timed_signaller(void* raw)
{
    auto* probe = static_cast<TimedProbe*>(raw);
    usleep(20 * 1000);
    pthread_mutex_lock(probe->mutex);
    *probe->flag = 1;
    pthread_cond_signal(probe->cond);
    pthread_mutex_unlock(probe->mutex);
    return nullptr;
}

// Sum 1..=100 through a heap-grown AK::Vector, propagating
// allocation failure as AK::ErrorOr exactly as upstream code does.
AK::ErrorOr<int> vector_sum()
{
    AK::Vector<int> values;
    for (int i = 1; i <= 100; ++i)
        TRY(values.try_append(i));
    if (values.size() != 100 || values.capacity() < 100)
        return AK::Error::from_errno(EINVAL);
    int sum = 0;
    for (int value : values.span())
        sum += value;
    return sum;
}

AK::ErrorOr<int> always_fails()
{
    return AK::Error::from_errno(ENOMEM);
}

// Pinned upstream LibGC cell/pointer closure (#209): a derived
// GC::Cell with a GC::Member edge, exercised through upstream
// Ptr/Ref/Member and compressed/NanBoxedValue encoding. This is a
// stack probe object, NOT a heap cell: no LibGC heap, region or
// collector exists on r9 yet (libgc_shim/, provenance/GAPS.md).
class ProbeCell final : public GC::Cell {
public:
    explicit ProbeCell(int value)
        : m_value(value)
    {
    }

    virtual AK::StringView class_name() const override { return "ProbeCell"sv; }

    int value() const { return m_value; }
    GC::Member<ProbeCell> child;

private:
    int m_value;
};

struct ProbeValue : GC::NanBoxedValue {
    // Synthetic in-region offset, not a real cell address: no
    // heap region exists yet (#210), so nothing here is
    // dereferenced through as_cell()/extract_pointer().
    static ProbeValue cell_offset(FlatPtr offset)
    {
        ProbeValue value;
        value.m_value.encoded = GC::SHIFTED_IS_CELL_PATTERN | offset;
        return value;
    }

    static ProbeValue nan()
    {
        ProbeValue value;
        value.m_value.encoded = GC::CANON_NAN_BITS;
        return value;
    }
};

// Pinned upstream LibGfx RasterizerData (#233): a derived probe
// whose destructor count proves both destruction paths — the
// Rust-owned void* slot destroyed through the real
// RasterizerData.cpp TU (ladybird_gfx_rasterizer_data_destroy)
// and RasterizerDataSlot<T> (AK::call_once + OwnPtr). This is
// not a font, typeface or image frame; no rasterizer exists yet.
int probe_rasterizer_destroyed = 0;

struct ProbeRasterizerData final : Gfx::RasterizerData {
    explicit ProbeRasterizerData(int value)
        : value(value)
    {
    }

    ~ProbeRasterizerData() override { ++probe_rasterizer_destroyed; }

    int value;
};

} // namespace

// r9's entry convention (user/libc runtime): extern "C" void main,
// not upstream LibMain's int main — see provenance/GAPS.md.
extern "C" void main(int, char const* const*)
{
    auto sum = vector_sum();
    expect(!sum.is_error(), "vector_sum errored");
    expect(sum.value() == 5050, "AK::Vector sum != 5050");
    print_line("akhello: AK::Vector heap growth + ErrorOr/TRY ok");

    auto failed = always_fails();
    expect(failed.is_error(), "ErrorOr error path not taken");
    expect(failed.error().is_errno() && failed.error().code() == ENOMEM,
        "AK::Error errno round-trip");
    print_line("akhello: AK::Error errno ok");

    AK::Optional<int> maybe;
    expect(!maybe.has_value(), "empty Optional has value");
    maybe = 42;
    expect(maybe.has_value() && maybe.value() == 42, "Optional value");
    print_line("akhello: AK::Optional ok");

    AK::StringView view = "ladybird on r9"sv;
    expect(view.length() == 14, "StringView length");
    expect(view.substring_view(0, 8) == "ladybird"sv, "StringView substring");
    expect(view.substring_view(9) == "on r9"sv, "StringView tail");
    print_line("akhello: AK::StringView ok");

    AK::Checked<size_t> checked = static_cast<size_t>(-1);
    checked += 1;
    expect(checked.has_overflow(), "Checked overflow not detected");
    AK::Checked<int> fine = 40;
    fine += 2;
    expect(!fine.has_overflow() && fine.value() == 42, "Checked value");
    print_line("akhello: AK::Checked ok");

    AK::Variant<int, AK::StringView> variant = "ak"sv;
    expect(variant.has<AK::StringView>(), "Variant has<StringView>");
    expect(variant.get<AK::StringView>() == "ak"sv, "Variant get");
    variant = 7;
    expect(variant.has<int>() && variant.get<int>() == 7, "Variant reassign");
    print_line("akhello: AK::Variant ok");

    // Inline-capacity Vector: no heap allocation until it outgrows 4.
    AK::Vector<int, 4> small;
    for (int i = 0; i < 4; ++i)
        expect(!small.try_append(i).is_error(), "inline Vector append");
    expect(small.size() == 4 && small[3] == 3, "inline Vector contents");
    print_line("akhello: AK::Vector inline capacity ok");

    // AK::String closure (#170): real upstream String/StringBuilder/
    // ByteString/Utf8View over simdutf, generated AK/Debug.h.
    auto greeting = AK::String::from_utf8("ladybird"sv);
    expect(!greeting.is_error(), "String::from_utf8 errored");
    AK::StringBuilder builder;
    expect(!builder.try_append(greeting.value()).is_error(), "StringBuilder append String");
    expect(!builder.try_append(" on r9 (Plan 9)"sv).is_error(), "StringBuilder append view");
    auto built = builder.to_string();
    expect(!built.is_error(), "StringBuilder::to_string errored");
    expect(built.value() == "ladybird on r9 (Plan 9)"sv, "StringBuilder contents");
    expect(built.value().bytes_as_string_view().starts_with("ladybird"sv), "String starts_with");
    auto invalid = AK::String::from_utf8("\xff\xfe"sv);
    expect(invalid.is_error(), "String::from_utf8 accepted invalid UTF-8");
    AK::Utf8View utf8 = built.value().code_points();
    size_t code_points = 0;
    for (auto it = utf8.begin(); it != utf8.end(); ++it)
        ++code_points;
    expect(code_points == built.value().bytes_as_string_view().length(), "Utf8View code point count");
    print_line("akhello: AK::String + StringBuilder + Utf8View ok");

    // AK::Format closure (#170): formatted String through upstream
    // Format.cpp + zmij float formatting.
    auto formatted = AK::String::formatted("{} {} {:.2f}", "ladybird"sv, 42, 3.14159);
    expect(!formatted.is_error(), "String::formatted errored");
    expect(formatted.value() == "ladybird 42 3.14"sv, "String::formatted contents");
    print_line("akhello: AK::Format ok");

    // Dot's #169 review regressions: posix_memalign rejects
    // alignment 0 / below pointer size / overflow without touching
    // *memptr or errno, and a valid request returns aligned, usable
    // storage; partial_ordering::unordered compares false every way
    // against 0 (both directions) and equal to itself as a category,
    // while ordinary orderings keep their relations.
    void* sentinel = reinterpret_cast<void*>(static_cast<size_t>(0x1234));
    void* out_ptr = sentinel;
    errno = 0;
    expect(posix_memalign(&out_ptr, 0, 64) == EINVAL, "posix_memalign alignment 0");
    expect(out_ptr == sentinel && errno == 0, "posix_memalign failure side effects");
    expect(posix_memalign(&out_ptr, sizeof(void*) / 2, 64) == EINVAL, "posix_memalign small alignment");
    expect(posix_memalign(&out_ptr, 24, 64) == EINVAL, "posix_memalign non-power-of-two");
    expect(posix_memalign(&out_ptr, 64, static_cast<size_t>(-1)) == ENOMEM, "posix_memalign overflow");
    expect(out_ptr == sentinel && errno == 0, "posix_memalign overflow side effects");
    // Valid alignment, non-overflowing but impossible size: this
    // reaches aligned_alloc, which sets errno=ENOMEM on failure, so
    // it exercises posix_memalign's errno save/restore (the overflow
    // case above returns before the call). The nonzero sentinel
    // errno must survive and *memptr must stay untouched.
    errno = EINVAL;
    expect(posix_memalign(&out_ptr, 64, static_cast<size_t>(1) << 40) == ENOMEM, "posix_memalign impossible allocation");
    expect(out_ptr == sentinel && errno == EINVAL, "posix_memalign impossible allocation side effects");
    errno = 0;
    expect(posix_memalign(&out_ptr, 64, 100) == 0 && out_ptr != sentinel, "posix_memalign valid");
    expect(reinterpret_cast<size_t>(out_ptr) % 64 == 0, "posix_memalign alignment honoured");
    static_cast<char*>(out_ptr)[99] = 'x';
    expect(static_cast<char*>(out_ptr)[99] == 'x', "posix_memalign storage usable");
    free(out_ptr);
    auto unordered = std::partial_ordering::unordered;
    expect(!(unordered < 0) && !(unordered <= 0) && !(unordered > 0) && !(unordered >= 0)
            && !(unordered == 0) && (unordered != 0),
        "partial_ordering unordered vs 0");
    expect(!(0 < unordered) && !(0 <= unordered) && !(0 > unordered) && !(0 >= unordered)
            && !(0 == unordered) && (0 != unordered),
        "0 vs partial_ordering unordered");
    expect(unordered == std::partial_ordering::unordered, "partial_ordering category equality");
    expect(std::partial_ordering::less < 0 && std::partial_ordering::greater > 0
            && std::partial_ordering::equivalent == 0
            && std::partial_ordering::less != std::partial_ordering::greater,
        "partial_ordering ordinary relations");
    print_line("akhello: posix_memalign + partial_ordering regressions ok");

    // Dot/Codex #175 regressions: fly strings intern to one
    // identity across Latin-1/UTF-8/UTF-16 entry points (long
    // content, so heap storage), non-ASCII Latin-1 keeps its
    // metadata, the weak table drops back to baseline when the
    // last owner dies; getpid reads the native #c/pid; signed
    // numeric_limits are real bounds.
    {
        size_t baseline = AK::Utf16FlyString::number_of_utf16_fly_strings();
        {
            auto from_ascii = AK::Utf16FlyString::from_ascii_without_validation("abcdefghijk"sv);
            char16_t const units[] = u"abcdefghijk";
            auto from_utf16 = AK::Utf16FlyString::from_utf16(AK::Utf16View { units, 11 });
            auto from_utf8 = AK::Utf16FlyString::from_utf8("abcdefghijk"sv);
            expect(from_ascii == from_utf16 && from_ascii == from_utf8,
                "fly-string identity across encodings");
            expect(AK::Utf16FlyString::number_of_utf16_fly_strings() == baseline + 1,
                "fly-string table holds one entry");
            // Long Latin-1 with U+00E9: same identity via UTF-8
            // (c3 a9) and UTF-16, and the view must not claim ASCII.
            auto latin1 = AK::Utf16FlyString::from_utf16(
                AK::Utf16View::from_latin1({ reinterpret_cast<unsigned char const*>("caf\xe9-abcdefgh"), 13 }, false));
            auto latin1_utf8 = AK::Utf16FlyString::from_utf8("caf\xc3\xa9-abcdefgh"sv);
            expect(latin1 == latin1_utf8, "fly-string Latin-1 identity");
            expect(!latin1.view().is_ascii(), "fly-string Latin-1 marked ASCII");
            auto round_trip = latin1.view().to_utf8();
            expect(!round_trip.is_error()
                    && round_trip.value() == "caf\xc3\xa9-abcdefgh"sv,
                "fly-string Latin-1 to_utf8");
        }
        expect(AK::Utf16FlyString::number_of_utf16_fly_strings() == baseline,
            "fly-string table not weak (leaks entries)");
        // Short ASCII content in heap storage (builder trimmed
        // from "a" + U+0100 down to "a") must normalize to the
        // inline identity, not intern its heap pointer.
        AK::Utf16StringBuilder builder;
        builder.append_ascii('a');
        builder.append_code_unit(u'\u0100');
        builder.trim(1);
        auto trimmed = builder.to_string();
        expect(trimmed.has_long_storage(), "trimmed string lost heap storage (regression setup)");
        AK::Utf16FlyString from_trimmed { trimmed };
        expect(from_trimmed == AK::Utf16FlyString::from_ascii_without_validation("a"sv),
            "fly-string short ASCII identity split");
        expect(AK::Utf16FlyString::number_of_utf16_fly_strings() == baseline,
            "fly-string short ASCII entered table");
    }
    {
        // mktime normalization (AK %j ordinal dates): January
        // tm_mday = ordinal day must come back as the real
        // month/day, crossing months and the leap day.
        struct tm tm {};
        tm.tm_year = 2024 - 1900;
        tm.tm_mon = 0;
        tm.tm_mday = 366; // leap year: 31 Dec 2024, a Tuesday
        expect(mktime(&tm) != -1, "mktime ordinal 366 failed");
        expect(tm.tm_year == 2024 - 1900 && tm.tm_mon == 11 && tm.tm_mday == 31
                && tm.tm_yday == 365 && tm.tm_wday == 2,
            "mktime ordinal 366 not normalized");
        tm = {};
        tm.tm_year = 2024 - 1900;
        tm.tm_mday = 60; // leap year: 29 Feb
        expect(mktime(&tm) != -1 && tm.tm_mon == 1 && tm.tm_mday == 29,
            "mktime ordinal 60 leap not normalized");
        tm = {};
        tm.tm_year = 2023 - 1900;
        tm.tm_mday = 60; // non-leap: 1 Mar
        expect(mktime(&tm) != -1 && tm.tm_mon == 2 && tm.tm_mday == 1,
            "mktime ordinal 60 non-leap not normalized");
    }
    {
        int pid = getpid();
        expect(pid > 0, "getpid not positive");
        FILE* f = fopen("#c/pid", "r");
        expect(f != nullptr, "open #c/pid");
        char buf[32] = {};
        size_t n = fread(buf, 1, sizeof(buf) - 1, f);
        fclose(f);
        long parsed = 0;
        bool any = false;
        for (size_t i = 0; i < n; ++i) {
            if (buf[i] >= '0' && buf[i] <= '9') {
                parsed = parsed * 10 + (buf[i] - '0');
                any = true;
            }
        }
        expect(any && parsed == pid, "getpid disagrees with #c/pid");
    }
    expect(std::numeric_limits<int>::max() == 2147483647
            && std::numeric_limits<int>::min() == -2147483647 - 1
            && std::numeric_limits<long long>::max() > 0
            && std::numeric_limits<short>::max() == 32767
            && std::numeric_limits<signed char>::min() == -128,
        "signed numeric_limits bounds");
    {
        // printf subset fails closed (Dot #175): unsupported
        // conversions/lengths/precision return -1/EINVAL and
        // NUL-terminate, instead of emitting literally and
        // desynchronizing the va_list ("%n %s" would read the
        // int* as the char*). Supported forms keep working,
        // including the %.*s precision bound.
        char buf[64];
        int n_written = -1;
        errno = 0;
        expect(snprintf(buf, sizeof(buf), "%n %s", &n_written, "x") == -1 && errno == EINVAL
                && buf[0] == '\0' && n_written == -1,
            "printf %n not fail-closed");
        errno = 0;
        expect(snprintf(buf, sizeof(buf), "%ls %s", L"x", "y") == -1 && errno == EINVAL && buf[0] == '\0',
            "printf %ls not fail-closed");
        errno = 0;
        expect(snprintf(buf, sizeof(buf), "ab%f", 1.5) == -1 && errno == EINVAL
                && buf[0] == 'a' && buf[1] == 'b' && buf[2] == '\0',
            "printf %f not fail-closed");
        expect(snprintf(buf, sizeof(buf), "%.3d", 7) == -1 && errno == EINVAL,
            "printf integer precision not fail-closed");
        expect(snprintf(buf, sizeof(buf), "%hd", 7) == -1 && errno == EINVAL,
            "printf %hd not fail-closed");
        expect(snprintf(buf, sizeof(buf), "trailing %") == -1 && errno == EINVAL,
            "printf trailing % not fail-closed");
        char three[3] = { 'a', 'b', 'c' };
        expect(snprintf(buf, sizeof(buf), "%*d", 1000001, 7) == -1 && errno == EINVAL,
            "printf * width cap not enforced");
        expect(snprintf(buf, sizeof(buf), "%.*s", 1000001, "x") == -1 && errno == EINVAL,
            "printf * precision cap not enforced");
        // Failed stream: fprintf to a read-only stream must
        // return negative, not claim success (fputc EOF).
        FILE* read_only = fopen("#c/pid", "r");
        expect(read_only != nullptr, "open #c/pid for printf failure regression");
        errno = 0;
        expect(fprintf(read_only, "x%d", 7) < 0 && errno != 0,
            "printf failed stream claimed success");
        fclose(read_only);
        expect(snprintf(buf, sizeof(buf), "%.3s %+d % d %02x", three, 5, 5, 0xab) == 12
                && buf[0] == 'a' && buf[2] == 'c' && buf[4] == '+' && buf[7] == ' ' && buf[11] == 'b',
            "printf supported forms broken");
    }
    print_line("akhello: fly-string + getpid + limits + mktime + printf regressions ok");

    // AK::fill_with_random over #c/random (#174/#201). The
    // ordinary smoke boot is unseeded by design and entropy
    // fails closed there; the entropy-smoke lane boots seeded.
    // Probe availability through cabi first (calling
    // fill_with_random unseeded would abort, as it should):
    // unseeded, assert the refusal; seeded, two fills are
    // neither all-zero nor equal (equality of two honest
    // 32-byte fills is a 2^-256 event, not a flake). xtask
    // expects the line matching the lane.
    {
        u8 probe[32] = {};
        if (r9_secure_random(probe, sizeof(probe)) != 0) {
            print_line("akhello: AK::fill_with_random unavailable unseeded (fail closed) ok");
        } else {
            u8 first[32] = {};
            u8 second[32] = {};
            AK::fill_with_random({ first, sizeof(first) });
            AK::fill_with_random({ second, sizeof(second) });
            bool any_nonzero = false;
            bool differ = false;
            for (size_t i = 0; i < sizeof(first); ++i) {
                any_nonzero |= first[i] != 0;
                differ |= first[i] != second[i];
            }
            expect(any_nonzero && differ, "fill_with_random predictable or empty");
            print_line("akhello: AK::fill_with_random #c/random ok");
        }
    }

    // LibCore closure (#179): pinned upstream Core::File/Handle/
    // ElapsedTimer over r9-cabi's Plan 9 fd surface. The writable
    // regular tree in the guest is /env (#e): /bin is the
    // read-only boot tree, where create is refused. A fixed name
    // is used, removed first: File::create_temporary is honestly
    // unsupported until r9 has an entropy device (#174, its
    // get_random aborts fail-closed) and an atomic
    // create-exclusive primitive (MustBeNew is ENOSYS, asserted
    // below), so no predictable name generator stands in for it.
    {
        auto timer = Core::ElapsedTimer::start_new();
        expect(timer.is_valid(), "ElapsedTimer not valid");
        expect(!Core::System::sleep_ms(20).is_error(), "System::sleep_ms errored");
        expect(timer.elapsed_milliseconds() >= 1, "ElapsedTimer did not advance");
        print_line("akhello: LibCore ElapsedTimer + sleep_ms ok");

        constexpr auto path = "/env/akhello-libcore"sv;
        (void)remove("/env/akhello-libcore");
        auto opened = Core::File::open(path, Core::File::OpenMode::ReadWrite);
        expect(!opened.is_error(), "File::open create errored");
        auto& file = *opened.value();
        expect(file.is_open(), "created File not open");
        constexpr auto payload = "ladybird on r9\nsecond line\n"sv;
        expect(!file.write_until_depleted(payload).is_error(),
            "File write_until_depleted errored");
        auto tell = file.tell();
        expect(!tell.is_error() && tell.value() == payload.length(),
            "File tell after write");
        auto stat = file.stat();
        expect(!stat.is_error()
                && stat.value().st_size == static_cast<off_t>(payload.length())
                && S_ISREG(stat.value().st_mode),
            "File stat size/mode");
        auto seeked = file.seek(0, AK::SeekMode::SetPosition);
        expect(!seeked.is_error() && seeked.value() == 0, "File seek to start");
        u8 buffer[64] = {};
        auto read = file.read_some({ buffer, sizeof(buffer) });
        expect(!read.is_error() && AK::StringView { read.value() } == payload,
            "File read_some contents");
        // Upstream sets is_eof only on a zero-byte read: reading
        // the last bytes does not itself report EOF.
        expect(!file.is_eof(), "File is_eof before empty read");
        auto eof_read = file.read_some({ buffer, sizeof(buffer) });
        expect(!eof_read.is_error() && eof_read.value().is_empty(),
            "File read_some at EOF not empty");
        expect(file.is_eof(), "File is_eof after empty read");
        print_line("akhello: LibCore File write/read/seek/stat ok");

        // Append through a reopened File (O_APPEND is the
        // kernel's OAPPEND channel flag; Plan 9 has no append
        // mode of its own), then buffered line
        // reads. Truncate goes through fwstat's length field,
        // which #e does not implement: it must fail honestly
        // (ENOSYS) and leave the contents alone, asserted below
        // with the other unsupported semantics.
        file.close();
        auto appended = Core::File::open(path,
            Core::File::OpenMode::Write | Core::File::OpenMode::Append);
        expect(!appended.is_error(), "File open append errored");
        expect(!appended.value()->write_until_depleted("third\n"sv).is_error(),
            "File append write errored");
        appended.value()->close();
        auto reopened = Core::File::open(path, Core::File::OpenMode::ReadWrite);
        expect(!reopened.is_error(), "File reopen errored");
        auto contents = reopened.value()->read_until_eof();
        expect(!contents.is_error()
                && AK::StringView { contents.value().bytes() }
                    == "ladybird on r9\nsecond line\nthird\n"sv,
            "File read_until_eof after append");
        expect(!reopened.value()->seek(0, AK::SeekMode::SetPosition).is_error(),
            "File seek after append");
        auto buffered = Core::InputBufferedFile::create(move(reopened.value()));
        expect(!buffered.is_error(), "InputBufferedFile::create errored");
        u8 line_buffer[64] = {};
        auto line = buffered.value()->read_line({ line_buffer, sizeof(line_buffer) });
        expect(!line.is_error() && line.value() == "ladybird on r9"sv,
            "InputBufferedFile read_line");
        buffered.value()->close();
        print_line("akhello: LibCore File append/buffered ok");

        // Unsupported semantics fail honestly and touch nothing:
        // MustBeNew (with Truncate, the combination that used to
        // truncate an existing file before reporting EEXIST) is
        // ENOSYS and the sentinel contents survive; MustBeNew on
        // a missing name creates nothing; truncate on #e is
        // ENOSYS. No atomic create-exclusive primitive exists
        // yet, and a stat-then-create race is not a substitute.
        auto must_be_new = Core::File::open(path,
            Core::File::OpenMode::Write | Core::File::OpenMode::MustBeNew
                | Core::File::OpenMode::Truncate);
        expect(must_be_new.is_error() && must_be_new.error().code() == ENOSYS,
            "File MustBeNew|Truncate not ENOSYS");
        auto sentinel = Core::File::open(path, Core::File::OpenMode::Read);
        expect(!sentinel.is_error(), "File reopen after MustBeNew errored");
        auto sentinel_contents = sentinel.value()->read_until_eof();
        expect(!sentinel_contents.is_error()
                && AK::StringView { sentinel_contents.value().bytes() }
                    == "ladybird on r9\nsecond line\nthird\n"sv,
            "MustBeNew refusal damaged existing file");
        sentinel.value()->close();
        constexpr auto missing_path = "/env/akhello-libcore-missing"sv;
        (void)remove("/env/akhello-libcore-missing");
        auto must_be_new_missing = Core::File::open(missing_path,
            Core::File::OpenMode::ReadWrite | Core::File::OpenMode::MustBeNew);
        expect(must_be_new_missing.is_error()
                && must_be_new_missing.error().code() == ENOSYS,
            "File MustBeNew on missing not ENOSYS");
        auto still_missing = Core::File::open(missing_path,
            Core::File::OpenMode::Read);
        expect(still_missing.is_error()
                && still_missing.error().code() == ENOENT,
            "MustBeNew refusal created the file");
        auto truncating = Core::File::open(path, Core::File::OpenMode::ReadWrite);
        expect(!truncating.is_error(), "File reopen for truncate errored");
        auto truncate_result = truncating.value()->truncate(15);
        expect(truncate_result.is_error()
                && truncate_result.error().code() == ENOSYS,
            "File truncate on #e not ENOSYS");
        truncating.value()->close();
        // A read-only File must not truncate at all: cabi
        // proves writable access from kernel #d metadata
        // before fwstat, so this is EBADF (not the tree's
        // ENOSYS) and the contents survive whole. On a
        // mounted length-changing tree the same gate is
        // what stops the destructive fwstat.
        auto readonly = Core::File::open(path, Core::File::OpenMode::Read);
        expect(!readonly.is_error(), "File reopen readonly for truncate errored");
        auto readonly_truncate = readonly.value()->truncate(0);
        expect(readonly_truncate.is_error()
                && readonly_truncate.error().code() == EBADF,
            "File readonly truncate not EBADF");
        auto readonly_contents = readonly.value()->read_until_eof();
        expect(!readonly_contents.is_error()
                && AK::StringView { readonly_contents.value().bytes() }
                    == "ladybird on r9\nsecond line\nthird\n"sv,
            "File readonly truncate damaged contents");
        readonly.value()->close();
        expect(remove("/env/akhello-libcore") == 0, "remove LibCore file");
        print_line("akhello: LibCore MustBeNew + truncate honestly unsupported ok");

        // open_regular_file_or_directory walks components through
        // System::openat/fstatat (path-joining shim; Plan 9 has no
        // fd-relative open), and its final open carries
        // O_NONBLOCK, honoured for the regular boot tree.
        // /bin/akhello is this very binary.
        auto self = Core::File::open_regular_file_or_directory("/bin/akhello"sv);
        expect(!self.is_error(), "open_regular_file_or_directory errored");
        u8 magic[4] = {};
        auto magic_read = self.value()->read_some({ magic, sizeof(magic) });
        expect(!magic_read.is_error() && magic_read.value().size() == 4
                && magic[0] == 0x7f && magic[1] == 'E' && magic[2] == 'L'
                && magic[3] == 'F',
            "open_regular_file_or_directory ELF magic");
        auto missing = Core::File::open("/bin/akhello-no-such-file"sv,
            Core::File::OpenMode::Read);
        expect(missing.is_error() && missing.error().code() == ENOENT,
            "File open missing is ENOENT");
        print_line("akhello: LibCore open_regular_file_or_directory ok");
    }

    // Pinned upstream LibGC (#209): Cell/Ptr/Ref/Member,
    // compressed-pointer and NanBoxedValue encoding, all
    // upstream header code. Pre-region state is asserted, not
    // assumed: base 0 and a null card table mean no heap region
    // has been reserved. A Member round-trip over a real object
    // is therefore NOT attempted: compressed pointers are 32-bit
    // offsets into the 32 GiB region, r9 guest stack addresses
    // are outside any such region (first CI run proved the
    // truncation), and Member assignment is the write barrier
    // into the null card table: unsupported, never called
    // here, and undefined behaviour until the real table
    // exists. Both wait for Dot's #210. What
    // runs here is the real Ptr/Ref/Cell surface plus upstream
    // encoding arithmetic at a synthetic in-region offset
    // (above the low guard), never dereferenced.
    {
        expect(GC::heap_region_base() == 0 && js_heap_region_base == 0,
            "LibGC heap region base not pre-region 0");
        expect(gc_card_table == nullptr, "LibGC card table not null pre-region");
        expect(GC::HEAP_REGION_SIZE == 32ull * 1024 * 1024 * 1024,
            "LibGC heap region size");
        expect(GC::compress(nullptr) == 0 && GC::decompress(0) == 0,
            "LibGC compressed null round-trip");

        ProbeCell child { 2 };
        ProbeCell parent { 40 };
        expect(parent.class_name() == "ProbeCell"sv, "LibGC Cell class_name");
        expect(parent.cell_kind() == GC::CellKind::Other, "LibGC Cell kind");
        expect(parent.state() == GC::Cell::State::Live, "LibGC Cell state");
        expect(!parent.child && parent.child == nullptr,
            "LibGC Member edge null pre-region");

        GC::Ptr<ProbeCell> null_ptr;
        expect(!null_ptr && null_ptr == nullptr, "LibGC Ptr null");
        GC::Ptr<ProbeCell> parent_ptr { parent };
        GC::Ref<ProbeCell> child_ref { child };
        expect(parent_ptr && parent_ptr->value() == 40, "LibGC Ptr deref");
        expect(child_ref->value() == 2, "LibGC Ref deref");
        GC::Ptr<GC::Cell> parent_as_cell { parent_ptr };
        expect(parent_as_cell.ptr() == static_cast<GC::Cell*>(&parent),
            "LibGC Ptr derived-to-Cell conversion");
        expect(parent_ptr != child_ref, "LibGC Ptr inequality");

        GC::Member<ProbeCell> empty_member;
        expect(!empty_member && empty_member == nullptr
                && empty_member.compressed() == 0,
            "LibGC Member null");

        // Upstream compressed-pointer arithmetic at a synthetic
        // in-region offset: above the 4 GiB low guard, 8-aligned,
        // decoded against an explicit 32 GiB-aligned base via
        // decompress_nonnull's base parameter. No memory at that
        // address is touched; no region is claimed to exist.
        constexpr FlatPtr synthetic_base = GC::HEAP_REGION_SIZE * 4;
        constexpr FlatPtr synthetic_offset
            = GC::HEAP_REGION_LOW_GUARD_SIZE + 8 * 12345;
        constexpr u32 synthetic_compressed
            = static_cast<u32>(synthetic_offset >> GC::COMPRESSED_POINTER_SHIFT);
        expect(synthetic_compressed >= GC::MIN_COMPRESSED_CELL_POINTER,
            "LibGC synthetic offset below low guard");
        expect(GC::decompress_nonnull(synthetic_compressed, synthetic_base)
                == synthetic_base + synthetic_offset,
            "LibGC decompress_nonnull synthetic round-trip");
        expect(GC::IdentityHashState::offset == 8
                && GC::IdentityHashState::hashed == 1
                && GC::IdentityHashState::moved == 2,
            "LibGC identity hash state layout");

        // NanBoxedValue cell tagging at the same synthetic
        // offset, through upstream constants and helpers.
        auto boxed = ProbeValue::cell_offset(synthetic_offset);
        expect(boxed.is_cell() && !boxed.is_nan(), "LibGC NanBoxedValue is_cell");
        expect(GC::NanBoxedValue::extract_pointer_bits(
                   GC::SHIFTED_IS_CELL_PATTERN | synthetic_offset)
                == synthetic_offset,
            "LibGC NanBoxedValue extract synthetic offset");
        auto nan = ProbeValue::nan();
        expect(nan.is_nan() && !nan.is_cell(), "LibGC NanBoxedValue NaN");
    }
    print_line("akhello: LibGC Cell/Ptr/Member/NanBoxedValue ok (pre-region, no heap/collector yet)");

    // First real LibWeb TU (#222): vendored upstream
    // DOM/MutationType.cpp, compiled against the generated
    // LibWeb/Export.h (CMake GenerateExportHeader, as upstream).
    // The three mutation-type names are upstream's own fly-string
    // literals; characterData is long enough to take the interned
    // heap path, so identity must match a fresh intern of the same
    // content. This is not DOM: no node, document or parser runs.
    {
        using namespace Web::DOM::MutationType;
        expect(attributes == "attributes"sv, "MutationType::attributes wrong");
        expect(characterData == "characterData"sv, "MutationType::characterData wrong");
        expect(childList == "childList"sv, "MutationType::childList wrong");
        expect(attributes != characterData && characterData != childList
                && attributes != childList,
            "MutationType names not distinct");
        expect(characterData
                == AK::Utf16FlyString::from_ascii_without_validation("characterData"sv),
            "MutationType::characterData not interned identity");
    }
    print_line("akhello: LibWeb DOM MutationType fly strings ok (generated Export.h, no DOM)");

    // First LibWebCommon TU (#228): vendored upstream
    // CSS/PreferredColorScheme.cpp, compiled against the generated
    // LibWebCommon/Export.h (CMake GenerateExportHeader with
    // WEBCOMMON_API, as upstream). Upstream recognises only
    // light/dark (ASCII case-insensitive); everything else,
    // including "auto" itself and the empty string, maps to Auto.
    // This is not CSSOM: no stylesheet, media query or user
    // preference plumbing runs.
    {
        using Web::CSS::PreferredColorScheme;
        expect(Web::CSS::preferred_color_scheme_from_string(u"light"sv)
                == PreferredColorScheme::Light,
            "PreferredColorScheme light wrong");
        expect(Web::CSS::preferred_color_scheme_from_string(u"DARK"sv)
                == PreferredColorScheme::Dark,
            "PreferredColorScheme DARK not case-insensitive");
        expect(Web::CSS::preferred_color_scheme_from_string(u"auto"sv)
                == PreferredColorScheme::Auto,
            "PreferredColorScheme auto wrong");
        expect(Web::CSS::preferred_color_scheme_from_string(u"sepia"sv)
                == PreferredColorScheme::Auto,
            "PreferredColorScheme unknown not Auto");
        expect(Web::CSS::preferred_color_scheme_from_string(u""sv)
                == PreferredColorScheme::Auto,
            "PreferredColorScheme empty not Auto");
        expect(Web::CSS::preferred_color_scheme_to_utf16_fly_string(
                   PreferredColorScheme::Light)
                == "light"sv,
            "PreferredColorScheme to-string light wrong");
        expect(Web::CSS::preferred_color_scheme_to_utf16_fly_string(
                   PreferredColorScheme::Dark)
                == "dark"sv,
            "PreferredColorScheme to-string dark wrong");
        expect(Web::CSS::preferred_color_scheme_to_utf16_fly_string(
                   PreferredColorScheme::Auto)
                == "auto"sv,
            "PreferredColorScheme to-string auto wrong");
        expect(Web::CSS::preferred_color_scheme_from_string(
                   Web::CSS::preferred_color_scheme_to_utf16_fly_string(
                       PreferredColorScheme::Dark)
                       .view())
                == PreferredColorScheme::Dark,
            "PreferredColorScheme round-trip wrong");
    }
    print_line("akhello: LibWebCommon PreferredColorScheme ok (generated Export.h, no CSSOM)");

    // LibWebCommon PixelUnits + SystemColor (#266): pinned upstream
    // CSSPixels (1/64 fixed-point) / DevicePixels arithmetic and
    // the SystemColor TU. Exact upstream values, including
    // saturation, tie-to-even multiplication rounding and the
    // selection-colour blend loop. This is not layout or painting:
    // no box, style or pixel is produced.
    {
        using Web::CSSPixels;
        using Web::DevicePixels;
        expect(CSSPixels(3).raw_value() == 192 && CSSPixels(3).to_int() == 3
                && CSSPixels::smallest_positive_value().to_double() == 1.0 / 64,
            "CSSPixels fixed-point scale wrong");
        expect(CSSPixels::nearest_value_for(1.5).raw_value() == 96
                && CSSPixels::nearest_value_for(-1.5).raw_value() == -96
                && CSSPixels::floored_value_for(1.99).raw_value() == 127
                && CSSPixels::truncated_value_for(-1.99).raw_value() == -127,
            "CSSPixels float rounding wrong");
        expect(CSSPixels(100000000).might_be_saturated()
                && CSSPixels(100000000) == CSSPixels::max()
                && CSSPixels(-100000000) == CSSPixels::min()
                && CSSPixels::max() + CSSPixels(1) == CSSPixels::max()
                && CSSPixels::min() - CSSPixels(1) == CSSPixels::min(),
            "CSSPixels saturation wrong");
        expect(CSSPixels(3) * CSSPixels(2) == CSSPixels(6)
                && CSSPixels::nearest_value_for(1.5) * CSSPixels(2) == CSSPixels(3)
                && CSSPixels::from_raw(1) * CSSPixels::from_raw(32)
                    == CSSPixels::from_raw(0)
                && CSSPixels::from_raw(3) * CSSPixels::from_raw(32)
                    == CSSPixels::from_raw(2),
            "CSSPixels multiplication rounding wrong");
        expect(CSSPixels(CSSPixels(1) / CSSPixels(3)).raw_value() == 21
                && (CSSPixels(10) / CSSPixels(4)).to_double() == 2.5
                && CSSPixels(10).scaled(1.5f) == CSSPixels(15),
            "CSSPixels fraction/scale wrong");
        expect(floor(CSSPixels::nearest_value_for(1.5)) == CSSPixels(1)
                && ceil(CSSPixels::nearest_value_for(1.5)) == CSSPixels(2)
                && floor(CSSPixels::nearest_value_for(-1.5)) == CSSPixels(-2)
                && ceil(CSSPixels::nearest_value_for(-1.5)) == CSSPixels(-1)
                && round(CSSPixels::nearest_value_for(1.5)) == CSSPixels(2)
                && round(CSSPixels::nearest_value_for(-1.5)) == CSSPixels(-2),
            "CSSPixels floor/ceil/round wrong");
        Web::CSSPixelRect rect { CSSPixels::nearest_value_for(1.5),
            CSSPixels::nearest_value_for(2.4), CSSPixels::nearest_value_for(3.6),
            CSSPixels::nearest_value_for(4.5) };
        auto rounded = rect.to_rounded<CSSPixels>();
        expect(rounded.x() == CSSPixels(2) && rounded.y() == CSSPixels(2)
                && rounded.width() == CSSPixels(4)
                && rounded.height() == CSSPixels(5),
            "CSSPixelRect to_rounded wrong");
        expect(square_distance_between(Web::CSSPixelPoint { CSSPixels(0), CSSPixels(0) },
                   Web::CSSPixelPoint { CSSPixels(3), CSSPixels(4) })
                == CSSPixels(25),
            "CSSPixelPoint square_distance_between wrong");
        expect(DevicePixels(7) + DevicePixels(2) == DevicePixels(9)
                && DevicePixels(7) * 3 == DevicePixels(21)
                && DevicePixels(7) > 6 && DevicePixels(7) == 7,
            "DevicePixels arithmetic wrong");
        Web::DevicePixelRect device_rect { DevicePixels(1), DevicePixels(2),
            DevicePixels(4), DevicePixels(3) };
        expect(device_rect.width() == DevicePixels(4)
                && device_rect.height() == DevicePixels(3)
                && device_rect.right() == DevicePixels(5)
                && device_rect.bottom() == DevicePixels(5),
            "DevicePixelRect geometry wrong");
        auto formatted = AK::String::formatted("{:.2f}",
            CSSPixels::nearest_value_for(1.5));
        expect(!formatted.is_error() && formatted.value() == "1.50"sv,
            "CSSPixels AK::Format wrong");
        // Traits hashes the fixed-point raw value: CSSPixels(3) is
        // raw 192 (3 << 6), so it must hash/equate exactly like
        // from_raw(192) and like Traits<int> on 192, not like 3.
        expect(AK::Traits<CSSPixels>::hash(CSSPixels(3))
                == AK::Traits<int>::hash(192)
                && AK::Traits<CSSPixels>::hash(CSSPixels::from_raw(192))
                == AK::Traits<int>::hash(192)
                && AK::Traits<CSSPixels>::equals(CSSPixels(3),
                    CSSPixels::from_raw(192))
                && !AK::Traits<CSSPixels>::equals(CSSPixels(3),
                    CSSPixels(4)),
            "CSSPixels Traits hash wrong");

        using Web::CSS::PreferredColorScheme;
        namespace SystemColor = Web::CSS::SystemColor;
        expect(SystemColor::canvas(PreferredColorScheme::Light) == Gfx::Color(255, 255, 255)
                && SystemColor::canvas(PreferredColorScheme::Dark) == Gfx::Color(28, 28, 30)
                && SystemColor::canvas(PreferredColorScheme::Auto) == Gfx::Color(255, 255, 255),
            "SystemColor canvas wrong");
        expect(SystemColor::canvas_text(PreferredColorScheme::Light) == Gfx::Color(0, 0, 0)
                && SystemColor::canvas_text(PreferredColorScheme::Dark)
                    == Gfx::Color(255, 255, 255),
            "SystemColor canvas_text wrong");
        expect(SystemColor::inactive_highlight(PreferredColorScheme::Light)
                == Gfx::Color(0xd4, 0xd4, 0xd4)
                && SystemColor::inactive_highlight(PreferredColorScheme::Dark)
                    == Gfx::Color(0x60, 0x60, 0x60),
            "SystemColor inactive_highlight wrong");
        expect(SystemColor::transform_selection_background_color(
                   Gfx::Color(10, 20, 30, 128), PreferredColorScheme::Light)
                == Gfx::Color(10, 20, 30, 128),
            "SystemColor selection translucent passthrough wrong");
        expect(SystemColor::transform_selection_background_color(
                   Gfx::Color(10, 20, 30), PreferredColorScheme::Dark)
                == Gfx::Color(10, 20, 30, 204),
            "SystemColor selection dark wrong");
        expect(SystemColor::transform_selection_background_color(
                   Gfx::Color(255, 255, 255), PreferredColorScheme::Light)
                == Gfx::Color(255, 255, 255, 153),
            "SystemColor selection light white wrong");
        expect(SystemColor::transform_selection_background_color(
                   Gfx::Color(128, 128, 128), PreferredColorScheme::Light)
                == Gfx::Color(43, 43, 43, 153),
            "SystemColor selection light grey wrong");
        expect(SystemColor::transform_selection_background_color(
                   Gfx::Color(0, 0, 0), PreferredColorScheme::Light)
                == Gfx::Color(0, 0, 0, 204),
            "SystemColor selection light black wrong");
    }
    print_line("akhello: LibWebCommon PixelUnits + SystemColor ok (no layout/painting yet)");
    // LibWeb CSS Units (#270): generated Units.cpp from the pinned
    // generator + Units.json. Absolute ratios are the CSS canonical
    // px conversions (1in = 96px, 1pc = 16px, 1pt = 4/3px,
    // 1cm = 96/2.54px, 1mm = 96/25.4px, 1Q = 96/101.6px); the
    // classification switches must partition font/container/
    // viewport-relative units exactly as generated. This is not
    // style computation: no Length, parser, CSSOM or layout runs,
    // and ratio_between_units on a non-absolute unit is upstream
    // VERIFY_NOT_REACHED, so it is not exercised here.
    {
        using Web::CSS::LengthUnit;
        auto near = [](double got, double want) {
            return fabs(got - want) <= 1e-12 * (1.0 + fabs(want));
        };
        expect(Web::CSS::to_string(LengthUnit::Px) == "px"sv, "Units to_string px wrong");
        expect(Web::CSS::to_string(LengthUnit::Q) == "Q"sv, "Units to_string Q wrong");
        expect(Web::CSS::to_string(LengthUnit::Rem) == "rem"sv, "Units to_string rem wrong");
        expect(Web::CSS::to_string(LengthUnit::Cqmin) == "cqmin"sv, "Units to_string cqmin wrong");
        expect(Web::CSS::to_string(LengthUnit::Dvmax) == "dvmax"sv, "Units to_string dvmax wrong");
        expect(near(Web::CSS::ratio_between_units(LengthUnit::Px, LengthUnit::Px), 1.0),
            "Units ratio px/px wrong");
        expect(near(Web::CSS::ratio_between_units(LengthUnit::In, LengthUnit::Px), 96.0),
            "Units ratio in/px wrong");
        expect(near(Web::CSS::ratio_between_units(LengthUnit::Pc, LengthUnit::Px), 16.0),
            "Units ratio pc/px wrong");
        expect(near(Web::CSS::ratio_between_units(LengthUnit::Pt, LengthUnit::Px), 4.0 / 3.0),
            "Units ratio pt/px wrong");
        expect(near(Web::CSS::ratio_between_units(LengthUnit::Cm, LengthUnit::Px), 96.0 / 2.54),
            "Units ratio cm/px wrong");
        expect(near(Web::CSS::ratio_between_units(LengthUnit::Mm, LengthUnit::Px), 96.0 / 25.4),
            "Units ratio mm/px wrong");
        expect(near(Web::CSS::ratio_between_units(LengthUnit::Q, LengthUnit::Px), 96.0 / 101.6),
            "Units ratio Q/px wrong");
        expect(near(Web::CSS::ratio_between_units(LengthUnit::In, LengthUnit::Cm), 2.54),
            "Units ratio in/cm wrong");
        expect(near(Web::CSS::ratio_between_units(LengthUnit::Mm, LengthUnit::Cm), 0.1),
            "Units ratio mm/cm wrong");
        expect(Web::CSS::is_absolute(LengthUnit::Px) && Web::CSS::is_absolute(LengthUnit::In)
                && Web::CSS::is_absolute(LengthUnit::Q) && !Web::CSS::is_absolute(LengthUnit::Em)
                && !Web::CSS::is_absolute(LengthUnit::Vw) && !Web::CSS::is_absolute(LengthUnit::Cqw),
            "Units is_absolute wrong");
        expect(Web::CSS::is_font_relative(LengthUnit::Em) && Web::CSS::is_font_relative(LengthUnit::Rem)
                && Web::CSS::is_font_relative(LengthUnit::Lh) && !Web::CSS::is_font_relative(LengthUnit::Px)
                && !Web::CSS::is_font_relative(LengthUnit::Vh),
            "Units is_font_relative wrong");
        expect(Web::CSS::is_container_relative(LengthUnit::Cqw)
                && Web::CSS::is_container_relative(LengthUnit::Cqmin)
                && !Web::CSS::is_container_relative(LengthUnit::Vw)
                && !Web::CSS::is_container_relative(LengthUnit::Em),
            "Units is_container_relative wrong");
        expect(Web::CSS::is_viewport_relative(LengthUnit::Vw) && Web::CSS::is_viewport_relative(LengthUnit::Dvh)
                && Web::CSS::is_viewport_relative(LengthUnit::Svmax)
                && Web::CSS::is_viewport_relative(LengthUnit::Lvmin)
                && !Web::CSS::is_viewport_relative(LengthUnit::Cqw)
                && !Web::CSS::is_viewport_relative(LengthUnit::Px),
            "Units is_viewport_relative wrong");
    }
    print_line("akhello: LibWeb CSS Units ok (generated Units.h/cpp, no Length/CSSOM/layout)");
    // LibWeb CSS Keyword (#276): generated Keyword.cpp from the
    // pinned generator + Keywords.json (780 keywords at the pin).
    // Name lookup is ASCII case-insensitive in both StringView and
    // Utf16View forms, unknown/empty names yield no keyword, and
    // the reverse mappings (StringView + Utf16FlyString) round-trip,
    // including vendor-prefixed and digit-bearing names. This is
    // not style computation: no CSS parser, CSSOM or layout runs,
    // and Keyword::Invalid stringifies to upstream's placeholder.
    {
        using Web::CSS::Keyword;
        expect(Web::CSS::keyword_from_string("auto"sv) == Keyword::Auto,
            "Keyword from_string auto wrong");
        expect(Web::CSS::keyword_from_string("AUTO"sv) == Keyword::Auto,
            "Keyword from_string AUTO not case-insensitive");
        expect(Web::CSS::keyword_from_string("-webkit-flex"sv) == Keyword::WebkitFlex,
            "Keyword from_string -webkit-flex wrong");
        expect(Web::CSS::keyword_from_string("a98-rgb"sv) == Keyword::A98Rgb,
            "Keyword from_string a98-rgb wrong");
        expect(Web::CSS::keyword_from_string("revert-layer"sv) == Keyword::RevertLayer,
            "Keyword from_string revert-layer wrong");
        expect(Web::CSS::keyword_from_string("zoom-in"sv) == Keyword::ZoomIn,
            "Keyword from_string zoom-in wrong");
        expect(!Web::CSS::keyword_from_string("not-a-keyword-xyz"sv).has_value(),
            "Keyword from_string unknown must be empty");
        expect(!Web::CSS::keyword_from_string(""sv).has_value(),
            "Keyword from_string empty must be empty");
        static constexpr char16_t inherit_units[] = u"inherit";
        expect(Web::CSS::keyword_from_string(AK::Utf16View { inherit_units, 7 }) == Keyword::Inherit,
            "Keyword from_string Utf16View inherit wrong");
        static constexpr char16_t block_units[] = u"BLOCK";
        expect(Web::CSS::keyword_from_string(AK::Utf16View { block_units, 5 }) == Keyword::Block,
            "Keyword from_string Utf16View BLOCK not case-insensitive");
        expect(Web::CSS::string_from_keyword(Keyword::Auto) == "auto"sv,
            "Keyword string_from_keyword auto wrong");
        expect(Web::CSS::string_from_keyword(Keyword::NegativeInfinity) == "-infinity"sv,
            "Keyword string_from_keyword -infinity wrong");
        expect(Web::CSS::string_from_keyword(Keyword::None) == "none"sv,
            "Keyword string_from_keyword none wrong");
        expect(Web::CSS::string_from_keyword(Keyword::Invalid) == "(invalid CSS::Keyword)"sv,
            "Keyword string_from_keyword Invalid wrong");
        expect(Web::CSS::utf16_fly_string_from_keyword(Keyword::Block) == "block"sv,
            "Keyword utf16_fly_string_from_keyword block wrong");
        expect(Web::CSS::keyword_from_string(
                   Web::CSS::utf16_fly_string_from_keyword(Keyword::WebkitFlex).view())
                == Keyword::WebkitFlex,
            "Keyword fly-string round-trip wrong");
        expect(Web::CSS::is_css_wide_keyword("inherit"sv)
                && Web::CSS::is_css_wide_keyword("REVERT-LAYER"sv)
                && !Web::CSS::is_css_wide_keyword("auto"sv),
            "Keyword is_css_wide_keyword StringView wrong");
        expect(Web::CSS::is_css_wide_keyword(AK::Utf16View { inherit_units, 7 })
                && !Web::CSS::is_css_wide_keyword(AK::Utf16View { block_units, 5 }),
            "Keyword is_css_wide_keyword Utf16View wrong");
        expect(Web::CSS::is_css_wide_keyword(Keyword::Unset)
                && Web::CSS::is_css_wide_keyword(Keyword::Initial)
                && !Web::CSS::is_css_wide_keyword(Keyword::Auto)
                && !Web::CSS::is_css_wide_keyword(Keyword::Invalid),
            "Keyword is_css_wide_keyword Keyword wrong");
    }
    print_line("akhello: LibWeb CSS Keyword ok (generated Keyword.h/cpp, no parser/CSSOM/layout)");
    // LibWeb CSS PseudoElement (#281): generated PseudoElement.cpp
    // plus the generated LibWebCommon enum header, from the pinned
    // generator + PseudoElements.json (35 entries at the pin, 8 of
    // them aliases the generator skips, leaving 27 known
    // pseudo-elements). Names round-trip across the synthetic,
    // element-reference and functional categories the generator
    // orders the enum by; the category range helpers and
    // is_highlight_pseudo_element are asserted on both sides. This
    // is not style computation: no CSS parser, CSSOM or layout
    // runs, and pseudo_element_name(KnownPseudoElementCount /
    // UnknownWebKit) is upstream VERIFY_NOT_REACHED, not exercised.
    {
        using Web::CSS::PseudoElement;
        expect(static_cast<int>(PseudoElement::KnownPseudoElementCount) == 27,
            "PseudoElement known count wrong");
        expect(Web::CSS::first_synthetic_pseudo_element == PseudoElement::After
                && Web::CSS::last_synthetic_pseudo_element == PseudoElement::ViewTransition
                && Web::CSS::first_element_reference_pseudo_element == PseudoElement::WebkitColorSwatchWrapper
                && Web::CSS::last_element_reference_pseudo_element == PseudoElement::SliderTrack,
            "PseudoElement category bounds wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::After) == "after"sv,
            "PseudoElement name after wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::FirstLetter) == "first-letter"sv,
            "PseudoElement name first-letter wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::Selection) == "selection"sv,
            "PseudoElement name selection wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::WebkitSearchCancelButton) == "-webkit-search-cancel-button"sv,
            "PseudoElement name -webkit-search-cancel-button wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::Placeholder) == "placeholder"sv,
            "PseudoElement name placeholder wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::SliderThumb) == "slider-thumb"sv,
            "PseudoElement name slider-thumb wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::Highlight) == "highlight"sv,
            "PseudoElement name highlight wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::Part) == "part"sv,
            "PseudoElement name part wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::Slotted) == "slotted"sv,
            "PseudoElement name slotted wrong");
        expect(Web::CSS::pseudo_element_name(PseudoElement::ViewTransitionOld) == "view-transition-old"sv,
            "PseudoElement name view-transition-old wrong");
        expect(Web::CSS::is_synthetic_pseudo_element(PseudoElement::After)
                && Web::CSS::is_synthetic_pseudo_element(PseudoElement::ViewTransition)
                && !Web::CSS::is_synthetic_pseudo_element(PseudoElement::Placeholder)
                && !Web::CSS::is_synthetic_pseudo_element(PseudoElement::Highlight),
            "PseudoElement is_synthetic wrong");
        expect(Web::CSS::is_element_reference_pseudo_element(PseudoElement::WebkitColorSwatchWrapper)
                && Web::CSS::is_element_reference_pseudo_element(PseudoElement::Placeholder)
                && Web::CSS::is_element_reference_pseudo_element(PseudoElement::SliderTrack)
                && !Web::CSS::is_element_reference_pseudo_element(PseudoElement::After)
                && !Web::CSS::is_element_reference_pseudo_element(PseudoElement::Part)
                && !Web::CSS::is_element_reference_pseudo_element(PseudoElement::Slotted),
            "PseudoElement is_element_reference wrong");
        expect(Web::CSS::is_highlight_pseudo_element(PseudoElement::Highlight)
                && Web::CSS::is_highlight_pseudo_element(PseudoElement::Selection)
                && Web::CSS::is_highlight_pseudo_element(PseudoElement::SpellingError)
                && Web::CSS::is_highlight_pseudo_element(PseudoElement::SearchText)
                && !Web::CSS::is_highlight_pseudo_element(PseudoElement::After)
                && !Web::CSS::is_highlight_pseudo_element(PseudoElement::Placeholder)
                && !Web::CSS::is_highlight_pseudo_element(PseudoElement::Part),
            "PseudoElement is_highlight wrong");
    }
    print_line("akhello: LibWeb CSS PseudoElement ok (generated PseudoElement.h/cpp, no parser/CSSOM/layout)");
    // LibWeb CSS TransformFunctions (#288): generated header-only
    // TransformFunction enum from the pinned generator +
    // TransformFunctions.json (21 entries at the pin, in JSON
    // order). Every enumerator is asserted at its ordinal, which
    // also pins the generator's first-letter title-casing of the
    // camelCase names (matrix3d -> Matrix3d, translateX ->
    // TranslateX, rotate3d -> Rotate3d). This is not transform
    // support: the JSON parameter metadata is not generated into
    // C++ upstream, and no CSS parser, CSSOM, style computation,
    // layout or transform application runs.
    {
        using Web::CSS::TransformFunction;
        TransformFunction const in_order[] = {
            TransformFunction::Matrix,      TransformFunction::Matrix3d,
            TransformFunction::Perspective, TransformFunction::Translate,
            TransformFunction::Translate3d, TransformFunction::TranslateX,
            TransformFunction::TranslateY,  TransformFunction::TranslateZ,
            TransformFunction::Scale,       TransformFunction::Scale3d,
            TransformFunction::ScaleX,      TransformFunction::ScaleY,
            TransformFunction::ScaleZ,      TransformFunction::Rotate,
            TransformFunction::Rotate3d,    TransformFunction::RotateX,
            TransformFunction::RotateY,     TransformFunction::RotateZ,
            TransformFunction::Skew,        TransformFunction::SkewX,
            TransformFunction::SkewY,
        };
        expect(sizeof(in_order) / sizeof(in_order[0]) == 21,
            "TransformFunction count wrong");
        for (int i = 0; i < 21; ++i)
            expect(static_cast<int>(in_order[i]) == i,
                "TransformFunction ordinal order wrong");
        expect(TransformFunction::Matrix != TransformFunction::Matrix3d
                && TransformFunction::Translate != TransformFunction::Translate3d
                && TransformFunction::Rotate != TransformFunction::Rotate3d
                && TransformFunction::SkewX != TransformFunction::SkewY,
            "TransformFunction enumerators not distinct");
    }
    print_line("akhello: LibWeb CSS TransformFunctions ok (generated TransformFunctions.h, no parser/CSSOM/layout)");
    // LibWeb CSS PseudoClass (#290): generated header-only
    // PseudoClass enum from the pinned generator +
    // PseudoClasses.json (75 JSON entries at the pin; the generator
    // skips the 3 legacy aliases -webkit-any-link/-webkit-autofill/
    // -webkit-full-screen, leaving 72 enumerators in JSON order plus
    // a trailing __Count). Every enumerator is asserted at its
    // ordinal, which also pins the alias skip (Active is 2, not 5)
    // and utils.py title_casify on the vendor-prefixed/hyphenated
    // names (-libweb-html-document -> LibwebHtmlDocument,
    // picture-in-picture -> PictureInPicture). This is not selector
    // support: the JSON argument/style-engine-state metadata is not
    // generated into C++ upstream, and no CSS parser, CSSOM,
    // selector matching, style computation or layout runs.
    {
        using Web::CSS::PseudoClass;
        PseudoClass const in_order[] = {
            PseudoClass::LibwebHtmlDocument, PseudoClass::LibwebListBox,
            PseudoClass::Active,             PseudoClass::AnyLink,
            PseudoClass::Autofill,           PseudoClass::Buffering,
            PseudoClass::Checked,            PseudoClass::Current,
            PseudoClass::Default,            PseudoClass::Defined,
            PseudoClass::Dir,                PseudoClass::Disabled,
            PseudoClass::Empty,              PseudoClass::Enabled,
            PseudoClass::EvenLessGoodValue,  PseudoClass::FirstChild,
            PseudoClass::FirstOfType,        PseudoClass::Focus,
            PseudoClass::FocusVisible,       PseudoClass::FocusWithin,
            PseudoClass::Fullscreen,         PseudoClass::Has,
            PseudoClass::Heading,            PseudoClass::HighValue,
            PseudoClass::Host,               PseudoClass::HostContext,
            PseudoClass::Hover,              PseudoClass::InRange,
            PseudoClass::Indeterminate,      PseudoClass::Invalid,
            PseudoClass::Is,                 PseudoClass::Lang,
            PseudoClass::LastChild,          PseudoClass::LastOfType,
            PseudoClass::Link,               PseudoClass::LocalLink,
            PseudoClass::LowValue,           PseudoClass::Modal,
            PseudoClass::Muted,              PseudoClass::Not,
            PseudoClass::NthChild,           PseudoClass::NthLastChild,
            PseudoClass::NthLastOfType,      PseudoClass::NthOfType,
            PseudoClass::OnlyChild,          PseudoClass::OnlyOfType,
            PseudoClass::Open,               PseudoClass::OptimalValue,
            PseudoClass::Optional,           PseudoClass::OutOfRange,
            PseudoClass::PopoverOpen,        PseudoClass::Paused,
            PseudoClass::PictureInPicture,   PseudoClass::PlaceholderShown,
            PseudoClass::Playing,            PseudoClass::ReadOnly,
            PseudoClass::ReadWrite,          PseudoClass::Required,
            PseudoClass::Root,               PseudoClass::Scope,
            PseudoClass::Seeking,            PseudoClass::Stalled,
            PseudoClass::State,              PseudoClass::SuboptimalValue,
            PseudoClass::Target,             PseudoClass::Unchecked,
            PseudoClass::UserInvalid,        PseudoClass::UserValid,
            PseudoClass::Valid,              PseudoClass::Visited,
            PseudoClass::VolumeLocked,       PseudoClass::Where,
        };
        expect(sizeof(in_order) / sizeof(in_order[0]) == 72,
            "PseudoClass count wrong");
        for (int i = 0; i < 72; ++i)
            expect(static_cast<int>(in_order[i]) == i,
                "PseudoClass ordinal order wrong");
        expect(static_cast<int>(PseudoClass::__Count) == 72,
            "PseudoClass __Count wrong");
        expect(PseudoClass::Active != PseudoClass::AnyLink
                && PseudoClass::Focus != PseudoClass::FocusVisible
                && PseudoClass::Host != PseudoClass::HostContext
                && PseudoClass::NthChild != PseudoClass::NthLastChild
                && PseudoClass::ReadOnly != PseudoClass::ReadWrite
                && PseudoClass::UserInvalid != PseudoClass::UserValid,
            "PseudoClass enumerators not distinct");
    }
    print_line("akhello: LibWeb CSS PseudoClass ok (generated PseudoClass.h, no parser/CSSOM/layout)");
    // LibWeb Forward-closure subset (#293): the distinct-numeric
    // style IDs are real types with real behaviour — StyleNodeID's
    // top bit marks text nodes (style_node_is_text), TreeScopeID and
    // Web::UniqueNodeID increment, all of them compare and cast to
    // their underlying type, and the zero ID is falsy via operator!.
    // The forward-declared enums keep their pinned underlying types.
    // The IPC encode/decode declarations in LibWebCommon/Forward.h
    // are declarations only: not called, not stubbed. This is not
    // DescriptorID (still blocked on generated
    // LibWeb/Bindings/Forward.h) and no CSS parser, CSSOM, style
    // computation or layout runs.
    {
        using namespace Web::CSS;
        static_assert(sizeof(StyleNodeID) == sizeof(u32)
            && sizeof(StyleAtomID) == sizeof(u32)
            && sizeof(StyleEngineRuleID) == sizeof(u32)
            && sizeof(SheetID) == sizeof(u32)
            && sizeof(TreeScopeID) == sizeof(u32)
            && sizeof(StyleRecordID) == sizeof(u64)
            && sizeof(Web::UniqueNodeID) == sizeof(i64));
        static_assert(__is_same(__underlying_type(Web::ScrollGesturePhase), u8)
            && __is_same(__underlying_type(Web::WheelDeltaPrecision), u8)
            && __is_same(__underlying_type(Web::Bindings::NavigationType), u8)
            && __is_same(__underlying_type(Web::Bindings::RequestCredentials), u8)
            && __is_same(__underlying_type(Web::Bindings::WorkerType), u8)
            && __is_same(__underlying_type(Web::HTML::SandboxingFlagSet), u32)
            && __is_same(__underlying_type(Compositing::FontSmoothing), u8)
            && __is_same(__underlying_type(Compositing::PictureInPictureControl), u8));
        expect(text_style_node_bit == (1u << 31), "text_style_node_bit wrong");
        expect(!style_node_is_text(StyleNodeID { 0 })
                && !style_node_is_text(StyleNodeID { 42 })
                && style_node_is_text(StyleNodeID { text_style_node_bit })
                && style_node_is_text(StyleNodeID { text_style_node_bit | 42u }),
            "style_node_is_text wrong");
        expect(!StyleNodeID { 0 } && !!StyleNodeID { 1 }
                && !StyleRecordID { 0 } && !!StyleRecordID { 1 },
            "distinct-numeric CastToBool wrong");
        expect(static_cast<u32>(StyleAtomID { 7 }) == 7
                && static_cast<u32>(StyleEngineRuleID { 8 }) == 8
                && static_cast<u32>(SheetID { 9 }) == 9
                && static_cast<u64>(StyleRecordID { 10 }) == 10,
            "distinct-numeric CastToUnderlying wrong");
        expect(StyleNodeID { 1 } < StyleNodeID { 2 }
                && SheetID { 2 } > SheetID { 1 }
                && StyleAtomID { 3 } == StyleAtomID { 3 }
                && StyleAtomID { 3 } != StyleAtomID { 4 },
            "distinct-numeric Comparison wrong");
        TreeScopeID scope { 41 };
        expect(scope++.value() == 41 && scope.value() == 42
                && (++scope).value() == 43 && scope--.value() == 43
                && scope.value() == 42,
            "TreeScopeID Increment wrong");
        Web::UniqueNodeID node { 100 };
        expect((++node).value() == 101 && node > Web::UniqueNodeID { 100 }
                && static_cast<i64>(node) == 101,
            "UniqueNodeID Increment/Comparison wrong");
    }
    print_line("akhello: LibWeb Forward-closure subset ok (StyleEngineIdentifiers/StyleRecordID, no DescriptorID/parser/CSSOM/layout)");
    // LibWebCommon HTML AutoplayPolicy (#296): the real vendored TU
    // round-trips all three policy names. Upstream matching is exact
    // (no ASCII case folding, unlike PreferredColorScheme), so
    // unknown, empty and case-mismatched names yield no policy.
    // autoplay_policy_to_string on an out-of-range value is upstream
    // VERIFY_NOT_REACHED (abort); not exercised. No media element,
    // autoplay decision, HTML parser or rendering runs.
    {
        using Web::HTML::AutoplayPolicy;
        static_assert(__is_same(__underlying_type(AutoplayPolicy), u8)
            && static_cast<u8>(AutoplayPolicy::AllowAudioAndVideo) == 0
            && static_cast<u8>(AutoplayPolicy::BlockAudio) == 1
            && static_cast<u8>(AutoplayPolicy::BlockAudioAndVideo) == 2);
        expect(Web::HTML::autoplay_policy_from_string(u"allow-audio-and-video"sv)
                == AutoplayPolicy::AllowAudioAndVideo,
            "AutoplayPolicy from_string allow-audio-and-video wrong");
        expect(Web::HTML::autoplay_policy_from_string(u"block-audio"sv)
                == AutoplayPolicy::BlockAudio,
            "AutoplayPolicy from_string block-audio wrong");
        expect(Web::HTML::autoplay_policy_from_string(u"block-audio-and-video"sv)
                == AutoplayPolicy::BlockAudioAndVideo,
            "AutoplayPolicy from_string block-audio-and-video wrong");
        expect(Web::HTML::autoplay_policy_to_string(AutoplayPolicy::AllowAudioAndVideo)
                == u"allow-audio-and-video"sv,
            "AutoplayPolicy to_string AllowAudioAndVideo wrong");
        expect(Web::HTML::autoplay_policy_to_string(AutoplayPolicy::BlockAudio)
                == u"block-audio"sv,
            "AutoplayPolicy to_string BlockAudio wrong");
        expect(Web::HTML::autoplay_policy_to_string(AutoplayPolicy::BlockAudioAndVideo)
                == u"block-audio-and-video"sv,
            "AutoplayPolicy to_string BlockAudioAndVideo wrong");
        // Round-trip through the real TU in both directions.
        for (auto policy : { AutoplayPolicy::AllowAudioAndVideo,
                 AutoplayPolicy::BlockAudio,
                 AutoplayPolicy::BlockAudioAndVideo }) {
            expect(Web::HTML::autoplay_policy_from_string(
                       Web::HTML::autoplay_policy_to_string(policy))
                    == policy,
                "AutoplayPolicy round-trip wrong");
        }
        expect(!Web::HTML::autoplay_policy_from_string(u"allow"sv).has_value()
                && !Web::HTML::autoplay_policy_from_string(u""sv).has_value()
                && !Web::HTML::autoplay_policy_from_string(u"Block-Audio"sv).has_value()
                && !Web::HTML::autoplay_policy_from_string(u"block-audio "sv).has_value(),
            "AutoplayPolicy from_string accepted an unknown name");
    }
    print_line("akhello: LibWebCommon HTML AutoplayPolicy ok (real TU, no media/autoplay decision yet)");

    {
        // LibThreading (#214): upstream AK::Mutex (errorcheck) —
        // lock/try_lock/unlock through upstream MutexPOSIX.cpp.
        AK::Mutex mutex;
        expect(mutex.try_lock(), "Mutex try_lock on free mutex failed");
        expect(!mutex.try_lock(), "Mutex try_lock on held errorcheck mutex succeeded");
        mutex.unlock();
        {
            AK::MutexLocker locker(mutex);
            expect(!mutex.try_lock(), "Mutex try_lock under MutexLocker succeeded");
        }
        expect(mutex.try_lock(), "Mutex not released by MutexLocker");
        mutex.unlock();

        // RecursiveMutex: nested lock/try_lock, released only at 0.
        AK::RecursiveMutex recursive;
        recursive.lock();
        recursive.lock();
        expect(recursive.try_lock(), "RecursiveMutex nested try_lock failed");
        recursive.unlock();
        recursive.unlock();
        recursive.unlock();
        expect(recursive.try_lock(), "RecursiveMutex not free after balanced unlocks");
        recursive.unlock();

        // MutexProtected + Queue: the ThreadPool work-queue shape,
        // single-threaded.
        AK::MutexProtected<AK::Queue<int>> work;
        work.with_locked([](AK::Queue<int>& queue) {
            queue.enqueue(11);
            queue.enqueue(22);
            queue.enqueue(33);
        });
        int total = 0;
        work.with_locked([&](AK::Queue<int>& queue) {
            expect(queue.size() == 3, "Queue size wrong");
            while (!queue.is_empty())
                total += queue.dequeue();
        });
        expect(total == 66, "Queue dequeue order/total wrong");

        // ConditionVariable: signal/broadcast with no waiters are
        // no-ops; wait_for honours its deadline and times out
        // (nobody can signal single-threaded), mutex reacquired.
        AK::Mutex cond_mutex;
        AK::ConditionVariable condition(cond_mutex);
        condition.signal();
        condition.broadcast();
        cond_mutex.lock();
        auto before = AK::MonotonicTime::now();
        bool signalled = condition.wait_for(AK::Duration::from_milliseconds(20));
        auto elapsed = AK::MonotonicTime::now() - before;
        expect(!signalled, "ConditionVariable wait_for claimed a signal");
        expect(elapsed >= AK::Duration::from_milliseconds(20),
            "ConditionVariable wait_for returned before its deadline");
        expect(!cond_mutex.try_lock(), "ConditionVariable wait_for lost the mutex");
        cond_mutex.unlock();

        // Dot/Codex #217 regression, raw pthread surface: a default
        // cond selects CLOCK_REALTIME, which r9's clock_gettime
        // cannot read yet (ENOSYS, no RTC). timedwait must return
        // that ENOSYS — not ETIMEDOUT for a deadline far in the
        // future — with the mutex reacquired at its full recursive
        // count and the caller's errno untouched. MONOTONIC must
        // not be silently substituted for the default clock.
        {
            pthread_condattr_t attr;
            expect(pthread_condattr_init(&attr) == 0, "condattr_init failed");
            clockid_t attr_clock = -1;
            expect(pthread_condattr_getclock(&attr, &attr_clock) == 0
                    && attr_clock == CLOCK_REALTIME,
                "default condattr clock is not CLOCK_REALTIME");
            expect(pthread_condattr_setclock(&attr, 999) == EINVAL,
                "condattr_setclock accepted an unsupported clock");
            expect(pthread_condattr_getclock(&attr, &attr_clock) == 0
                    && attr_clock == CLOCK_REALTIME,
                "failed condattr_setclock changed the clock");
            expect(pthread_condattr_destroy(&attr) == 0, "condattr_destroy failed");

            pthread_mutexattr_t mutex_attr;
            expect(pthread_mutexattr_init(&mutex_attr) == 0, "mutexattr_init failed");
            expect(pthread_mutexattr_settype(&mutex_attr, PTHREAD_MUTEX_RECURSIVE) == 0,
                "mutexattr_settype recursive failed");
            pthread_mutex_t raw_mutex;
            expect(pthread_mutex_init(&raw_mutex, &mutex_attr) == 0, "raw mutex_init failed");
            expect(pthread_mutexattr_destroy(&mutex_attr) == 0, "mutexattr_destroy failed");
            pthread_cond_t default_cond;
            expect(pthread_cond_init(&default_cond, nullptr) == 0, "default cond_init failed");
            expect(pthread_mutex_lock(&raw_mutex) == 0
                    && pthread_mutex_lock(&raw_mutex) == 0,
                "raw recursive mutex lock failed");
            struct timespec far_future { 4102444800L, 0 }; // 2100-01-01
            errno = EAGAIN;
            expect(pthread_cond_timedwait(&default_cond, &raw_mutex, &far_future) == ENOSYS,
                "default cond timedwait did not propagate clock ENOSYS");
            expect(errno == EAGAIN, "cond timedwait clobbered caller errno");
            // Still held at count 2: one unlock leaves it locked,
            // so destroy must refuse with EBUSY.
            expect(pthread_mutex_unlock(&raw_mutex) == 0, "raw mutex unlock after ENOSYS failed");
            expect(pthread_mutex_destroy(&raw_mutex) == EBUSY,
                "default cond timedwait lost the recursive count");
            expect(pthread_mutex_unlock(&raw_mutex) == 0, "raw mutex final unlock failed");
            expect(pthread_mutex_destroy(&raw_mutex) == 0, "raw mutex_destroy failed");
            expect(pthread_cond_destroy(&default_cond) == 0, "default cond_destroy failed");
        }
        // Raw monotonic cond: deadline honoured, ETIMEDOUT only
        // once it has actually elapsed, mutex reacquired.
        {
            pthread_condattr_t attr;
            expect(pthread_condattr_init(&attr) == 0, "monotonic condattr_init failed");
            expect(pthread_condattr_setclock(&attr, CLOCK_MONOTONIC) == 0,
                "condattr_setclock monotonic failed");
            pthread_cond_t monotonic_cond;
            expect(pthread_cond_init(&monotonic_cond, &attr) == 0, "monotonic cond_init failed");
            expect(pthread_condattr_destroy(&attr) == 0, "monotonic condattr_destroy failed");
            pthread_mutex_t raw_mutex;
            expect(pthread_mutex_init(&raw_mutex, nullptr) == 0, "monotonic mutex_init failed");
            expect(pthread_mutex_lock(&raw_mutex) == 0, "monotonic mutex lock failed");
            struct timespec deadline {};
            expect(clock_gettime(CLOCK_MONOTONIC, &deadline) == 0, "monotonic clock read failed");
            deadline.tv_nsec += 20 * 1000 * 1000;
            if (deadline.tv_nsec >= 1000000000L) {
                deadline.tv_nsec -= 1000000000L;
                ++deadline.tv_sec;
            }
            errno = EAGAIN;
            expect(pthread_cond_timedwait(&monotonic_cond, &raw_mutex, &deadline) == ETIMEDOUT,
                "monotonic cond timedwait did not time out");
            expect(errno == EAGAIN, "monotonic cond timedwait clobbered caller errno");
            // Compare the post-wait clock against the exact absolute
            // deadline (Dot/Codex #217): an elapsed check from a
            // sample taken after the deadline was derived could
            // fail a correct timedwait that returns at its deadline.
            struct timespec after {};
            expect(clock_gettime(CLOCK_MONOTONIC, &after) == 0, "monotonic clock re-read failed");
            expect(after.tv_sec > deadline.tv_sec
                    || (after.tv_sec == deadline.tv_sec && after.tv_nsec >= deadline.tv_nsec),
                "monotonic cond timedwait returned before its deadline");
            expect(pthread_mutex_trylock(&raw_mutex) == EBUSY,
                "monotonic cond timedwait lost the mutex");
            expect(pthread_mutex_unlock(&raw_mutex) == 0, "monotonic mutex unlock failed");
            expect(pthread_mutex_destroy(&raw_mutex) == 0, "monotonic mutex_destroy failed");
            expect(pthread_cond_destroy(&monotonic_cond) == 0, "monotonic cond_destroy failed");
        }

        // Threading::Thread: construct/name/state/formatter are
        // upstream; try_start runs upstream ThreadPOSIX.cpp over
        // the real pthread_create (#309), so the action really
        // runs on another thread and join returns its value. The
        // 8 MiB stack size exercises the heap-allocated stack path
        // (allocated before RFMEM sharing).
        int action_ran = 0;
        auto thread = Threading::Thread::construct("akhello-probe"sv,
            [&action_ran]() -> intptr_t {
                __atomic_store_n(&action_ran, 1, __ATOMIC_SEQ_CST);
                return 7;
            });
        expect(thread->thread_name() == "akhello-probe", "Thread name wrong");
        expect(thread->state() == Threading::ThreadState::Startable, "Thread not Startable");
        expect(!thread->is_started() && !thread->needs_to_be_joined()
                && !thread->has_exited(),
            "Thread state predicates wrong before start");
        expect(!thread->tid().is_valid(), "unstarted Thread has a tid");
        auto formatted = AK::String::formatted("{} {}", *thread, thread->state());
        expect(!formatted.is_error(), "Thread formatter errored");
        thread->set_stack_size(8 * 1024 * 1024);
        auto started = thread->try_start();
        expect(!started.is_error(), "Thread try_start failed");
        auto joined = thread->join<void*>();
        expect(!joined.is_error() && reinterpret_cast<uintptr_t>(joined.value()) == 7,
            "Thread join value wrong");
        expect(__atomic_load_n(&action_ran, __ATOMIC_SEQ_CST) == 1, "Thread action did not run");

        // Raw pthread proof (#309): two threads, mutex counter,
        // condvar ping-pong, distinct TLS/errno, raced guard
        // static, join values, plus a detached thread.
        {
            ThreadProof proof;
            // Monotonic cond for the detached wait below is not
            // needed (plain wait), but init explicitly so the
            // initializer macro is also exercised on the mutex.
            expect(pthread_key_create(&proof.key, nullptr) == 0, "key_create failed");
            pthread_setspecific(proof.key, reinterpret_cast<void*>(static_cast<uintptr_t>(55)));
            errno = 4242;
            ProofArg args[2] = { { &proof, 0 }, { &proof, 1 } };
            pthread_t threads[2] = { 0, 0 };
            expect(pthread_create(&threads[0], nullptr, proof_worker, &args[0]) == 0,
                "pthread_create 0 failed");
            expect(pthread_create(&threads[1], nullptr, proof_worker, &args[1]) == 0,
                "pthread_create 1 failed");
            void* results[2] = { nullptr, nullptr };
            expect(pthread_join(threads[0], &results[0]) == 0, "pthread_join 0 failed");
            expect(pthread_join(threads[1], &results[1]) == 0, "pthread_join 1 failed");
            expect(reinterpret_cast<uintptr_t>(results[0]) == 7
                    && reinterpret_cast<uintptr_t>(results[1]) == 8,
                "join values wrong");
            expect(proof.counter == 20000, "mutex counter wrong");
            expect(proof.pings[0] == 50 && proof.pings[1] == 50, "cond ping-pong wrong");
            expect(proof.ids[0] != 0 && proof.ids[1] != 0 && proof.ids[0] != proof.ids[1]
                    && proof.ids[0] != pthread_self() && proof.ids[1] != pthread_self(),
                "thread ids not distinct");
            expect(proof.tls_seen[0] == 100 && proof.tls_seen[1] == 101, "TLS values wrong");
            expect(proof.errno_seen[0] == 1000 && proof.errno_seen[1] == 1001,
                "per-thread errno wrong");
            expect(proof.errno_at_entry[0] == 0 && proof.errno_at_entry[1] == 0,
                "new thread errno not reset to 0");
            expect(proof.guard_seen[0] == 42 && proof.guard_seen[1] == 42
                    && guard_init_count == 1,
                "guard static not initialized exactly once");
            expect(reinterpret_cast<uintptr_t>(pthread_getspecific(proof.key)) == 55,
                "main TLS value disturbed by threads");
            expect(errno == 4242, "main errno disturbed by threads");
            // Detached thread: reports through the cond, no join.
            pthread_attr_t attr;
            expect(pthread_attr_init(&attr) == 0, "attr_init failed");
            expect(pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED) == 0,
                "attr_setdetachstate failed");
            pthread_t detached = 0;
            expect(pthread_create(&detached, &attr, proof_detached, &proof) == 0,
                "detached pthread_create failed");
            expect(pthread_attr_destroy(&attr) == 0, "attr_destroy failed");
            pthread_mutex_lock(&proof.mutex);
            while (!proof.detached_done)
                pthread_cond_wait(&proof.cond, &proof.mutex);
            pthread_mutex_unlock(&proof.mutex);
            int detached_join = pthread_join(detached, nullptr);
            expect(detached_join == EINVAL || detached_join == ESRCH,
                "join of detached not refused");
            // Slot reuse with heap stacks (#309 review): repeat
            // detached-then-joinable large-stack threads; the
            // joinable one must start with errno 0 and a NULL key
            // value, and run on a stack no delayed reaper frees.
            // A create may EAGAIN while the detached sibling still
            // lives and the heap cannot grow; retry briefly.
            for (int round = 0; round < 8; ++round) {
                ReuseProbe probe { &proof, -1, reinterpret_cast<void*>(static_cast<uintptr_t>(1)) };
                pthread_attr_t reuse_attr;
                expect(pthread_attr_init(&reuse_attr) == 0, "reuse attr_init failed");
                expect(pthread_attr_setstacksize(&reuse_attr, 256 * 1024) == 0,
                    "reuse setstacksize failed");
                expect(pthread_attr_setdetachstate(&reuse_attr, PTHREAD_CREATE_DETACHED) == 0,
                    "reuse setdetachstate failed");
                pthread_mutex_lock(&proof.mutex);
                proof.detached_done = 0;
                pthread_mutex_unlock(&proof.mutex);
                pthread_t reuse_thread = 0;
                int create_rc = EAGAIN;
                for (int attempt = 0; attempt < 200 && create_rc == EAGAIN; ++attempt) {
                    create_rc = pthread_create(&reuse_thread, &reuse_attr, reuse_detached, &probe);
                    if (create_rc == EAGAIN)
                        usleep(1000);
                }
                expect(create_rc == 0, "reuse detached create failed");
                pthread_mutex_lock(&proof.mutex);
                while (!proof.detached_done)
                    pthread_cond_wait(&proof.cond, &proof.mutex);
                pthread_mutex_unlock(&proof.mutex);
                expect(pthread_attr_setdetachstate(&reuse_attr, PTHREAD_CREATE_JOINABLE) == 0,
                    "reuse setdetachstate joinable failed");
                create_rc = EAGAIN;
                for (int attempt = 0; attempt < 200 && create_rc == EAGAIN; ++attempt) {
                    create_rc = pthread_create(&reuse_thread, &reuse_attr, reuse_joinable, &probe);
                    if (create_rc == EAGAIN)
                        usleep(1000);
                }
                expect(create_rc == 0, "reuse joinable create failed");
                expect(pthread_attr_destroy(&reuse_attr) == 0, "reuse attr_destroy failed");
                void* reuse_result = nullptr;
                expect(pthread_join(reuse_thread, &reuse_result) == 0
                        && reinterpret_cast<uintptr_t>(reuse_result) == 123,
                    "reuse join value wrong");
                expect(probe.errno_at_entry == 0,
                    "reused slot errno not reset");
                expect(probe.specific_at_entry == nullptr,
                    "reused slot key value not cleared");
            }
            // Key delete/recreate (#309 review): the recreated key
            // must not observe the deleted key's value, and a
            // second delete of the same key is refused.
            {
                pthread_key_t key = 0;
                expect(pthread_key_create(&key, nullptr) == 0, "key recreate create failed");
                expect(pthread_setspecific(key, reinterpret_cast<void*>(static_cast<uintptr_t>(55))) == 0,
                    "key recreate setspecific failed");
                expect(pthread_key_delete(key) == 0, "key recreate delete failed");
                expect(pthread_key_delete(key) == EINVAL, "double key_delete not refused");
                pthread_key_t recreated = 0;
                expect(pthread_key_create(&recreated, nullptr) == 0, "key recreate second create failed");
                expect(pthread_getspecific(recreated) == nullptr,
                    "recreated key observed deleted key value");
                expect(pthread_key_delete(recreated) == 0, "key recreate second delete failed");
            }
            // Monotonic timedwait, signalled path (#309): returns
            // 0 on the signal, well before the deadline (the
            // timeout path is asserted in the monotonic block
            // above, before the Thread proof).
            {
                pthread_condattr_t timed_attr;
                expect(pthread_condattr_init(&timed_attr) == 0, "timed condattr_init failed");
                expect(pthread_condattr_setclock(&timed_attr, CLOCK_MONOTONIC) == 0,
                    "timed condattr_setclock failed");
                pthread_cond_t timed_cond;
                expect(pthread_cond_init(&timed_cond, &timed_attr) == 0, "timed cond_init failed");
                expect(pthread_condattr_destroy(&timed_attr) == 0, "timed condattr_destroy failed");
                pthread_mutex_t timed_mutex;
                expect(pthread_mutex_init(&timed_mutex, nullptr) == 0, "timed mutex_init failed");
                int timed_flag = 0;
                TimedProbe timed_probe { &timed_mutex, &timed_cond, &timed_flag };
                pthread_t signaller = 0;
                expect(pthread_create(&signaller, nullptr, timed_signaller, &timed_probe) == 0,
                    "timed signaller create failed");
                struct timespec deadline {};
                expect(clock_gettime(CLOCK_MONOTONIC, &deadline) == 0, "timed clock read failed");
                deadline.tv_sec += 5;
                expect(pthread_mutex_lock(&timed_mutex) == 0, "timed mutex lock failed");
                while (!timed_flag)
                    expect(pthread_cond_timedwait(&timed_cond, &timed_mutex, &deadline) == 0,
                        "signalled monotonic timedwait did not return 0");
                expect(pthread_mutex_unlock(&timed_mutex) == 0, "timed mutex unlock failed");
                struct timespec after {};
                expect(clock_gettime(CLOCK_MONOTONIC, &after) == 0, "timed clock re-read failed");
                expect(after.tv_sec < deadline.tv_sec,
                    "signalled monotonic timedwait waited for its deadline");
                expect(pthread_join(signaller, nullptr) == 0, "timed signaller join failed");
                expect(pthread_mutex_destroy(&timed_mutex) == 0, "timed mutex_destroy failed");
                expect(pthread_cond_destroy(&timed_cond) == 0, "timed cond_destroy failed");
            }
            // Thread names (#309 re-review): long names truncate
            // to 15 bytes + NUL, a too-small buffer is ERANGE, and
            // concurrent set/get never observes an unterminated
            // 16-byte name.
            {
                expect(pthread_setname_np(pthread_self(), "a-very-long-thread-name") == 0,
                    "setname long failed");
                char name_buf[32] = {};
                expect(pthread_getname_np(pthread_self(), name_buf, sizeof(name_buf)) == 0,
                    "getname long failed");
                expect(name_buf[15] == '\0'
                        && StringView(name_buf, 15) == "a-very-long-thr"sv,
                    "long thread name not truncated to 15 bytes");
                char small_buf[8] = {};
                expect(pthread_getname_np(pthread_self(), small_buf, sizeof(small_buf)) == ERANGE,
                    "getname small buffer not ERANGE");
                int name_done = 0;
                pthread_t namer = 0;
                expect(pthread_create(&namer, nullptr, name_worker, &name_done) == 0,
                    "name worker create failed");
                for (int attempt = 0;
                     attempt < 100000 && !__atomic_load_n(&name_done, __ATOMIC_SEQ_CST);
                     ++attempt) {
                    char snapshot[32] = {};
                    int rc = pthread_getname_np(namer, snapshot, sizeof(snapshot));
                    expect(rc == 0 || rc == ESRCH, "concurrent getname failed");
                    if (rc == 0) {
                        size_t snapshot_len = 0;
                        while (snapshot_len < sizeof(snapshot) && snapshot[snapshot_len])
                            ++snapshot_len;
                        expect(snapshot_len <= 15,
                            "concurrent getname observed unterminated name");
                    }
                }
                expect(pthread_join(namer, nullptr) == 0, "name worker join failed");
            }
            expect(pthread_key_delete(proof.key) == 0, "key_delete failed");
            expect(pthread_mutex_destroy(&proof.mutex) == 0, "proof mutex_destroy failed");
            expect(pthread_cond_destroy(&proof.cond) == 0, "proof cond_destroy failed");
        }
    }
    print_line("akhello: LibThreading Mutex/ConditionVariable/Queue ok, default cond timedwait ENOSYS (mutex reacquired), Thread started+joined, two pthreads mutex counter + cond ping-pong + distinct TLS/errno + guard once + detached + slot-reuse errno/key reset + key delete/recreate + signalled monotonic timedwait ok");

    // LibGfx groundwork (#233): upstream Color value arithmetic
    // (header-only; Color.cpp/IPC codec not linkable yet, #216),
    // AffineTransform/FloatMatrix4x4 identity, FourCC, the small
    // enum headers, and RasterizerData through the real TU.
    // Only builtin-lowered AK/Math ops run in this block (rint
    // via round_to); the ladybird_math_* transcendentals are
    // provided by #236 and asserted in the next block.
    {
        using Gfx::Color;

        Color color { 10, 20, 30 };
        expect(color.red() == 10 && color.green() == 20 && color.blue() == 30
                && color.alpha() == 255 && color.value() == 0xff0a141eu,
            "LibGfx Color channels/value wrong");
        expect(Color { Color::Red } == Color(255, 0, 0)
                && Color { Color::Transparent }.alpha() == 0
                && Color { Color::White } == Color(255, 255, 255),
            "LibGfx Color named colours wrong");
        // from_rgba swaps the outer bytes into BGRA8888 value
        // order (0xAARRGGBB); from_bgra takes the value as-is.
        expect(Color::from_rgba(0x44332211) == Color(0x11, 0x22, 0x33, 0x44)
                && Color::from_bgra(0x44112233) == Color(0x11, 0x22, 0x33, 0x44),
            "LibGfx Color from_rgba/from_bgra wrong");

        // blend: opaque black under half-alpha white is mid grey;
        // transparent destination / transparent source short-circuit.
        expect(Color(0, 0, 0).blend(Color(255, 255, 255, 128))
                == Color(128, 128, 128, 255),
            "LibGfx Color blend wrong");
        expect(Color { Color::Transparent }.blend(Color(1, 2, 3, 4))
                == Color(1, 2, 3, 4),
            "LibGfx Color blend over transparent wrong");
        expect(Color(9, 8, 7).blend(Color(1, 2, 3, 0)) == Color(9, 8, 7),
            "LibGfx Color blend of transparent source wrong");

        // interpolate: equal alphas, straight channel mix,
        // round_to<u8>(127.5) == 128 (rint, ties to even).
        expect(Color(0, 0, 0).interpolate(Color(255, 255, 255), 0.5f)
                == Color(128, 128, 128, 255),
            "LibGfx Color interpolate wrong");
        expect(Color(0, 0, 0).interpolate(Color(255, 255, 255), 0.0f)
                == Color(0, 0, 0),
            "LibGfx Color interpolate weight 0 wrong");

        // mixed_with with differing alphas takes the premultiplied
        // path: opaque red mixed halfway to transparent blue stays
        // red at half alpha, it does not go purple.
        expect(Color(255, 0, 0, 255).mixed_with(Color(0, 0, 255, 0), 0.5f)
                == Color(255, 0, 0, 128),
            "LibGfx Color mixed_with premultiplied wrong");
        expect(Color(0, 0, 0).mixed_with(Color(255, 255, 255), 0.5f)
                == Color(128, 128, 128, 255),
            "LibGfx Color mixed_with equal alpha wrong");

        expect(color.with_alpha(128) == Color(10, 20, 30, 128),
            "LibGfx Color with_alpha unpremultiplied wrong");
        expect(color.with_alpha(128, Gfx::AlphaType::Premultiplied)
                == Color(5, 10, 15, 128),
            "LibGfx Color with_alpha premultiplied wrong");
        expect(Gfx::is_valid_alpha_type(0) && Gfx::is_valid_alpha_type(1)
                && !Gfx::is_valid_alpha_type(2),
            "LibGfx is_valid_alpha_type wrong");

        // lightened: 1.2x per channel, clamped at 255, alpha kept.
        expect(Color(100, 150, 250, 200).lightened() == Color(120, 180, 255, 200),
            "LibGfx Color lightened wrong");

        // Runtime-fed arithmetic (Dot review): the cases above are
        // mostly constants, which the compiler could in principle
        // fold. Feed blend/interpolate/mixed_with/with_alpha/
        // lightened channels, alphas, weights and amount through
        // volatile storage so the header arithmetic itself must run
        // in the guest; expected values are the exact results of
        // the upstream formulas for these inputs. This still only
        // proves the builtin-lowered ops those formulas use (rint
        // via round_to in interpolate/mixed_with); no
        // ladybird_math_* transcendental is claimed.
        {
            volatile u8 blend_dst[] = { 10, 20, 30, 200 };
            volatile u8 blend_src[] = { 200, 100, 50, 100 };
            // General blend path (neither alpha 0 nor 255):
            // d = 255*(200+100) - 200*100 = 56500, a = d/255 = 221.
            expect(Color(blend_dst[0], blend_dst[1], blend_dst[2], blend_dst[3])
                    .blend(Color(blend_src[0], blend_src[1], blend_src[2], blend_src[3]))
                    == Color(95, 56, 39, 221),
                "LibGfx Color runtime blend wrong");

            volatile u8 interp_from[] = { 10, 20, 30, 40 };
            volatile u8 interp_to[] = { 200, 210, 220, 230 };
            volatile float interp_weight = 0.25f;
            expect(Color(interp_from[0], interp_from[1], interp_from[2], interp_from[3])
                    .interpolate(
                        Color(interp_to[0], interp_to[1], interp_to[2], interp_to[3]),
                        interp_weight)
                    == Color(58, 68, 78, 88),
                "LibGfx Color runtime interpolate wrong");

            volatile u8 mixed_from[] = { 200, 0, 0, 200 };
            volatile u8 mixed_to[] = { 0, 0, 200, 100 };
            volatile float mixed_weight = 0.5f;
            // Differing alphas: premultiplied path, mixed alpha 150.
            expect(Color(mixed_from[0], mixed_from[1], mixed_from[2], mixed_from[3])
                    .mixed_with(
                        Color(mixed_to[0], mixed_to[1], mixed_to[2], mixed_to[3]),
                        mixed_weight)
                    == Color(133, 0, 67, 150),
                "LibGfx Color runtime mixed_with wrong");

            volatile u8 alpha_color[] = { 102, 51, 204 };
            volatile u8 runtime_alpha = 100;
            Color runtime_color { alpha_color[0], alpha_color[1], alpha_color[2] };
            expect(runtime_color.with_alpha(runtime_alpha)
                    == Color(102, 51, 204, 100),
                "LibGfx Color runtime with_alpha unpremultiplied wrong");
            expect(runtime_color.with_alpha(runtime_alpha, Gfx::AlphaType::Premultiplied)
                    == Color(40, 20, 80, 100),
                "LibGfx Color runtime with_alpha premultiplied wrong");

            volatile u8 light_color[] = { 100, 180, 40, 77 };
            volatile float lighten_amount = 1.5f;
            expect(Color(light_color[0], light_color[1], light_color[2], light_color[3])
                    .lightened(lighten_amount)
                    == Color(150, 255, 60, 77),
                "LibGfx Color runtime lightened wrong");
        }

        expect(Color(0, 0, 0).distance_squared_to(Color(0, 0, 0)) == 0.0f
                && Color(0, 0, 0).distance_squared_to(Color(255, 255, 255)) == 1.0f,
            "LibGfx Color distance_squared_to wrong");

        // AffineTransform default is identity (a..f = 1,0,0,1,0,0).
        Gfx::AffineTransform affine;
        expect(affine.a() == 1.0f && affine.b() == 0.0f && affine.c() == 0.0f
                && affine.d() == 1.0f && affine.e() == 0.0f && affine.f() == 0.0f,
            "LibGfx AffineTransform identity wrong");

        auto matrix = Gfx::FloatMatrix4x4::identity();
        bool identity = true;
        for (size_t row = 0; row < 4; ++row)
            for (size_t column = 0; column < 4; ++column)
                identity = identity
                    && matrix[row, column] == (row == column ? 1.0f : 0.0f);
        expect(identity, "LibGfx FloatMatrix4x4 identity wrong");
        matrix[0, 1] = 2.0f;
        expect(matrix[0, 1] == 2.0f && matrix[1, 0] == 0.0f,
            "LibGfx FloatMatrix4x4 element access wrong");

        Gfx::FloatVector3 vector { 1.0f, 2.0f, 3.0f };
        expect(vector.x == 1.0f && vector.y == 2.0f && vector.z == 3.0f,
            "LibGfx FloatVector3 wrong");

        Gfx::FourCC fourcc { "RGBA" };
        expect(fourcc.to_u32() == 0x52474241u
                && Gfx::FourCC::from_u32(0x52474241u) == fourcc
                && Gfx::FourCC { "BGRA" } < fourcc,
            "LibGfx FourCC wrong");

        // Small enum headers parse and carry upstream values.
        Gfx::GradientInterpolationMethod gradient;
        expect(gradient.type == Gfx::GradientInterpolationMethod::Type::Rectangular
                && gradient.rectangular_color_space == Gfx::RectangularColorSpace::Oklab
                && gradient.polar_color_space == Gfx::PolarColorSpace::Oklch
                && gradient.hue_interpolation_method
                    == Gfx::HueInterpolationMethod::Shorter,
            "LibGfx GradientInterpolationMethod defaults wrong");
        expect(static_cast<int>(Gfx::CompositingAndBlendingOperator::Normal) == 1
                && Gfx::ScalingMode::Bilinear != Gfx::ScalingMode::NearestNeighbor
                && Gfx::WindingRule::EvenOdd != Gfx::WindingRule::Nonzero
                && Gfx::CapStyle::Round != Gfx::CapStyle::Butt
                && Gfx::JoinStyle::Bevel != Gfx::JoinStyle::Miter
                && Gfx::InterpolationColorSpace::SRGB
                    != Gfx::InterpolationColorSpace::LinearRGB
                && Gfx::ColorFilterType::Sepia != Gfx::ColorFilterType::Brightness
                && Gfx::PixelRange::Extended != Gfx::PixelRange::Standard
                && static_cast<int>(Gfx::ExportFormat::RGBA8888) == 9
                && Gfx::ExportFlags::PremultiplyAlpha == 1
                && Gfx::ExportFlags::FlipY == 2,
            "LibGfx enum headers wrong");

        // RasterizerData: ensure into a Rust-owned void* slot
        // (made once, same object on re-ask), then destroy through
        // the real RasterizerData.cpp TU — first LibGfx TU linked.
        expect(probe_rasterizer_destroyed == 0, "LibGfx probe destroyed early");
        void* slot = nullptr;
        int makes = 0;
        auto& ensured = Gfx::ensure_rasterizer_data<ProbeRasterizerData>(slot,
            [&makes] {
                ++makes;
                return AK::make<ProbeRasterizerData>(42);
            });
        expect(makes == 1 && ensured.value == 42 && slot == &ensured,
            "LibGfx ensure_rasterizer_data wrong");
        auto& ensured_again = Gfx::ensure_rasterizer_data<ProbeRasterizerData>(slot,
            [&makes] {
                ++makes;
                return AK::make<ProbeRasterizerData>(7);
            });
        expect(makes == 1 && &ensured_again == &ensured && ensured_again.value == 42,
            "LibGfx ensure_rasterizer_data re-made data");
        ladybird_gfx_rasterizer_data_destroy(slot);
        slot = nullptr;
        expect(probe_rasterizer_destroyed == 1,
            "LibGfx rasterizer_data_destroy did not run derived dtor");

        // RasterizerDataSlot<T>: AK::call_once (AK/Once.h) makes
        // it once; OwnPtr destroys it at scope exit.
        {
            Gfx::RasterizerDataSlot<ProbeRasterizerData> data_slot;
            int slot_makes = 0;
            auto& held = data_slot.get([&slot_makes] {
                ++slot_makes;
                return AK::make<ProbeRasterizerData>(11);
            });
            auto& held_again = data_slot.get([&slot_makes] {
                ++slot_makes;
                return AK::make<ProbeRasterizerData>(13);
            });
            expect(slot_makes == 1 && held.value == 11 && &held_again == &held,
                "LibGfx RasterizerDataSlot wrong");
            expect(probe_rasterizer_destroyed == 1,
                "LibGfx RasterizerDataSlot destroyed early");
        }
        expect(probe_rasterizer_destroyed == 2,
            "LibGfx RasterizerDataSlot did not destroy at scope exit");
    }
    print_line("akhello: LibGfx Color/AffineTransform/Matrix4x4/FourCC + RasterizerData TU ok (no Bitmap/Font/rendering yet)");

    // LibGfx Bitmap closure (#239): pinned upstream Bitmap +
    // Point/Rect/Size + AnonymousBuffer TUs in the guest. Bitmap
    // has no fill/blit API (that is Painter, #240), so fill is
    // set_pixel/scanline writes here and the blit-shaped upstream
    // ops are clone()/cropped(); readback is get_pixel/diff.
    // Shareable bitmaps fail closed: anon_create/mmap are ENOSYS
    // shims, no heap-faked shared memory. Geometry codec
    // declarations are genuine generated headers; stdipc links
    // their implementations (#235) — provenance/GAPS.md.
    {
        volatile int bmp_w = 4;
        volatile int bmp_h = 3;
        auto bitmap_or_error = Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888,
            Gfx::AlphaType::Premultiplied, { bmp_w, bmp_h });
        expect(!bitmap_or_error.is_error(), "Bitmap::create failed");
        auto bitmap = bitmap_or_error.release_value();
        expect(bitmap->width() == 4 && bitmap->height() == 3
                && bitmap->pitch() == 16 && bitmap->size_in_bytes() == 48
                && bitmap->rect() == Gfx::IntRect(0, 0, 4, 3),
            "Bitmap geometry wrong");
        expect(Gfx::bitmap_format_name(Gfx::BitmapFormat::BGRA8888) == "BGRA8888"sv,
            "bitmap_format_name wrong");
        // Fresh backing store is zero-filled (kcalloc upstream).
        expect(bitmap->get_pixel(0, 0) == Gfx::Color(0, 0, 0, 0),
            "Bitmap not zero-filled");
        // Fill: per-pixel set_pixel gradient + one raw scanline write.
        for (int y = 0; y < bitmap->height(); ++y)
            for (int x = 0; x < bitmap->width(); ++x)
                bitmap->set_pixel(x, y, Gfx::Color(
                    static_cast<u8>(10 + x * 40), static_cast<u8>(20 + y * 60),
                    static_cast<u8>(30 + x + y), 255));
        bitmap->scanline(1)[2] = Gfx::Color(200, 100, 50, 255).value();
        auto readback = bitmap->get_pixel(2, 1);
        expect(readback.red() == 200 && readback.green() == 100
                && readback.blue() == 50 && readback.alpha() == 255,
            "Bitmap scanline/get_pixel readback wrong");
        expect(bitmap->get_pixel(3, 2) == Gfx::Color(130, 140, 35, 255),
            "Bitmap fill readback wrong");
        // Blit-shaped upstream ops: clone is pixel-identical (diff),
        // cropped copies the sub-rect and fills outside with the
        // given colour.
        auto clone_or_error = bitmap->clone();
        expect(!clone_or_error.is_error(), "Bitmap::clone failed");
        auto clone = clone_or_error.release_value();
        auto diff = bitmap->diff(*clone);
        expect(diff.identical && diff.pixel_error_count == 0 && diff.total_error == 0,
            "Bitmap clone diff not identical");
        clone->set_pixel(0, 0, Gfx::Color(1, 2, 3, 255));
        expect(bitmap->diff(*clone).pixel_error_count == 1,
            "Bitmap diff did not count changed pixel");
        auto cropped_or_error = bitmap->cropped({ -1, 1, 3, 2 }, Gfx::Color(9, 9, 9, 255));
        expect(!cropped_or_error.is_error(), "Bitmap::cropped failed");
        auto cropped = cropped_or_error.release_value();
        expect(cropped->width() == 3 && cropped->height() == 2
                && cropped->get_pixel(0, 0) == Gfx::Color(9, 9, 9, 255)
                && cropped->get_pixel(1, 0) == bitmap->get_pixel(0, 1)
                && cropped->get_pixel(2, 1) == bitmap->get_pixel(1, 2),
            "Bitmap cropped blit wrong");
        // create_with_raw_data copies caller bytes (RGBA order).
        u8 raw[8] = { 255, 0, 0, 255, 0, 255, 0, 255 };
        auto raw_or_error = Gfx::Bitmap::create_with_raw_data(
            Gfx::BitmapFormat::RGBA8888, Gfx::AlphaType::Premultiplied,
            ReadonlyBytes { raw, sizeof(raw) }, { 2, 1 });
        expect(!raw_or_error.is_error(), "Bitmap::create_with_raw_data failed");
        auto raw_bitmap = raw_or_error.release_value();
        expect(raw_bitmap->get_pixel(0, 0) == Gfx::Color(255, 0, 0, 255)
                && raw_bitmap->get_pixel(1, 0) == Gfx::Color(0, 255, 0, 255),
            "Bitmap raw-data readback wrong");
        // Overflow/empty sizes are Errors, not allocations.
        expect(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, { 0, 4 }).is_error()
                && Gfx::Bitmap::size_would_overflow(Gfx::BitmapFormat::BGRA8888, { 70000, 4 }),
            "Bitmap size guards wrong");
        // Shareable path fails closed ENOSYS (no anon/mmap on r9).
        auto shareable = Gfx::Bitmap::create_shareable(Gfx::BitmapFormat::BGRA8888,
            Gfx::AlphaType::Premultiplied, { 4, 4 });
        expect(shareable.is_error() && shareable.error().code() == ENOSYS,
            "Bitmap::create_shareable not ENOSYS");
        expect(!bitmap->anonymous_buffer().is_valid(),
            "plain Bitmap unexpectedly anonymous-buffer backed");
        // No POSIX pread/pwrite impersonation (#239 review): the
        // native syspread moves the channel offset, so the C
        // exports fail closed ENOSYS rather than silently moving a
        // shared fd's position. Asserted on a real fd.
        {
            char pread_buf[2] = {};
            errno = 0;
            expect(::pread(0, pread_buf, sizeof(pread_buf), 0) == -1 && errno == ENOSYS,
                "pread not ENOSYS");
            errno = 0;
            expect(::pwrite(1, pread_buf, sizeof(pread_buf), 0) == -1 && errno == ENOSYS,
                "pwrite not ENOSYS");
        }
        // Geometry TUs: Point/Rect/Size arithmetic + to_byte_string.
        Gfx::IntRect rect { 1, 2, 4, 3 };
        expect(rect.contains(Gfx::IntPoint { 4, 4 }) && !rect.contains(Gfx::IntPoint { 5, 4 })
                && rect.translated(1, 1) == Gfx::IntRect(2, 3, 4, 3)
                && rect.size() == Gfx::IntSize(4, 3),
            "LibGfx geometry arithmetic wrong");
        expect(rect.to_byte_string() == "[1,2 4x3]"sv
                && Gfx::IntPoint(3, 4).to_byte_string() == "[3,4]"sv
                && Gfx::IntSize(4, 3).to_byte_string() == "[4x3]"sv,
            "LibGfx geometry to_byte_string wrong");
    }
    print_line("akhello: LibGfx Bitmap create/fill/clone/crop/readback ok (shareable ENOSYS, no Painter/codecs yet)");

    // ladybird_math transcendentals (#236): the AK/MathFunctions.h
    // surface, provided by the pinned libm crate through r9-libc
    // wrappers and exported by the C ABI archive. Values asserted
    // against known results, including large-argument reduction
    // and the PR #237 review regressions; accuracy bounds are
    // host-tested in user/libc/src/math.rs.
    {
        auto near = [](double got, double want) {
            return fabs(got - want) <= 1e-12 * (1.0 + fabs(want));
        };
        expect(near(ladybird_math_sin(1.0), 0.8414709848078965), "ladybird_math_sin(1) wrong");
        expect(near(ladybird_math_cos(1.0), 0.5403023058681398), "ladybird_math_cos(1) wrong");
        expect(near(ladybird_math_tan(0.5), 0.5463024898437905), "ladybird_math_tan wrong");
        expect(near(ladybird_math_asin(0.5), 0.5235987755982989), "ladybird_math_asin wrong");
        expect(near(ladybird_math_acos(0.5), 1.0471975511965976), "ladybird_math_acos wrong");
        expect(near(ladybird_math_atan(1.0), 0.7853981633974483), "ladybird_math_atan wrong");
        expect(near(ladybird_math_atan2(3.0, 4.0), 0.6435011087932844), "ladybird_math_atan2 wrong");
        expect(near(ladybird_math_exp(1.0), 2.718281828459045), "ladybird_math_exp wrong");
        expect(near(ladybird_math_exp2(10.0), 1024.0), "ladybird_math_exp2 wrong");
        expect(near(ladybird_math_expm1(1e-9), 1.0000000005e-9), "ladybird_math_expm1 tiny wrong");
        expect(near(ladybird_math_log(10.0), 2.302585092994046), "ladybird_math_log wrong");
        expect(near(ladybird_math_log2(1024.0), 10.0), "ladybird_math_log2 wrong");
        expect(near(ladybird_math_log10(1000.0), 3.0), "ladybird_math_log10 wrong");
        expect(near(ladybird_math_log1p(1e-9), 9.999999995e-10), "ladybird_math_log1p tiny wrong");
        expect(near(ladybird_math_pow(2.0, 0.5), 1.4142135623730951), "ladybird_math_pow wrong");
        expect(near(ladybird_math_hypot(3.0, 4.0), 5.0), "ladybird_math_hypot wrong");
        expect(near(ladybird_math_cbrt(27.0), 3.0), "ladybird_math_cbrt wrong");
        expect(near(ladybird_math_sinh(1.0), 1.1752011936438014), "ladybird_math_sinh wrong");
        expect(near(ladybird_math_cosh(1.0), 1.5430806348152437), "ladybird_math_cosh wrong");
        expect(near(ladybird_math_tanh(0.5), 0.46211715726000974), "ladybird_math_tanh wrong");
        double s = 0.0, c = 0.0;
        ladybird_math_sincos(1.0, &s, &c);
        expect(near(s, 0.8414709848078965) && near(c, 0.5403023058681398),
            "ladybird_math_sincos wrong");
        float sf = 0.0f, cf = 0.0f;
        ladybird_math_sincosf(1.0f, &sf, &cf);
        expect(fabsf(sf - 0.84147096f) < 1e-6f && fabsf(cf - 0.5403023f) < 1e-6f,
            "ladybird_math_sincosf wrong");
        expect(fabsf(ladybird_math_sinf(1.0f) - 0.84147096f) < 1e-6f, "ladybird_math_sinf wrong");
        expect(fabsf(ladybird_math_expf(1.0f) - 2.7182817f) < 1e-6f, "ladybird_math_expf wrong");
        expect(fabsf(ladybird_math_powf(2.0f, 10.0f) - 1024.0f) < 1e-3f, "ladybird_math_powf wrong");
        // Large-argument reduction.
        expect(near(ladybird_math_sin(1e300), -0.8178819121159085), "ladybird_math_sin(1e300) wrong");
        expect(near(ladybird_math_cos(1e300), -0.5753861119575491), "ladybird_math_cos(1e300) wrong");
        // Plain C names and special cases.
        expect(near(sin(1.0), 0.8414709848078965) && near(exp(1.0), 2.718281828459045),
            "plain sin/exp wrong");
        expect(floor(-1.5) == -2.0 && ceil(-1.5) == -1.0 && trunc(-1.5) == -1.0,
            "floor/ceil/trunc wrong");
        expect(round(2.5) == 3.0 && rint(2.5) == 2.0 && fabs(-3.0) == 3.0,
            "round/rint/fabs wrong");
        expect(fmod(-5.0, 3.0) == -2.0 && remainder(5.0, 3.0) == -1.0, "fmod/remainder wrong");
        expect(isnan(ladybird_math_log(-1.0)) && isnan(ladybird_math_asin(2.0)),
            "domain errors not NaN");
        expect(isinf(ladybird_math_exp(1000.0)) && ladybird_math_exp(-1000.0) == 0.0,
            "exp overflow/underflow wrong");
        expect(isnan(ladybird_math_sin(INFINITY)), "sin(inf) not NaN");
        // PR #237 review regressions, in the guest: fmod with an
        // overflowing quotient terminates, nextafterf steps one
        // float ulp, scalbn survives the full int exponent range,
        // pow handles infinite bases and subnormal reciprocals,
        // and signed zero survives the odd functions.
        expect(fabs(fmod(1e300, 1e-300)) < 1e-300, "fmod huge quotient wrong");
        expect(nextafterf(1.0f, 2.0f) > 1.0f && nextafterf(0.0f, 1.0f) > 0.0f,
            "nextafterf not adjacent");
        expect(isinf(scalbn(1.0, 2147483647)) && scalbn(1.0, -2147483647 - 1) == 0.0,
            "scalbn int extremes wrong");
        expect(isinf(ladybird_math_pow(-INFINITY, 0.5)), "pow(-inf, 0.5) not inf");
        double tiny = ladybird_math_pow(1e155, -2.0);
        expect(tiny > 0.0 && tiny < 2.3e-308, "pow subnormal reciprocal wrong");
        expect(signbit(atan(-0.0)) && signbit(log1p(-0.0)), "signed zero lost");
        // The upstream AK/Math.h templates forward to this surface.
        expect(near(AK::sin(1.0), 0.8414709848078965), "AK::sin wrong");
        expect(near(AK::pow(2.0, 0.5), 1.4142135623730951), "AK::pow wrong");
        expect(near(AK::exp(1.0f), 2.7182817f), "AK::exp<float> wrong");
        double aks = 0.0, akc = 0.0;
        AK::sincos(1.0, aks, akc);
        expect(near(aks, 0.8414709848078965) && near(akc, 0.5403023058681398),
            "AK::sincos wrong");
    }
        // <cmath> float overloads (#236 review): std::nextafter(float,
        // float) must return float and step one float ulp through the
        // native f32 provider, not widen to double and cast back
        // (which returned its input). Compile-time return types plus
        // runtime-fed values so nothing const-folds.
        static_assert(std::is_same_v<decltype(std::nextafter(1.0f, 2.0f)), float>);
        static_assert(std::is_same_v<decltype(std::sin(1.0f)), float>);
        static_assert(std::is_same_v<decltype(std::pow(2.0f, 0.5f)), float>);
        static_assert(std::is_same_v<decltype(std::floor(-1.5f)), float>);
        static_assert(std::is_same_v<decltype(std::scalbn(1.5f, 3)), float>);
        static_assert(std::is_same_v<decltype(std::sin(1.0)), double>);
        {
            volatile float one_f = 1.0f;
            volatile float two_f = 2.0f;
            volatile float zero_f = 0.0f;
            float stepped = std::nextafter(one_f, two_f);
            u32 stepped_bits = 0;
            __builtin_memcpy(&stepped_bits, &stepped, sizeof(stepped_bits));
            expect(stepped_bits == 0x3f800001u, "std::nextafter(float) not one float ulp");
            float stepped_down = std::nextafter(one_f, zero_f);
            __builtin_memcpy(&stepped_bits, &stepped_down, sizeof(stepped_bits));
            expect(stepped_bits == 0x3f7fffffu, "std::nextafter(float) down not adjacent");
            expect(fabsf(std::sin(one_f) - 0.84147096f) < 1e-6f, "std::sin(float) wrong");
            expect(std::floor(-1.5f) == -2.0f && std::ceil(-1.5f) == -1.0f
                    && std::nearbyint(2.5f) == 2.0f && std::rint(2.5f) == 2.0f,
                "std:: rounding float overloads wrong");
            expect(std::pow(two_f, 10.0f) == 1024.0f && std::fmod(5.0f, 3.0f) == 2.0f
                    && std::hypot(3.0f, 4.0f) == 5.0f,
                "std:: binary float overloads wrong");
            expect(std::scalbn(1.5f, 3) == 12.0f && std::ldexp(1.5f, 3) == 12.0f,
                "std::scalbn/ldexp float overloads wrong");
            int frexp_e = 0;
            expect(std::frexp(12.0f, &frexp_e) == 0.75f && frexp_e == 4,
                "std::frexp(float) wrong");
            float modf_i = 0.0f;
            expect(std::modf(-1.25f, &modf_i) == -0.25f && modf_i == -1.0f,
                "std::modf(float) wrong");
        }
    print_line("akhello: ladybird_math transcendentals + libm surface ok (pinned libm provider, float variants)");

    // LibCore EventLoop closure (#184): pinned upstream EventLoop
    // over Core::System::poll on the native waitread syscall.
    // Direct poll first: data readiness without consuming, a
    // timeout that actually waits, POLLOUT refused ENOSYS (no
    // write readiness on r9), a descriptor past the 16-entry
    // table POLLNVAL, and a huge timeout returning at once on
    // ready data (day-chunked, never a day-long sleep).
    {
        auto pipe_or_error = Core::System::pipe2(0);
        expect(!pipe_or_error.is_error(), "System::pipe2 failed");
        auto pipe = pipe_or_error.release_value();
        int read_fd = pipe[0].fd();
        int write_fd = pipe[1].fd();
        expect(::write(write_fd, "x", 1) == 1, "pipe write failed");
        pollfd ready_fd { .fd = read_fd, .events = POLLIN, .revents = 0 };
        auto ready = Core::System::poll(AK::Span<pollfd> { &ready_fd, 1 }, 2147483647);
        expect(!ready.is_error() && ready.value() == 1 && ready_fd.revents == POLLIN,
            "System::poll ready/huge-timeout wrong");
        char byte = 0;
        expect(::read(read_fd, &byte, 1) == 1 && byte == 'x',
            "poll consumed the byte it reported");
        auto start = AK::MonotonicTime::now();
        pollfd empty_fd { .fd = read_fd, .events = POLLIN, .revents = 0 };
        auto timed_out = Core::System::poll(AK::Span<pollfd> { &empty_fd, 1 }, 30);
        auto waited_ms = (AK::MonotonicTime::now() - start).to_milliseconds();
        expect(!timed_out.is_error() && timed_out.value() == 0 && empty_fd.revents == 0
                && waited_ms >= 25,
            "System::poll timeout wrong");
        pollfd write_fd_poll { .fd = write_fd, .events = POLLOUT, .revents = 0 };
        auto write_ready = Core::System::poll(AK::Span<pollfd> { &write_fd_poll, 1 }, 0);
        expect(write_ready.is_error() && write_ready.error().code() == ENOSYS,
            "System::poll POLLOUT not ENOSYS");
        pollfd invalid_fd { .fd = 99, .events = POLLIN, .revents = 0 };
        auto invalid = Core::System::poll(AK::Span<pollfd> { &invalid_fd, 1 }, 0);
        expect(!invalid.is_error() && invalid.value() == 1 && invalid_fd.revents == POLLNVAL,
            "System::poll invalid fd not POLLNVAL");
    }

    // AK::RWLock over pthread_rwlock (#184): readers share, a
    // writer excludes both, and try-locks report contention.
    {
        AK::RWLock lock;
        lock.lock_read();
        expect(!lock.try_lock_write(), "RWLock writer over reader");
        lock.unlock_read();
        lock.lock_write();
        expect(!lock.try_lock_read(), "RWLock reader over writer");
        lock.unlock_write();
        expect(lock.try_lock_read(), "RWLock read after writer");
        lock.unlock_read();
    }

    // The loop itself: a deferred chain (bounded batches, so the
    // pre-queued pipe byte is serviced before the chain ends), a
    // single-shot and a repeating timer on the monotonic clock, a
    // cancelled timer that never fires, a Read notifier telling
    // data from EOF by reading, and a worker thread posting a
    // deferred invocation through the weak reference (waking the
    // loop through its wake pipe) and then producing the second
    // pipe byte. A watchdog turns a hang into a failure.
    {
        struct LoopProof {
            int deferred_count { 0 };
            int single_shot_count { 0 };
            long long single_shot_elapsed_ms { -1 };
            int repeating_count { 0 };
            int cancelled_count { 0 };
            int cross_thread_count { 0 };
            int notifier_activations { 0 };
            int deferred_at_first_activation { -1 };
            char notifier_bytes[2] {};
            bool notifier_eof { false };
        };
        LoopProof proof;
        Core::EventLoop loop;
        auto weak_loop = Core::EventLoop::current_weak();

        auto pipe_or_error = Core::System::pipe2(0);
        expect(!pipe_or_error.is_error(), "event loop pipe2 failed");
        auto pipe = pipe_or_error.release_value();
        int read_fd = pipe[0].fd();
        int write_fd = pipe[1].fd();
        expect(::write(write_fd, "x", 1) == 1, "event loop pipe write failed");

        auto maybe_quit = [&] {
            if (proof.deferred_count == 50 && proof.single_shot_count == 1
                && proof.repeating_count == 3 && proof.cross_thread_count == 1
                && proof.notifier_eof)
                loop.quit(7);
        };

        AK::Function<void()> deferred_chain;
        deferred_chain = [&] {
            ++proof.deferred_count;
            if (proof.deferred_count < 50)
                loop.deferred_invoke([&] { deferred_chain(); });
            else
                maybe_quit();
        };
        loop.deferred_invoke([&] { deferred_chain(); });

        auto start = AK::MonotonicTime::now();
        auto single_shot = Core::Timer::create_single_shot(
            AK::Duration::from_milliseconds(40), [&] {
                ++proof.single_shot_count;
                proof.single_shot_elapsed_ms =
                    (AK::MonotonicTime::now() - start).to_milliseconds();
                maybe_quit();
            });
        single_shot->start();
        RefPtr<Core::Timer> repeating;
        repeating = Core::Timer::create_repeating(
            AK::Duration::from_milliseconds(15), [&] {
                if (++proof.repeating_count == 3) {
                    repeating->stop();
                    maybe_quit();
                }
            });
        repeating->start();
        auto cancelled = Core::Timer::create_single_shot(
            AK::Duration::from_milliseconds(10),
            [&] { ++proof.cancelled_count; });
        cancelled->start();
        cancelled->stop();
        auto watchdog = Core::Timer::create_single_shot(
            AK::Duration::from_milliseconds(5000),
            [] { fail("event loop watchdog fired"); });
        watchdog->start();

        auto notifier = Core::Notifier::construct(read_fd, Core::Notifier::Type::Read);
        notifier->on_activation = [&] {
            if (proof.notifier_activations == 0)
                proof.deferred_at_first_activation = proof.deferred_count;
            ++proof.notifier_activations;
            char byte = 0;
            auto nread = ::read(read_fd, &byte, 1);
            if (nread == 1) {
                expect(proof.notifier_activations <= 2, "notifier data activations");
                proof.notifier_bytes[proof.notifier_activations - 1] = byte;
            } else {
                expect(nread == 0, "notifier read error");
                proof.notifier_eof = true;
                notifier->set_enabled(false);
                maybe_quit();
            }
        };

        struct Worker {
            RefPtr<Core::WeakEventLoopReference> weak;
            int write_fd { -1 };
            bool queued { false };
            AK::Function<void()> on_cross_thread;
            static void* run(void* raw)
            {
                auto* worker = static_cast<Worker*>(raw);
                ::usleep(50'000);
                worker->queued = worker->weak->deferred_invoke(static_cast<AK::Function<void()>&&>(worker->on_cross_thread));
                ::usleep(50'000);
                (void)::write(worker->write_fd, "y", 1);
                ::close(worker->write_fd);
                return nullptr;
            }
        };
        Worker worker;
        worker.weak = weak_loop;
        worker.write_fd = write_fd;
        worker.on_cross_thread = [&] {
            ++proof.cross_thread_count;
            maybe_quit();
        };
        pthread_t worker_thread {};
        expect(pthread_create(&worker_thread, nullptr, Worker::run, &worker) == 0,
            "event loop worker create failed");
        // The worker owns the write end now; closing ours is what
        // lets its close deliver EOF. Release the Handle without
        // closing so its destructor does not close it twice.
        (void)pipe[1].release();

        int exit_code = loop.exec();
        expect(pthread_join(worker_thread, nullptr) == 0, "event loop worker join failed");
        watchdog->stop();
        expect(exit_code == 7, "event loop exit code wrong");
        expect(worker.queued, "weak deferred_invoke not queued");
        expect(proof.deferred_count == 50 && proof.cross_thread_count == 1,
            "deferred invocation counts wrong");
        expect(proof.single_shot_count == 1 && proof.single_shot_elapsed_ms >= 35
                && proof.single_shot_elapsed_ms < 4000,
            "single-shot timer elapsed wrong");
        expect(proof.repeating_count == 3 && proof.cancelled_count == 0,
            "repeating/cancelled timer counts wrong");
        expect(proof.notifier_bytes[0] == 'x' && proof.notifier_bytes[1] == 'y'
                && proof.notifier_eof && proof.notifier_activations == 3,
            "notifier data/EOF wrong");
        expect(proof.deferred_at_first_activation >= 0
                && proof.deferred_at_first_activation < 50,
            "notifier starved by deferred chain");
    }

    // A huge timer interval saturates instead of overflowing:
    // the loop waits on the wake pipe with a day-chunked poll
    // deadline, a worker's deferred invocation wakes it, and the
    // huge timer never fires early.
    {
        Core::EventLoop loop;
        auto weak_loop = Core::EventLoop::current_weak();
        int huge_count = 0;
        auto huge = Core::Timer::create_single_shot(AK::Duration::max(),
            [&] { ++huge_count; });
        huge->start();
        auto watchdog = Core::Timer::create_single_shot(
            AK::Duration::from_milliseconds(5000),
            [] { fail("huge timer watchdog fired"); });
        watchdog->start();
        struct Waker {
            RefPtr<Core::WeakEventLoopReference> weak;
            Core::EventLoop* loop { nullptr };
            bool queued { false };
            static void* run(void* raw)
            {
                auto* waker = static_cast<Waker*>(raw);
                ::usleep(30'000);
                waker->queued = waker->weak->deferred_invoke(
                    [loop = waker->loop] { loop->quit(9); });
                return nullptr;
            }
        };
        Waker waker;
        waker.weak = weak_loop;
        waker.loop = &loop;
        pthread_t waker_thread {};
        // Start timing before creating the waker: its sleep
        // starts at creation (the child is scheduled first), so
        // recording start afterwards could shrink the measured
        // wait below the waker's delay on a scheduling hiccup.
        auto start = AK::MonotonicTime::now();
        expect(pthread_create(&waker_thread, nullptr, Waker::run, &waker) == 0,
            "huge timer waker create failed");
        int exit_code = loop.exec();
        auto elapsed_ms = (AK::MonotonicTime::now() - start).to_milliseconds();
        expect(pthread_join(waker_thread, nullptr) == 0, "huge timer waker join failed");
        watchdog->stop();
        huge->stop();
        expect(exit_code == 9 && waker.queued && huge_count == 0 && elapsed_ms >= 25,
            "huge timer wait wrong");
    }

    // Timer/notifier churn reclaims its registrations: after
    // fifty start/stop timers and fifty construct/destruct
    // notifiers, a fresh pipe takes the same descriptors as the
    // baseline pipe did (the wake pipe stays allocated in the
    // thread's ThreadData throughout, so it is in both).
    {
        int baseline_read = -1;
        int baseline_write = -1;
        {
            auto baseline = Core::System::pipe2(0);
            expect(!baseline.is_error(), "churn baseline pipe2 failed");
            auto handles = baseline.release_value();
            baseline_read = handles[0].fd();
            baseline_write = handles[1].fd();
        }
        auto churn_pipe = Core::System::pipe2(0);
        expect(!churn_pipe.is_error(), "churn pipe2 failed");
        auto churn_handles = churn_pipe.release_value();
        expect(churn_handles[0].fd() == baseline_read
                && churn_handles[1].fd() == baseline_write,
            "churn pipe descriptors differ from baseline");
        for (int i = 0; i < 50; ++i) {
            auto timer = Core::Timer::create_single_shot(
                AK::Duration::from_milliseconds(3600'000), [] { });
            timer->start();
            timer->stop();
            auto notifier = Core::Notifier::construct(
                churn_handles[0].fd(), Core::Notifier::Type::Read);
            notifier->set_enabled(false);
        }
        churn_handles[0].close();
        churn_handles[1].close();
        auto after = Core::System::pipe2(0);
        expect(!after.is_error(), "churn after pipe2 failed");
        auto after_handles = after.release_value();
        expect(after_handles[0].fd() == baseline_read
                && after_handles[1].fd() == baseline_write,
            "timer/notifier churn leaked descriptors");
    }
    // Wake saturation and poll classification regressions
    // (#184, Dot's review of #357): upstream wake() assumes a
    // nonblocking wake pipe and drops EAGAIN, so the pipe must
    // actually refuse redundant wakes; and poll must classify
    // every closed entry, duplicates and events=0 included.
    {
        // Mixed snapshot: duplicate closed POLLIN entries, a
        // closed events=0 entry, a ready descriptor, an open
        // events=0 entry and an ignored negative descriptor,
        // all reported in one prompt snapshot.
        auto pipe_or_error = Core::System::pipe2(0);
        expect(!pipe_or_error.is_error(), "poll snapshot pipe2 failed");
        auto pipe = pipe_or_error.release_value();
        // A second pipe, both ends kept open, is the empty valid
        // descriptor below: the first pipe's read end is at EOF
        // once its write end closes and the byte drains, so it
        // is POLLIN-ready, not empty. Created before the close
        // so neither end reuses the closed descriptor's number.
        auto empty_pipe_or_error = Core::System::pipe2(0);
        expect(!empty_pipe_or_error.is_error(), "poll snapshot empty pipe2 failed");
        auto empty_pipe = empty_pipe_or_error.release_value();
        int read_fd = pipe[0].fd();
        int closed_fd = pipe[1].fd();
        expect(::write(closed_fd, "x", 1) == 1, "poll snapshot pipe write failed");
        pipe[1].close();
        pollfd snapshot[6] = {
            { .fd = closed_fd, .events = POLLIN, .revents = 0 },
            { .fd = closed_fd, .events = POLLIN, .revents = 0 },
            { .fd = closed_fd, .events = 0, .revents = 0 },
            { .fd = read_fd, .events = POLLIN, .revents = 0 },
            { .fd = read_fd, .events = 0, .revents = 0 },
            { .fd = -1, .events = POLLIN, .revents = 0 },
        };
        auto snapshot_result = Core::System::poll(AK::Span<pollfd> { snapshot, 6 }, 5000);
        expect(!snapshot_result.is_error() && snapshot_result.value() == 4,
            "poll duplicate/invalid snapshot count wrong");
        expect(snapshot[0].revents == POLLNVAL && snapshot[1].revents == POLLNVAL
                && snapshot[2].revents == POLLNVAL,
            "poll duplicate closed entries not all POLLNVAL");
        expect(snapshot[3].revents == POLLIN && snapshot[4].revents == 0
                && snapshot[5].revents == 0,
            "poll mixed snapshot ready/events=0/ignored wrong");
        // Invalid beside an empty valid descriptor reports at
        // once, not after the timeout.
        char byte = 0;
        expect(::read(read_fd, &byte, 1) == 1 && byte == 'x', "poll snapshot drain failed");
        pollfd invalid_beside_empty[2] = {
            { .fd = closed_fd, .events = POLLIN, .revents = 0 },
            { .fd = empty_pipe[0].fd(), .events = POLLIN, .revents = 0 },
        };
        auto start = AK::MonotonicTime::now();
        auto invalid_result = Core::System::poll(AK::Span<pollfd> { invalid_beside_empty, 2 }, 5000);
        auto elapsed_ms = (AK::MonotonicTime::now() - start).to_milliseconds();
        expect(!invalid_result.is_error() && invalid_result.value() == 1
                && invalid_beside_empty[0].revents == POLLNVAL
                && invalid_beside_empty[1].revents == 0 && elapsed_ms < 1000,
            "poll invalid beside empty not a prompt snapshot");
    }
    {
        // pipe2(O_NONBLOCK) is honoured on both ends: empty
        // read and full write are EAGAIN, never a wait and
        // never a silently dropped write.
        auto pipe_or_error = Core::System::pipe2(O_NONBLOCK);
        expect(!pipe_or_error.is_error(), "nonblocking pipe2 failed");
        auto pipe = pipe_or_error.release_value();
        int read_fd = pipe[0].fd();
        int write_fd = pipe[1].fd();
        expect((::fcntl(read_fd, F_GETFL) & O_NONBLOCK) != 0
                && (::fcntl(write_fd, F_GETFL) & O_NONBLOCK) != 0,
            "pipe2 O_NONBLOCK not on both ends");
        char buffer[4] = {};
        errno = 0;
        expect(::read(read_fd, buffer, sizeof(buffer)) == -1 && errno == EAGAIN,
            "nonblocking empty pipe read not EAGAIN");
        int writes = 0;
        while (writes < 20000) {
            errno = 0;
            auto written = ::write(write_fd, "wake", 4);
            if (written == -1) {
                expect(errno == EAGAIN, "nonblocking full pipe write not EAGAIN");
                break;
            }
            expect(written == 4, "nonblocking pipe write short");
            ++writes;
        }
        // The queue holds 32 KiB of 4-byte wakes (8192); the
        // bound above turns a blocking regression into a
        // failure count, and saturation must actually happen.
        expect(writes > 8000 && writes < 20000, "nonblocking pipe never saturated");
        expect(::read(read_fd, buffer, sizeof(buffer)) == 4, "nonblocking pipe drain failed");
        expect(::write(write_fd, "wake", 4) == 4, "nonblocking pipe write after drain failed");
    }
    {
        // pipe2(O_CLOEXEC|O_NONBLOCK) is honoured atomically
        // at creation on both ends (#364): the kernel PIPEMODE
        // creation mode sets OCEXEC/ONONBLOCK on both channels
        // before publishing either descriptor, so there is no
        // pipe-then-fcntl window for a sibling sharing the fd
        // group to exec with an unflagged end. F_GETFD/F_GETFL
        // report the kernel bits, F_SETFD clears and re-sets
        // cloexec after creation, unknown F_SETFD bits are
        // EINVAL touching nothing, and a plain pipe2 starts
        // inheritable and blocking. That the marked ends
        // actually close at a real exec boundary while plain
        // ends survive is proven by cabismoke's
        // pipe-cloexec-check guest regression.
        auto cloexec_pipe_or_error = Core::System::pipe2(O_CLOEXEC | O_NONBLOCK);
        expect(!cloexec_pipe_or_error.is_error(), "cloexec pipe2 failed");
        auto cloexec_pipe = cloexec_pipe_or_error.release_value();
        int cloexec_read = cloexec_pipe[0].fd();
        int cloexec_write = cloexec_pipe[1].fd();
        expect(::fcntl(cloexec_read, F_GETFD) == FD_CLOEXEC
                && ::fcntl(cloexec_write, F_GETFD) == FD_CLOEXEC,
            "pipe2 O_CLOEXEC not on both ends");
        expect((::fcntl(cloexec_read, F_GETFL) & O_NONBLOCK) != 0
                && (::fcntl(cloexec_write, F_GETFL) & O_NONBLOCK) != 0,
            "pipe2 O_NONBLOCK not on both ends");
        expect(::fcntl(cloexec_read, F_SETFD, 0) == 0
                && ::fcntl(cloexec_read, F_GETFD) == 0,
            "F_SETFD clear cloexec failed");
        errno = 0;
        expect(::fcntl(cloexec_read, F_SETFD, 2) == -1 && errno == EINVAL
                && ::fcntl(cloexec_read, F_GETFD) == 0,
            "F_SETFD unknown bit not EINVAL/no-op");
        expect(::fcntl(cloexec_read, F_SETFD, FD_CLOEXEC) == 0
                && ::fcntl(cloexec_read, F_GETFD) == FD_CLOEXEC,
            "F_SETFD set cloexec failed");
        auto plain_pipe_or_error = Core::System::pipe2(0);
        expect(!plain_pipe_or_error.is_error(), "plain pipe2 failed");
        auto plain_pipe = plain_pipe_or_error.release_value();
        expect(::fcntl(plain_pipe[0].fd(), F_GETFD) == 0
                && ::fcntl(plain_pipe[1].fd(), F_GETFD) == 0
                && (::fcntl(plain_pipe[0].fd(), F_GETFL) & O_NONBLOCK) == 0
                && (::fcntl(plain_pipe[1].fd(), F_GETFL) & O_NONBLOCK) == 0,
            "plain pipe2 not inheritable/blocking");
    }
    {
        // Public wake() saturation, same thread before exec and
        // inside a callback, plus a cross-thread producer
        // queueing more deferred invocations than the wake
        // pipe holds while the loop is not yet pumping. Every
        // queued callback must still run; completion is
        // bounded by the elapsed checks and the watchdog. The
        // bounds are anti-hang, not performance asserts: 9000
        // wakes exceed the pipe's 8192-wake capacity, so
        // saturation is in the count, and emulated guest
        // syscalls are slow enough that a tight bound would
        // flake on a correct loop.
        struct WakeProof {
            int deferred { 0 };
            int cross_thread { 0 };
        };
        WakeProof proof;
        Core::EventLoop loop;
        auto weak_loop = Core::EventLoop::current_weak();
        auto maybe_quit = [&] {
            if (proof.deferred == 3 && proof.cross_thread == 9000)
                loop.quit(11);
        };
        for (int i = 0; i < 3; ++i) {
            loop.deferred_invoke([&] {
                ++proof.deferred;
                if (proof.deferred == 1) {
                    for (int wake = 0; wake < 9000; ++wake)
                        loop.wake();
                }
                maybe_quit();
            });
        }
        auto start = AK::MonotonicTime::now();
        for (int wake = 0; wake < 9000; ++wake)
            loop.wake();
        auto wake_elapsed_ms = (AK::MonotonicTime::now() - start).to_milliseconds();
        expect(wake_elapsed_ms < 20000, "same-thread wake saturation not bounded");

        struct Producer {
            RefPtr<Core::WeakEventLoopReference> weak;
            WakeProof* proof { nullptr };
            Core::EventLoop* loop { nullptr };
            int queued { 0 };
            static void* run(void* raw)
            {
                auto* producer = static_cast<Producer*>(raw);
                for (int i = 0; i < 9000; ++i) {
                    auto* proof = producer->proof;
                    auto* loop = producer->loop;
                    if (producer->weak->deferred_invoke([proof, loop] {
                            ++proof->cross_thread;
                            if (proof->deferred == 3 && proof->cross_thread == 9000)
                                loop->quit(11);
                        }))
                        ++producer->queued;
                }
                return nullptr;
            }
        };
        Producer producer;
        producer.weak = weak_loop;
        producer.proof = &proof;
        producer.loop = &loop;
        pthread_t producer_thread {};
        expect(pthread_create(&producer_thread, nullptr, Producer::run, &producer) == 0,
            "wake producer create failed");
        // Join before exec: the producer wakes a pipe nobody is
        // draining, past its capacity, and must still finish.
        start = AK::MonotonicTime::now();
        expect(pthread_join(producer_thread, nullptr) == 0, "wake producer join failed");
        auto producer_elapsed_ms = (AK::MonotonicTime::now() - start).to_milliseconds();
        expect(producer.queued == 9000 && producer_elapsed_ms < 20000,
            "cross-thread wake saturation not bounded");
        auto watchdog = Core::Timer::create_single_shot(
            AK::Duration::from_milliseconds(30000),
            [] { fail("wake saturation watchdog fired"); });
        watchdog->start();
        int exit_code = loop.exec();
        watchdog->stop();
        expect(exit_code == 11 && proof.deferred == 3 && proof.cross_thread == 9000,
            "wake saturation lost queued callbacks");
    }
    {
        // Multi-producer wake/read (#357 re-review): several
        // threads queue deferred invocations through the weak
        // reference at once, each waking the loop; every
        // callback must run. A nonblocking wake must queue
        // whenever the pipe has room — EAGAIN only when it is
        // actually full — or a producer racing another's wake
        // write can lose its wake into an empty pipe.
        struct MultiProof {
            int ran { 0 };
            int queued { 0 };
        };
        MultiProof proof;
        Core::EventLoop loop;
        auto weak_loop = Core::EventLoop::current_weak();
        struct Producer {
            RefPtr<Core::WeakEventLoopReference> weak;
            MultiProof* proof { nullptr };
            Core::EventLoop* loop { nullptr };
            static void* run(void* raw)
            {
                auto* producer = static_cast<Producer*>(raw);
                for (int i = 0; i < 250; ++i) {
                    auto* proof = producer->proof;
                    auto* loop = producer->loop;
                    if (producer->weak->deferred_invoke([proof, loop] {
                            if (__atomic_add_fetch(&proof->ran, 1, __ATOMIC_SEQ_CST) == 1000)
                                loop->quit(13);
                        }))
                        __atomic_add_fetch(&proof->queued, 1, __ATOMIC_SEQ_CST);
                }
                return nullptr;
            }
        };
        Producer producers[4];
        pthread_t threads[4] {};
        for (int i = 0; i < 4; ++i) {
            producers[i].weak = weak_loop;
            producers[i].proof = &proof;
            producers[i].loop = &loop;
            expect(pthread_create(&threads[i], nullptr, Producer::run, &producers[i]) == 0,
                "multi-producer create failed");
        }
        auto watchdog = Core::Timer::create_single_shot(
            AK::Duration::from_milliseconds(30000),
            [] { fail("multi-producer watchdog fired"); });
        watchdog->start();
        int exit_code = loop.exec();
        watchdog->stop();
        for (int i = 0; i < 4; ++i)
            expect(pthread_join(threads[i], nullptr) == 0, "multi-producer join failed");
        expect(exit_code == 13 && proof.queued == 1000 && proof.ran == 1000,
            "multi-producer wake lost callbacks");
    }
    {
        // Cross-thread wake racing loop teardown: destruction
        // revokes the weak reference (write lock) while the
        // producer may hold the read lock inside a wake; the
        // nonblocking wake lets both finish. Queued callbacks
        // are not lost: a fresh loop on the thread drains
        // exactly the ones the producer queued.
        struct TeardownProof {
            int ran { 0 };
            int queued { 0 };
            int rejected { 0 };
            int producer_started { 0 };
        };
        TeardownProof proof;
        RefPtr<Core::WeakEventLoopReference> weak_loop;
        struct Producer {
            RefPtr<Core::WeakEventLoopReference> weak;
            TeardownProof* proof { nullptr };
            static void* run(void* raw)
            {
                auto* producer = static_cast<Producer*>(raw);
                for (int i = 0; i < 9000; ++i) {
                    auto* proof = producer->proof;
                    if (producer->weak->deferred_invoke([proof] { ++proof->ran; }))
                        ++producer->proof->queued;
                    else
                        ++producer->proof->rejected;
                    if (i == 0)
                        __atomic_store_n(&proof->producer_started, 1, __ATOMIC_SEQ_CST);
                }
                return nullptr;
            }
        };
        Producer producer;
        producer.proof = &proof;
        pthread_t producer_thread {};
        {
            Core::EventLoop loop;
            weak_loop = Core::EventLoop::current_weak();
            producer.weak = weak_loop;
            // Seed a known successful pre-revoke enqueue, so
            // this fixture cannot pass with nothing queued, and
            // saturate the wake pipe so teardown races a full
            // pipe, not an idle one.
            expect(weak_loop->deferred_invoke([&proof] { ++proof.ran; }),
                "teardown seed enqueue rejected");
            ++proof.queued;
            for (int wake = 0; wake < 9000; ++wake)
                loop.wake();
            expect(pthread_create(&producer_thread, nullptr, Producer::run, &producer) == 0,
                "teardown producer create failed");
            // Handshake: the producer's first attempt lands
            // before revoke (the pre-revoke side, with the
            // seed); destruction then races its remaining
            // attempts, and the post-join attempt below is the
            // deterministic post-revoke side.
            for (int attempt = 0; attempt < 1000000
                 && !__atomic_load_n(&proof.producer_started, __ATOMIC_SEQ_CST);
                 ++attempt)
                sched_yield();
            expect(__atomic_load_n(&proof.producer_started, __ATOMIC_SEQ_CST) == 1,
                "teardown producer never started");
        } // Loop destroyed here, racing the producer.
        auto start = AK::MonotonicTime::now();
        expect(pthread_join(producer_thread, nullptr) == 0, "teardown producer join failed");
        auto elapsed_ms = (AK::MonotonicTime::now() - start).to_milliseconds();
        expect(proof.queued >= 2 && proof.queued + proof.rejected == 9001
                && elapsed_ms < 20000,
            "teardown wake/revoke not bounded");
        expect(!weak_loop->deferred_invoke([] { }),
            "revoked weak reference still queues");
        Core::EventLoop loop;
        auto watchdog = Core::Timer::create_single_shot(
            AK::Duration::from_milliseconds(30000),
            [] { fail("teardown drain watchdog fired"); });
        watchdog->start();
        loop.deferred_invoke([&] { loop.quit(12); });
        int exit_code = loop.exec();
        watchdog->stop();
        expect(exit_code == 12 && proof.ran == proof.queued,
            "teardown lost queued callbacks");
    }
    print_line("akhello: LibCore EventLoop wake saturation/teardown + poll duplicate/invalid snapshot ok (nonblocking wake pipe, EAGAIN coalescing)");

    print_line("akhello: LibCore EventLoop timers/deferred/notifier data+EOF/cross-thread wake/huge timer/churn ok (poll over waitread, POLLOUT+signals unsupported)");

    print_line("hello from real upstream AK on r9: vector+erroror+optional+stringview+checked+variant+string ok");
}
