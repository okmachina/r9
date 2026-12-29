// Guest proof for the LibCore-shaped event loop (#151): runs in the
// aarch64 smoke as /bin/cxxloop, exact output asserted in xtask.
// Phases, each a fresh loop: deferred + timer ordering/cancel,
// repeating + zero-delay timers, fd data/EOF delivery through a
// pipe written by a timer callback, fd fairness against
// self-posting / zero-delay / overrunning work (Dot review on
// #153), timer overflow + inactive-record reclamation, and
// arm/cancel churn of huge timers leaking no process (Dot review
// on #153: timers wait in r9_waitread, they fork no helper).
// Assertions are on causal order / bounded counts (which the loop
// guarantees), not wall-clock durations.
// — Muse (ok machina)
#include <cstddef>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <string_view>

#include "event_loop.h"
#include "r9_sys.h"

namespace {

[[noreturn]] void fail(const char* msg) {
    fputs(msg, stderr);
    fputc('\n', stderr);
    abort();
}

void marker(std::string_view s) {
    if (fwrite(s.data(), 1, s.size(), stdout) != s.size()) fail("cxxloop: write failed");
}

// Event sequence recorder: callbacks append their letter, the phase
// asserts the exact string afterwards.
struct Seq {
    char buf[32] = {};
    std::size_t n = 0;
    void add(char c) {
        if (n + 1 >= sizeof(buf)) fail("cxxloop: sequence overflow");
        buf[n++] = c;
        buf[n] = '\0';
    }
    bool is(const char* want) const { return strcmp(buf, want) == 0; }
};

struct Letter {
    Seq* seq;
    char c;
    r9::EventLoop* loop = nullptr; // quit after recording, if set
};

void record(void* ctx) {
    auto* l = static_cast<Letter*>(ctx);
    l->seq->add(l->c);
    if (l->loop) l->loop->quit();
}

// B posts C: snapshot semantics mean C runs next iteration, after B,
// never recursively inside B.
struct Poster {
    Seq* seq;
    r9::EventLoop* loop;
    Letter* next;
};
void post_next(void* ctx) {
    auto* p = static_cast<Poster*>(ctx);
    p->seq->add('B');
    p->loop->post(record, p->next);
}

void phase_deferred_and_timers() {
    r9::EventLoop loop;
    if (!loop.valid()) fail("cxxloop: loop invalid");
    Seq seq;
    Letter a{&seq, 'A'}, c{&seq, 'C'}, early{&seq, 'E'}, late{&seq, 'L', &loop};
    Letter cancelled{&seq, 'X'};
    Poster b{&seq, &loop, &c};
    loop.post(record, &a);
    loop.post(post_next, &b);
    // Registered late-first: deadline order, not registration order.
    if (loop.add_timer(60, false, record, &late) < 0) fail("cxxloop: add late timer");
    if (loop.add_timer(15, false, record, &early) < 0) fail("cxxloop: add early timer");
    int doomed = loop.add_timer(30, false, record, &cancelled);
    if (doomed < 0 || !loop.cancel_timer(doomed)) fail("cxxloop: cancel timer");
    if (loop.cancel_timer(doomed)) fail("cxxloop: double cancel accepted");
    if (loop.exec() != 0) fail("cxxloop: exec phase 1");
    if (!seq.is("ABCEL")) fail("cxxloop: deferred/timer order wrong");
    marker("cxxloop: deferred+timer order ok\n");
}

struct Repeater {
    r9::EventLoop* loop;
    int timer_id = -1;
    int count = 0;
    bool zero_fired_first = false;
};
void on_zero(void* ctx) {
    auto* r = static_cast<Repeater*>(ctx);
    r->zero_fired_first = r->count == 0;
}
void on_repeat(void* ctx) {
    auto* r = static_cast<Repeater*>(ctx);
    if (++r->count == 3 && !r->loop->cancel_timer(r->timer_id))
        fail("cxxloop: self-cancel failed");
    // No quit(): after self-cancel nothing remains, exec() returns.
}

void phase_repeating_timer() {
    r9::EventLoop loop;
    if (!loop.valid()) fail("cxxloop: loop invalid");
    Repeater r{&loop};
    if (loop.add_timer(0, false, on_zero, &r) < 0) fail("cxxloop: add zero timer");
    r.timer_id = loop.add_timer(15, true, on_repeat, &r);
    if (r.timer_id < 0) fail("cxxloop: add repeating timer");
    if (loop.add_timer(0, true, on_zero, &r) >= 0) fail("cxxloop: zero repeat accepted");
    long start = r9::EventLoop::now_ms();
    if (loop.exec() != 0) fail("cxxloop: exec phase 2");
    long elapsed = r9::EventLoop::now_ms() - start;
    if (!r.zero_fired_first || r.count != 3) fail("cxxloop: repeating timer wrong");
    if (elapsed < 40) fail("cxxloop: repeating timer fired early");
    marker("cxxloop: repeating timer ok\n");
}

struct FdPhase {
    r9::EventLoop* loop;
    int write_fd;
    char got[16] = {};
    std::size_t got_n = 0;
    bool eof = false;
    bool unwatched_delivered = false;
};
void on_fd(void* ctx, const char* data, std::size_t len, bool eof) {
    auto* p = static_cast<FdPhase*>(ctx);
    if (eof) {
        p->eof = true;
        p->loop->quit();
        return;
    }
    if (p->got_n + len >= sizeof(p->got)) fail("cxxloop: fd data overflow");
    memcpy(p->got + p->got_n, data, len);
    p->got_n += len;
    p->got[p->got_n] = '\0';
    if (strcmp(p->got, "ping") == 0) {
        // Closing the only write end (the helper holds no copy: it
        // closed every inherited fd but its two) must produce EOF.
        if (r9_close(p->write_fd) != 0) fail("cxxloop: close write end");
        p->write_fd = -1;
    }
}
void on_unwatched(void* ctx, const char*, std::size_t, bool) {
    static_cast<FdPhase*>(ctx)->unwatched_delivered = true;
}
void write_ping(void* ctx) {
    auto* p = static_cast<FdPhase*>(ctx);
    if (r9_write(p->write_fd, "ping", 4) != 4) fail("cxxloop: write ping");
}

void phase_fd_watcher() {
    r9::EventLoop loop;
    if (!loop.valid()) fail("cxxloop: loop invalid");
    int source[2];
    int ignored[2];
    if (r9_pipe(source) != 0 || r9_pipe(ignored) != 0) fail("cxxloop: pipe");
    FdPhase p{&loop, source[1]};
    if (loop.watch_fd(source[0], on_fd, &p) < 0) fail("cxxloop: watch fd");
    int doomed = loop.watch_fd(ignored[0], on_unwatched, &p);
    if (doomed < 0 || !loop.unwatch_fd(doomed)) fail("cxxloop: unwatch fd");
    if (r9_write(ignored[1], "x", 1) != 1) fail("cxxloop: write ignored");
    if (loop.add_timer(20, false, write_ping, &p) < 0) fail("cxxloop: add ping timer");
    // Safety net: if EOF never arrives the loop still ends, and the
    // assertions below fail the transcript instead of hanging smoke.
    Letter bail{nullptr, '!', &loop};
    Seq dummy;
    bail.seq = &dummy;
    if (loop.add_timer(3000, false, record, &bail) < 0) fail("cxxloop: add bail timer");
    if (loop.exec() != 0) fail("cxxloop: exec phase 3");
    if (!p.eof || strcmp(p.got, "ping") != 0) fail("cxxloop: fd watcher wrong");
    if (p.unwatched_delivered) fail("cxxloop: unwatched fd delivered");
    r9_close(source[0]);
    r9_close(ignored[0]);
    r9_close(ignored[1]);
    marker("cxxloop: fd watcher ok\n");
}

// Fairness (Dot review on #153): work that is always ready must not
// starve a queued fd frame. Each callback chain is capped at 1000
// and quits there, so a starving loop fails the assertion instead
// of hanging the smoke; a fair loop delivers the fd within a small
// bounded count (one bounded batch + one frame service).
struct Fair {
    r9::EventLoop* loop;
    int write_fd = -1;
    int count = 0;
    int fd_at = -1;
};
void fair_fd(void* ctx, const char*, std::size_t, bool eof) {
    auto* f = static_cast<Fair*>(ctx);
    if (!eof) {
        f->fd_at = f->count;
        f->loop->quit();
    }
}
void self_post(void* ctx) {
    auto* f = static_cast<Fair*>(ctx);
    if (++f->count < 1000)
        f->loop->post(self_post, f);
    else
        f->loop->quit();
}
void zero_chain(void* ctx) {
    auto* f = static_cast<Fair*>(ctx);
    if (++f->count < 1000) {
        if (f->loop->add_timer(0, false, zero_chain, f) < 0)
            fail("cxxloop: zero-chain add");
    } else {
        f->loop->quit();
    }
}
// Repeating timer whose callback overruns its period (30ms sleep,
// 10ms period): first beat queues fd data, then overruns. The fd
// must interleave within a bounded number of beats.
void overrun(void* ctx) {
    auto* f = static_cast<Fair*>(ctx);
    if (++f->count == 1 && r9_write(f->write_fd, "ping", 4) != 4)
        fail("cxxloop: overrun write");
    r9_sleep(30);
    if (f->count >= 100) f->loop->quit();
}

void phase_fairness() {
    for (int mode = 0; mode < 3; ++mode) {
        r9::EventLoop loop;
        if (!loop.valid()) fail("cxxloop: loop invalid");
        int source[2];
        if (r9_pipe(source) != 0) fail("cxxloop: pipe");
        Fair f{&loop, source[1]};
        if (loop.watch_fd(source[0], fair_fd, &f) < 0) fail("cxxloop: watch fd");
        if (mode != 2 && r9_write(source[1], "ping", 4) != 4)
            fail("cxxloop: queue ping"); // fd frame queued before exec
        if (mode == 0) {
            loop.post(self_post, &f);
        } else if (mode == 1) {
            if (loop.add_timer(0, false, zero_chain, &f) < 0)
                fail("cxxloop: zero-chain timer");
        } else {
            if (loop.add_timer(10, true, overrun, &f) < 0)
                fail("cxxloop: overrun timer");
        }
        if (loop.exec() != 0) fail("cxxloop: exec fairness");
        if (f.fd_at < 0 || f.fd_at > 32) fail("cxxloop: fd starved by ready work");
        r9_close(source[0]);
        r9_close(source[1]);
    }
    marker("cxxloop: fd fairness ok\n");
}

void noop(void*) {}

struct Canceller {
    r9::EventLoop* loop;
    int victim_id = -1;
};
void cancel_victim(void* ctx) {
    auto* c = static_cast<Canceller*>(ctx);
    if (!c->loop->cancel_timer(c->victim_id)) fail("cxxloop: cancel victim");
}

struct HugeTimer {
    r9::EventLoop* loop;
    int victim_id = -1;
    bool eof_seen = false;
};
void cancel_huge_on_eof(void* ctx, const char*, std::size_t, bool eof) {
    auto* h = static_cast<HugeTimer*>(ctx);
    if (!eof) return;
    h->eof_seen = true;
    if (!h->loop->cancel_timer(h->victim_id))
        fail("cxxloop: huge timer fired or vanished before EOF");
    h->loop->quit();
}

void phase_overflow_and_reclaim() {
    r9::EventLoop loop;
    if (!loop.valid()) fail("cxxloop: loop invalid");
    if (loop.add_timer(__LONG_MAX__, false, noop, nullptr) >= 0)
        fail("cxxloop: LONG_MAX timer accepted");
    if (loop.add_timer(__LONG_MAX__, true, noop, nullptr) >= 0)
        fail("cxxloop: LONG_MAX repeating timer accepted");
    if (loop.add_timer(__LONG_MAX__ - 1, false, noop, nullptr) >= 0)
        fail("cxxloop: near-LONG_MAX timer accepted");
    if (loop.timer_count() != 0) fail("cxxloop: refused timer recorded");
    // A representable but huge delay (LONG_MAX/2) passes the deadline
    // check, so exec() waits on it; the wait must chunk instead of
    // overflowing the kernel timer-add (#159) or the waitread
    // timeout bound. The watcher's EOF wakes exec(), which cancels
    // the huge timer; no helper process is forked for it, so the
    // cancel leaves nothing alive behind it (churn phase below).
    {
        int source[2];
        if (r9_pipe(source) != 0) fail("cxxloop: pipe");
        HugeTimer h{&loop};
        if (loop.watch_fd(source[0], cancel_huge_on_eof, &h) < 0)
            fail("cxxloop: watch for huge timer");
        r9_close(source[1]); // watcher helper frames EOF at once
        h.victim_id = loop.add_timer(__LONG_MAX__ / 2, false, noop, nullptr);
        if (h.victim_id < 0) fail("cxxloop: huge timer refused");
        if (loop.exec() != 0) fail("cxxloop: exec huge timer");
        if (!h.eof_seen) fail("cxxloop: EOF not delivered beside huge timer");
        if (loop.timer_count() != 0 || loop.watcher_count() != 0)
            fail("cxxloop: huge timer/watcher not reclaimed");
        r9_close(source[0]);
    }
    for (int i = 0; i < 200; ++i) {
        int id = loop.add_timer(10000, false, noop, nullptr);
        if (id < 0 || !loop.cancel_timer(id)) fail("cxxloop: add/cancel cycle");
        if (loop.timer_count() != 0) fail("cxxloop: cancelled timer not reclaimed");
    }
    for (int i = 0; i < 20; ++i) {
        if (loop.add_timer(0, false, noop, nullptr) < 0) fail("cxxloop: drain timer");
        if (loop.exec() != 0) fail("cxxloop: exec drain");
        if (loop.timer_count() != 0) fail("cxxloop: fired timer not reclaimed");
    }
    Canceller c{&loop};
    c.victim_id = loop.add_timer(10000, false, noop, nullptr);
    if (c.victim_id < 0) fail("cxxloop: victim timer");
    if (loop.add_timer(0, false, cancel_victim, &c) < 0) fail("cxxloop: canceller timer");
    if (loop.exec() != 0) fail("cxxloop: exec canceller");
    if (loop.timer_count() != 0) fail("cxxloop: callback-cancelled timer not reclaimed");
    Fair f{&loop};
    for (int i = 0; i < 10; ++i) {
        int source[2];
        if (r9_pipe(source) != 0) fail("cxxloop: pipe");
        int id = loop.watch_fd(source[0], fair_fd, &f);
        if (id < 0 || !loop.unwatch_fd(id)) fail("cxxloop: watch/unwatch cycle");
        if (loop.watcher_count() != 0) fail("cxxloop: unwatched watcher not reclaimed");
        r9_close(source[0]);
        r9_close(source[1]);
    }
    int source[2];
    if (r9_pipe(source) != 0) fail("cxxloop: pipe");
    if (loop.watch_fd(source[0], fair_fd, &f) < 0) fail("cxxloop: watch for EOF");
    r9_close(source[1]);
    if (loop.exec() != 0) fail("cxxloop: exec EOF reclaim");
    if (loop.watcher_count() != 0) fail("cxxloop: EOF watcher not reclaimed");
    r9_close(source[0]);
    marker("cxxloop: overflow+reclaim ok\n");
}

// Live processes, counted from /proc directory records (9P stat
// records; a numeric name is a pid directory, as ps reads them).
// The regression below is only meaningful if this really counts:
// a malformed listing or an empty one fails the probe.
int count_live_procs() {
    static unsigned char buf[16384];
    FILE* f = fopen("/proc", "r");
    if (!f) fail("cxxloop: open /proc");
    std::size_t n = 0;
    for (;;) {
        if (n == sizeof(buf)) fail("cxxloop: /proc listing overflow");
        std::size_t got = fread(buf + n, 1, sizeof(buf) - n, f);
        if (got == 0) break;
        n += got;
    }
    if (fclose(f) != 0) fail("cxxloop: close /proc");
    int procs = 0;
    std::size_t off = 0;
    while (off + 2 <= n) {
        std::size_t size = buf[off] | (static_cast<std::size_t>(buf[off + 1]) << 8);
        // Record body: type/dev/qid/mode/times/length (39 bytes,
        // as user/libc dir::parse_record walks it), then the name
        // as a length-prefixed string.
        if (size < 41 || off + 2 + size > n) fail("cxxloop: /proc record malformed");
        const unsigned char* body = buf + off + 2;
        std::size_t name_len = body[39] | (static_cast<std::size_t>(body[40]) << 8);
        if (41 + name_len > size) fail("cxxloop: /proc name malformed");
        bool numeric = name_len > 0;
        for (std::size_t i = 0; i < name_len; ++i)
            if (body[41 + i] < '0' || body[41 + i] > '9') numeric = false;
        if (numeric) ++procs;
        off += 2 + size;
    }
    if (off != n || procs == 0) fail("cxxloop: /proc listing empty");
    return procs;
}

// Arm/cancel churn of huge timers must leak no live process or pipe
// reference (Dot review on #153). The old forked timer helper
// retained the wake pipe and slept through day-sized chunks for
// ~146M years after cancel_timer, so 32 rounds would leave 32 extra
// processes; timers now wait in r9_waitread and fork nothing. Half
// the rounds cancel from a watcher EOF wake, half from a short
// timer expiring beside the huge one. Settling sleeps let legit
// watcher helpers (EOF frame written, then _Exit) finish before
// each count; the small slack absorbs a transient, never 32.
void phase_timer_churn_no_leak() {
    r9_sleep(50);
    int before = count_live_procs();
    for (int i = 0; i < 32; ++i) {
        r9::EventLoop loop;
        if (!loop.valid()) fail("cxxloop: loop invalid");
        if (i % 2 == 0) {
            int source[2];
            if (r9_pipe(source) != 0) fail("cxxloop: pipe");
            HugeTimer h{&loop};
            if (loop.watch_fd(source[0], cancel_huge_on_eof, &h) < 0)
                fail("cxxloop: watch for churn");
            r9_close(source[1]);
            h.victim_id = loop.add_timer(__LONG_MAX__ / 2, false, noop, nullptr);
            if (h.victim_id < 0) fail("cxxloop: churn huge timer refused");
            if (loop.exec() != 0) fail("cxxloop: exec churn EOF");
            if (!h.eof_seen) fail("cxxloop: churn EOF not delivered");
            r9_close(source[0]);
        } else {
            Canceller c{&loop};
            c.victim_id = loop.add_timer(__LONG_MAX__ / 2, false, noop, nullptr);
            if (c.victim_id < 0) fail("cxxloop: churn huge timer refused");
            if (loop.add_timer(5, false, cancel_victim, &c) < 0)
                fail("cxxloop: churn canceller timer");
            if (loop.exec() != 0) fail("cxxloop: exec churn timer");
        }
        if (loop.timer_count() != 0 || loop.watcher_count() != 0)
            fail("cxxloop: churn records not reclaimed");
    }
    r9_sleep(50);
    int after = count_live_procs();
    if (after > before + 2) fail("cxxloop: cancelled huge timers leaked processes");
    marker("cxxloop: timer churn no leak ok\n");
}

} // namespace

extern "C" void main(int /*argc*/, const char* const* /*argv*/) {
    phase_deferred_and_timers();
    phase_repeating_timer();
    phase_fd_watcher();
    phase_fairness();
    phase_overflow_and_reclaim();
    phase_timer_churn_no_leak();
    marker("cxxloop: event loop ok\n");
}
