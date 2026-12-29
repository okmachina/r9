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
constexpr std::uint32_t kFrameSentinel = 4; // busy-loop fd service bound
// Bounded dispatch per exec() iteration: a callback that re-posts
// itself, adds zero-delay timers, or overruns a repeating period can
// delay fd delivery by at most one batch plus one frame service,
// never starve it (Dot review on #153).
constexpr std::size_t kMaxDeferredPerIteration = 64;
constexpr std::size_t kMaxTimersPerIteration = 64;
constexpr std::size_t kChunk = 256;
// Longest single r9_sleep: the kernel converts ms to counter counts
// (saturating at u64::MAX) and adds the current counter unchecked
// (#159), so a representable-but-huge delay (LONG_MAX/2 ms) would
// overflow that add and panic the debug kernel. One day of counts
// overflows only at a counter frequency above ~2e14 Hz or within a
// day of counter wrap, neither of which r9's clocks approach;
// longer waits chunk (Codex/Dot review on #153).
constexpr long kMaxSleepChunkMs = 24L * 60 * 60 * 1000;

// Sleep at least sleep_ms, in kernel-safe chunks. r9_sleep sleeps at
// least its argument, so subtracting whole chunks never wakes early;
// per-chunk overshoot only delays a >1-day deadline slightly, and
// exec() rechecks the deadline when the frame arrives.
void sleep_chunked(long sleep_ms) {
    while (sleep_ms > 0) {
        long chunk = sleep_ms < kMaxSleepChunkMs ? sleep_ms : kMaxSleepChunkMs;
        r9_sleep(chunk);
        sleep_ms -= chunk;
    }
}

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
// wake is ignored or the write fails; either way this proc ends. The
// sentinel variant (sleep 0, kFrameSentinel) bounds a busy loop's
// fd-frame service wait without touching timer generations.
[[noreturn]] void timer_helper(int wake_write, std::uint32_t kind, std::int32_t id,
                               long sleep_ms) {
    close_all_except(wake_write, -1);
    sleep_chunked(sleep_ms);
    write_frame(wake_write, kind, id, nullptr, 0);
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
    if (ts.tv_sec < 0 || ts.tv_sec > (__LONG_MAX__ - 999) / 1000) return -1;
    return ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

void EventLoop::post(Callback fn, void* ctx) {
    if (fn) deferred_.push_back({fn, ctx});
}

int EventLoop::add_timer(long delay_ms, bool repeat, Callback fn, void* ctx) {
    if (!fn || delay_ms < 0 || (repeat && delay_ms == 0)) return -1;
    long now = now_ms();
    if (now < 0) return -1;
    // Reject unrepresentable deadlines (e.g. LONG_MAX) instead of
    // signed-overflowing now + delay_ms into the past.
    if (delay_ms > __LONG_MAX__ - now) return -1;
    int id = next_id_++;
    timers_.push_back({id, now + delay_ms, repeat ? delay_ms : 0, fn, ctx, true});
    return id;
}

bool EventLoop::cancel_timer(int id) {
    for (auto& t : timers_) {
        if (t.id == id && t.active) {
            t.active = false;
            if (callback_depth_ == 0) reclaim_inactive();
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
            if (callback_depth_ == 0) reclaim_inactive();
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
    if (pid == 0)
        timer_helper(wake_write_, kFrameTimer, static_cast<std::int32_t>(generation),
                     deadline_ms - now);
    armed_deadline_ms_ = deadline_ms;
    return true;
}

bool EventLoop::arm_sentinel_helper() {
    if (sentinel_pending_) return true; // one already bounds the wait
    int pid = r9_fork();
    if (pid < 0) return false;
    if (pid == 0) timer_helper(wake_write_, kFrameSentinel, 0, 0);
    sentinel_pending_ = true;
    return true;
}

void EventLoop::reclaim_inactive() {
    std::size_t keep = 0;
    for (std::size_t i = 0; i < timers_.size(); ++i)
        if (timers_[i].active) timers_[keep++] = timers_[i];
    timers_.resize(keep);
    keep = 0;
    for (std::size_t i = 0; i < watchers_.size(); ++i)
        if (watchers_[i].active) watchers_[keep++] = watchers_[i];
    watchers_.resize(keep);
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
    if (header.kind == kFrameSentinel) {
        sentinel_pending_ = false;
        return 0;
    }
    if (header.kind != kFrameData && header.kind != kFrameEof) return 0;
    for (auto& w : watchers_) {
        if (w.id != header.id || !w.active) continue;
        bool eof = header.kind == kFrameEof;
        if (eof) w.active = false; // dead before the callback runs
        // Copy out before calling: the callback may watch/unwatch,
        // reallocating watchers_ under us.
        FdCallback fn = w.fn;
        void* ctx = w.ctx;
        ++callback_depth_;
        fn(ctx, buf, header.len, eof);
        --callback_depth_;
        break;
    }
    return 0;
}

int EventLoop::exec() {
    if (!valid()) return -1;
    quit_ = false;
    while (!quit_) {
        reclaim_inactive(); // callback-safe boundary

        // Deferred calls: bounded FIFO batch. Posts from callbacks
        // append behind everything already queued and run in a
        // following iteration, never recursively; undispatched
        // calls stay queued if quit() stops the batch.
        {
            std::size_t batch = deferred_.size();
            if (batch > kMaxDeferredPerIteration) batch = kMaxDeferredPerIteration;
            std::size_t done = 0;
            for (; done < batch && !quit_; ++done) {
                Deferred d = deferred_[done]; // copy: post() may realloc
                ++callback_depth_;
                d.fn(d.ctx);
                --callback_depth_;
            }
            std::size_t keep = deferred_.size() - done;
            for (std::size_t i = 0; i < keep; ++i) deferred_[i] = deferred_[done + i];
            deferred_.resize(keep);
        }
        if (quit_) break;

        // Due timers: bounded snapshot of ids, earliest deadline
        // first, id breaking ties. Each timer fires at most once
        // per iteration, so a zero-delay timer chain and a
        // repeating timer overrunning its period both yield to fd
        // service (below) instead of spinning in this phase; timers
        // added by callbacks wait for a following iteration.
        {
            long now = now_ms();
            if (now < 0) return -1;
            int due_ids[kMaxTimersPerIteration];
            std::size_t due_count = 0;
            while (due_count < kMaxTimersPerIteration) {
                const Timer* best = nullptr;
                for (auto& t : timers_) {
                    if (!t.active || t.deadline_ms > now) continue;
                    bool picked = false;
                    for (std::size_t i = 0; i < due_count; ++i)
                        if (due_ids[i] == t.id) picked = true;
                    if (picked) continue;
                    if (!best || t.deadline_ms < best->deadline_ms ||
                        (t.deadline_ms == best->deadline_ms && t.id < best->id))
                        best = &t;
                }
                if (!best) break;
                due_ids[due_count++] = best->id;
            }
            for (std::size_t i = 0; i < due_count && !quit_; ++i) {
                Timer* due = nullptr;
                for (auto& t : timers_)
                    if (t.id == due_ids[i] && t.active) due = &t;
                if (!due) continue;
                Callback fn = due->fn;
                void* ctx = due->ctx;
                // Reschedule/deactivate before firing so a callback
                // can cancel itself. Rearm arithmetic is checked:
                // an unrepresentable next deadline deactivates the
                // timer after this beat instead of overflowing.
                if (due->period_ms > 0) {
                    long at = now_ms();
                    if (at < due->deadline_ms) at = due->deadline_ms;
                    long missed = (at - due->deadline_ms) / due->period_ms;
                    long advance = 0;
                    long next = 0;
                    if (missed == __LONG_MAX__ ||
                        __builtin_mul_overflow(due->period_ms, missed + 1, &advance) ||
                        __builtin_add_overflow(due->deadline_ms, advance, &next)) {
                        due->active = false;
                    } else {
                        due->deadline_ms = next;
                    }
                } else {
                    due->active = false;
                }
                ++callback_depth_;
                fn(ctx);
                --callback_depth_;
            }
        }
        if (quit_) break;

        bool have_timer = false;
        bool have_watcher = false;
        bool timer_due = false;
        long nearest = -1;
        long now = now_ms();
        if (now < 0) return -1;
        for (auto& t : timers_) {
            if (!t.active) continue;
            have_timer = true;
            if (t.deadline_ms <= now) timer_due = true;
            if (nearest < 0 || t.deadline_ms < nearest) nearest = t.deadline_ms;
        }
        for (auto& w : watchers_) have_watcher = have_watcher || w.active;
        bool ready_work = !deferred_.empty() || timer_due;
        if (!ready_work && !have_timer && !have_watcher) break;

        if (ready_work) {
            // Work is ready now, so do not block waiting for fd
            // data — but do service one already-queued frame
            // before the next batch, or self-posting/zero-delay
            // work would starve fd delivery forever. A sentinel
            // helper bounds the wait when no frame is queued;
            // pipe FIFO delivers earlier fd frames first, and any
            // fd frame is reached within a bounded number of
            // iterations (one frame consumed per iteration).
            if (have_watcher) {
                if (!arm_sentinel_helper()) return -1;
                if (wait_for_frame() < 0) return -1;
            }
            continue;
        }

        if (have_timer) {
            if (!arm_timer_helper(nearest)) {
                if (have_watcher) return -1;
                sleep_chunked(nearest - now); // timers-only fallback
                continue;
            }
        }
        if (wait_for_frame() < 0) return -1;
    }
    reclaim_inactive();
    return 0;
}

} // namespace r9
