// Event loop implementation (#151): see event_loop.h for the design
// and its limits. Helper processes do the blocking; this proc only
// blocks reading the wake pipe. — Muse (ok machina)
#include "event_loop.h"

#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "r9_sys.h"

namespace r9 {
namespace {

// Wake-pipe frames: one header + up to kChunk payload bytes, sent in a
// single write so concurrent helpers cannot interleave a frame (pipe
// writes are atomic well past this size; qio MAXATOMIC is 64 KiB).
constexpr std::uint32_t kFrameData = 1;
constexpr std::uint32_t kFrameEof = 2; // EOF or read error on the fd
constexpr std::uint32_t kFrameTimer = 3;
constexpr std::size_t kChunk = 256;

struct FrameHeader {
    std::uint32_t kind;
    std::int32_t id; // watcher id, or timer generation
    std::uint32_t len;
};
static_assert(sizeof(FrameHeader) == 12);

bool write_all(int fd, const void* buf, std::size_t len) {
    const char* p = static_cast<const char*>(buf);
    while (len > 0) {
        long n = r9_write(fd, p, len);
        if (n <= 0) return false;
        p += n;
        len -= static_cast<std::size_t>(n);
    }
    return true;
}

bool read_exact(int fd, void* buf, std::size_t len) {
    char* p = static_cast<char*>(buf);
    while (len > 0) {
        long n = r9_read(fd, p, len);
        if (n <= 0) return false;
        p += n;
        len -= static_cast<std::size_t>(n);
    }
    return true;
}

bool write_frame(int wake_write, std::uint32_t kind, std::int32_t id, const char* data,
                 std::size_t len) {
    char buf[sizeof(FrameHeader) + kChunk];
    FrameHeader header{kind, id, static_cast<std::uint32_t>(len)};
    memcpy(buf, &header, sizeof(header));
    if (len > 0) memcpy(buf + sizeof(header), data, len);
    return write_all(wake_write, buf, sizeof(header) + len);
}

// Helper procs keep exactly the fds they need. Closing the inherited
// copies matters for EOF: a watcher helper that also held the source
// pipe's write end would keep it open forever and never see EOF.
// r9's fd table is 16 entries (port NOPEN); sweep past it for headroom,
// closing a bad fd is a harmless -1. Child-side only: the parent's
// table is a separate copy (RFFDG).
void close_all_except(int keep_a, int keep_b) {
    for (int fd = 0; fd < 256; ++fd) {
        if (fd != keep_a && fd != keep_b) r9_close(fd);
    }
}

// Watcher helper body, run in the forked child: blocking-read the fd,
// frame each chunk to the wake pipe, report EOF/error once, exit.
// Stack and r9_* calls only — no heap, no stdio, no destructors; the
// child leaves via _Exit and RFNOWAIT means nobody reaps it.
[[noreturn]] void watcher_helper(int fd, int wake_write, int watcher_id) {
    close_all_except(fd, wake_write);
    char buf[kChunk];
    for (;;) {
        long n = r9_read(fd, buf, sizeof(buf));
        if (n > 0) {
            if (!write_frame(wake_write, kFrameData, watcher_id, buf,
                             static_cast<std::size_t>(n)))
                _Exit(1);
            continue;
        }
        write_frame(wake_write, kFrameEof, watcher_id, nullptr, 0);
        _Exit(0);
    }
}

// Timer helper body: sleep to the deadline, wake the loop, exit. If
// the loop has moved on (generation superseded, loop destroyed), the
// wake is ignored or the write fails; either way this proc ends.
[[noreturn]] void timer_helper(int wake_write, std::uint32_t generation, long sleep_ms) {
    close_all_except(wake_write, -1);
    if (sleep_ms > 0) r9_sleep(sleep_ms);
    write_frame(wake_write, kFrameTimer, static_cast<std::int32_t>(generation), nullptr, 0);
    _Exit(0);
}

} // namespace

EventLoop::EventLoop() {
    int fds[2];
    if (r9_pipe(fds) == 0) {
        wake_read_ = fds[0];
        wake_write_ = fds[1];
    }
}

EventLoop::~EventLoop() {
    // Helpers blocked on a source fd linger until its EOF, then their
    // frame write fails against the closed wake pipe and they exit.
    if (wake_read_ >= 0) r9_close(wake_read_);
    if (wake_write_ >= 0) r9_close(wake_write_);
}

long EventLoop::now_ms() {
    timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return -1;
    return ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

void EventLoop::post(Callback fn, void* ctx) {
    if (fn) deferred_.push_back({fn, ctx});
}

int EventLoop::add_timer(long delay_ms, bool repeat, Callback fn, void* ctx) {
    if (!fn || delay_ms < 0 || (repeat && delay_ms == 0)) return -1;
    long now = now_ms();
    if (now < 0) return -1;
    int id = next_id_++;
    timers_.push_back({id, now + delay_ms, repeat ? delay_ms : 0, fn, ctx, true});
    return id;
}

bool EventLoop::cancel_timer(int id) {
    for (auto& t : timers_) {
        if (t.id == id && t.active) {
            t.active = false;
            return true;
        }
    }
    return false;
}

int EventLoop::watch_fd(int fd, FdCallback fn, void* ctx) {
    if (!valid() || fd < 0 || !fn) return -1;
    int id = next_id_++;
    int pid = r9_fork();
    if (pid < 0) return -1;
    if (pid == 0) watcher_helper(fd, wake_write_, id);
    watchers_.push_back({id, fd, fn, ctx, true});
    return id;
}

bool EventLoop::unwatch_fd(int id) {
    for (auto& w : watchers_) {
        if (w.id == id && w.active) {
            // Delivery stops here; the helper itself can only be
            // ended by EOF/error on the fd (see header limits, #152).
            w.active = false;
            return true;
        }
    }
    return false;
}

bool EventLoop::arm_timer_helper(long deadline_ms) {
    if (armed_deadline_ms_ == deadline_ms) return true; // helper already sleeping to it
    long now = now_ms();
    if (now < 0) return false;
    std::uint32_t generation = ++timer_generation_;
    int pid = r9_fork();
    if (pid < 0) return false;
    if (pid == 0) timer_helper(wake_write_, generation, deadline_ms - now);
    armed_deadline_ms_ = deadline_ms;
    return true;
}

int EventLoop::wait_for_frame() {
    FrameHeader header;
    if (!read_exact(wake_read_, &header, sizeof(header))) return -1;
    if (header.len > kChunk) return -1; // corrupt frame; cannot resync
    char buf[kChunk];
    if (header.len > 0 && !read_exact(wake_read_, buf, header.len)) return -1;

    if (header.kind == kFrameTimer) {
        if (static_cast<std::uint32_t>(header.id) == timer_generation_)
            armed_deadline_ms_ = -1; // the live helper is spent
        return 0; // stale generations are simply ignored
    }
    if (header.kind != kFrameData && header.kind != kFrameEof) return 0;
    for (auto& w : watchers_) {
        if (w.id != header.id || !w.active) continue;
        bool eof = header.kind == kFrameEof;
        if (eof) w.active = false; // dead before the callback runs
        w.fn(w.ctx, buf, header.len, eof);
        break;
    }
    return 0;
}

int EventLoop::exec() {
    if (!valid()) return -1;
    quit_ = false;
    while (!quit_) {
        // Deferred calls, snapshot: posts from callbacks wait for the
        // next iteration so they cannot starve timers/fd delivery.
        std::vector<Deferred> pending;
        pending.swap(deferred_);
        for (auto& d : pending) {
            d.fn(d.ctx);
            if (quit_) break;
        }
        if (quit_) break;

        // Due timers, earliest deadline first, id breaking ties.
        // Reschedule/deactivate before firing so a callback can
        // cancel itself or add timers without iterator hazards.
        for (;;) {
            long now = now_ms();
            if (now < 0) return -1;
            Timer* due = nullptr;
            for (auto& t : timers_) {
                if (!t.active || t.deadline_ms > now) continue;
                if (!due || t.deadline_ms < due->deadline_ms ||
                    (t.deadline_ms == due->deadline_ms && t.id < due->id))
                    due = &t;
            }
            if (!due) break;
            Callback fn = due->fn;
            void* ctx = due->ctx;
            if (due->period_ms > 0) {
                long missed = (now - due->deadline_ms) / due->period_ms;
                due->deadline_ms += due->period_ms * (missed + 1);
            } else {
                due->active = false;
            }
            fn(ctx);
            if (quit_) break;
        }
        if (quit_) break;
        if (!deferred_.empty()) continue;

        bool have_timer = false;
        bool have_watcher = false;
        long nearest = -1;
        for (auto& t : timers_) {
            if (!t.active) continue;
            have_timer = true;
            if (nearest < 0 || t.deadline_ms < nearest) nearest = t.deadline_ms;
        }
        for (auto& w : watchers_) have_watcher = have_watcher || w.active;
        if (!have_timer && !have_watcher) break; // nothing to wait for

        if (have_timer) {
            long now = now_ms();
            if (now < 0) return -1;
            if (nearest <= now) continue; // due; fire at the top
            if (!arm_timer_helper(nearest)) {
                if (have_watcher) return -1; // cannot wait honestly
                r9_sleep(nearest - now); // timers-only fallback
                continue;
            }
        }
        if (wait_for_frame() < 0) return -1;
    }
    return 0;
}

} // namespace r9
