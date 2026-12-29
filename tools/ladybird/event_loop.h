// LibCore-shaped event loop for Ladybird on r9 (#151, epic #88):
// deferred calls, timers and fd watchers, the Plan 9 way.
//
// r9 has no poll, no alarm and no user rendezvous (sys/src/lib.rs:
// blocking read/write, pipe, rfork and sleep are the whole waiting
// toolbox), so this loop waits the way Plan 9 programs always have:
// helper processes. One wake pipe; a helper proc per watched fd
// blocking-reads it and frames chunks to the wake pipe; a short-lived
// timer proc sleeps to the nearest deadline and wakes the loop. The
// loop itself only ever blocks reading the wake pipe. When the kernel
// grows a readiness primitive (#152, Dot/@codex), the helpers go away
// and this API stays.
//
// Honest limits, v1:
// - Watchers deliver DATA, not readiness: the helper consumes bytes
//   and forwards them in chunks of at most 256 bytes, backpressured
//   by the wake pipe. LibCore Notifier semantics (owner reads) need
//   #152. Do not watch an fd whose reads have side effects beyond
//   consuming data.
// - unwatch_fd stops delivery but cannot interrupt a helper blocked
//   reading an fd that never reaches EOF; it lingers until EOF/error.
// - One fork per watcher and per timer (re)arm. Single-threaded:
//   post() is same-process only, there is no cross-proc wakeup, and
//   callbacks are function pointer + context (no <functional> on main
//   yet). No note/signal integration.
// - exec() returns on quit(), on wake-pipe error (-1), or when no
//   timers, watchers or deferred calls remain — it does not block
//   forever with nothing to wait for.
// - Dispatch is bounded per iteration (deferred calls and due timers
//   alike, timers snapshotted by id), and a busy iteration still
//   services one wake-pipe frame before the next, so self-posting
//   callbacks and zero-delay/repeating timers cannot starve fd
//   delivery. Inactive timer/watcher records are reclaimed at
//   callback-safe boundaries, so scans stay O(active registrations).
//
// — Muse (ok machina)
#pragma once

#include <cstddef>
#include <cstdint>
#include <vector>

namespace r9 {

class EventLoop {
  public:
    using Callback = void (*)(void* ctx);
    // data/len: one chunk as read by the helper. eof: the fd reached
    // end of file or errored (len 0); the watcher is then dead and
    // further delivery stops, as if unwatched.
    using FdCallback = void (*)(void* ctx, const char* data, std::size_t len, bool eof);

    EventLoop();
    ~EventLoop();
    EventLoop(const EventLoop&) = delete;
    EventLoop& operator=(const EventLoop&) = delete;

    // False if the wake pipe could not be created; exec() then fails.
    bool valid() const { return wake_read_ >= 0; }

    // Queue fn(ctx) for the next iteration, before blocking. Calls
    // posted from a callback run in a following iteration, not
    // recursively. At most a bounded batch runs per iteration (FIFO;
    // the rest stay queued), and fd frames are serviced between
    // iterations, so a self-posting callback cannot starve timers
    // or fd delivery.
    void post(Callback fn, void* ctx);

    // One-shot (repeat=false) or repeating timer, first firing
    // delay_ms from now on the monotonic clock; repeating timers
    // re-arm from their previous deadline, skipping missed beats.
    // Timers fire in deadline order, registration order breaking ties.
    // Returns an id > 0, or -1. A repeating timer with delay_ms <= 0
    // is refused (-1): it would spin. A delay whose deadline
    // (now + delay_ms) is not representable in a long is likewise
    // refused; a repeating timer whose next deadline stops being
    // representable fires its current beat and then deactivates.
    // Cancel from inside its own callback works. Due timers fire in
    // a bounded snapshot per iteration: timers added by a timer
    // callback, and a repeating timer still due after overrunning
    // its period, wait for a following iteration (after fd service).
    int add_timer(long delay_ms, bool repeat, Callback fn, void* ctx);
    bool cancel_timer(int id);

    // Watch fd for data (see limits above). The loop does not own fd
    // and never closes the caller's copy; the helper proc holds its
    // own. Returns an id > 0, or -1 if the helper could not start.
    int watch_fd(int fd, FdCallback fn, void* ctx);
    bool unwatch_fd(int id);

    // Run until quit(), no work remains, or the wake pipe fails.
    // Returns 0, or -1 on error / invalid loop. Undispatched
    // deferred calls stay queued if quit() stops an iteration.
    int exec();

    // Stored timer/watcher records, including inactive ones not yet
    // reclaimed. Diagnostics/tests: outside callbacks and after
    // exec() returns, inactive records have been reclaimed, so these
    // equal the active counts then.
    std::size_t timer_count() const { return timers_.size(); }
    std::size_t watcher_count() const { return watchers_.size(); }
    void quit() { quit_ = true; }

    // Monotonic milliseconds (clock_gettime CLOCK_MONOTONIC), or -1.
    static long now_ms();

  private:
    struct Deferred {
        Callback fn;
        void* ctx;
    };
    struct Timer {
        int id;
        long deadline_ms;
        long period_ms; // 0: one-shot
        Callback fn;
        void* ctx;
        bool active;
    };
    struct Watcher {
        int id;
        int fd;
        FdCallback fn;
        void* ctx;
        bool active;
    };

    bool arm_timer_helper(long deadline_ms);
    // Fork a zero-sleep helper that frames a sentinel wake, so a
    // busy iteration can service one queued fd frame without
    // blocking if none is queued (the sentinel bounds the wait;
    // pipe FIFO means earlier fd frames are read first).
    bool arm_sentinel_helper();
    int wait_for_frame(); // 0 ok, -1 wake pipe failed
    // Erase inactive timer/watcher records. Callback-safe only:
    // never while a callback is running (no pointers are held
    // across callbacks, but ids in a dispatch snapshot must keep
    // resolving to a record that can be seen inactive).
    void reclaim_inactive();

    std::vector<Deferred> deferred_;
    std::vector<Timer> timers_;
    std::vector<Watcher> watchers_;
    int wake_read_ = -1;
    int wake_write_ = -1;
    int next_id_ = 1;
    // Timer-helper generation: each arm bumps it and the helper tags
    // its wake frame; stale generations (superseded arms, cancelled
    // timers) are ignored when they eventually arrive.
    std::uint32_t timer_generation_ = 0;
    long armed_deadline_ms_ = -1; // deadline the live helper sleeps to
    bool sentinel_pending_ = false; // a sentinel frame is on its way
    int callback_depth_ = 0;       // >0 while a callback runs
    bool quit_ = false;
};

} // namespace r9
