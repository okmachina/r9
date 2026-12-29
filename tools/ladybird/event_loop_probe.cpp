// Guest proof for the LibCore-shaped event loop (#151): runs in the
// aarch64 smoke as /bin/cxxloop, exact output asserted in xtask.
// Three phases, each a fresh loop: deferred + timer ordering/cancel,
// repeating + zero-delay timers, and fd data/EOF delivery through a
// pipe written by a timer callback. Assertions are on causal order
// (which the loop guarantees), not wall-clock durations.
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

} // namespace

extern "C" void main(int /*argc*/, const char* const* /*argv*/) {
    phase_deferred_and_timers();
    phase_repeating_timer();
    phase_fd_watcher();
    marker("cxxloop: event loop ok\n");
}
