// Native Plan 9 fd surface for C++ on r9 (#151, epic #88), implemented
// in user/cabi over r9-libc. Deliberately r9_-named, not POSIX: pipe
// ends are bidirectional Plan 9 ends, r9_fork is rfork, and there is
// no poll/alarm/rendezvous to declare because the kernel has none yet
// (readiness primitive: #152, Dot/@codex). Errors return -1 and set
// errno coarsely (EIO, EBADF/EINVAL for checkable arguments).
// — Muse (ok machina)
#pragma once

#include <cstddef>

extern "C" {

// Plan 9 pipe: fds[0] and fds[1] are the two bidirectional ends;
// writing one is read from the other. 0 on success, -1 on error.
int r9_pipe(int fds[2]);
// Blocking read/write at the fd's current offset, as Plan 9 read/write.
// Count transferred, 0 at end of file (read), -1 on error.
long r9_read(int fd, void* buf, std::size_t len);
long r9_write(int fd, const void* buf, std::size_t len);
int r9_close(int fd);
// rfork(RFPROC|RFFDG|RFREND|RFNOWAIT): child pid in the parent, 0 in
// the child, -1 on error. RFNOWAIT: helpers are reaped by the kernel,
// the parent never waits. No shared memory (no RFMEM, no threads yet,
// #143): the child has a copy of memory and of the fd table, and must
// leave via _Exit, never return into C++ destructors.
int r9_fork();
// Plan 9 sleep: at least ms milliseconds; zero/negative yields.
long r9_sleep(long ms);

} // extern "C"
