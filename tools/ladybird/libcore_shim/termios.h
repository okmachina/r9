/* SPDX-License-Identifier: MIT
 * r9 shim (#179): termios.h subset so pinned LibCore/System.h
 * parses. The console is #c/cons; tcgetattr/tcsetattr are not
 * implemented (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_TERMIOS_H
#define R9_LIBCORE_SHIM_TERMIOS_H
typedef unsigned int tcflag_t;
typedef unsigned char cc_t;
typedef unsigned int speed_t;
#define NCCS 32
struct termios {
    tcflag_t c_iflag;
    tcflag_t c_oflag;
    tcflag_t c_cflag;
    tcflag_t c_lflag;
    cc_t c_line;
    cc_t c_cc[NCCS];
    speed_t c_ispeed;
    speed_t c_ospeed;
};
#define TCSANOW 0
#define TCSADRAIN 1
#define TCSAFLUSH 2
#ifdef __cplusplus
extern "C" {
#endif
int tcgetattr(int, struct termios*);
int tcsetattr(int, int, const struct termios*);
#ifdef __cplusplus
}
#endif
#endif
