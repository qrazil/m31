/* The sys layer: every operating-system operation the runtime performs.
 *
 * This is the line docs/stdlib-seam.md §5 draws -- "the line is the
 * operating system" -- written down as a C interface. Everything above it
 * is the runtime and, increasingly, the language itself; everything below
 * it is one of two implementations, chosen when the runtime is compiled:
 *
 *   sys_libc.c   the default. Calls the C library's POSIX functions, so it
 *                builds wherever the runtime already builds.
 *   sys_linux.c  -DRT_SYS_RAW. Enters the Linux kernel directly with
 *                inline assembly (x86-64, aarch64, riscv64); these
 *                operations make no C library call at all.
 *
 * Both are #included by rt.c rather than compiled on their own, so the
 * runtime stays ONE translation unit and every build line in the
 * repository keeps naming runtime/rt.c alone. See docs/sys-layer.md.
 *
 * One convention for every function, in both implementations: the result
 * is a non-negative value on success and -errno on failure, exactly as the
 * Linux kernel returns it. No global errno is read or written. That makes a
 * result a single int64_t that a `prim` can hand to the language unchanged,
 * and it is why the raw implementation needs no translation at all.
 *
 * The errno NUMBERS are Linux's (SYS_E* below), on every host. On Linux the
 * libc implementation's numbers are the same by construction; a port to a
 * host whose errno values differ translates them in its implementation, so
 * code above this line -- lib/io.m31's from_errno -- is written once.
 *
 * Flags and clock ids are this layer's own constants, not the host's:
 * O_DIRECTORY is a different bit on aarch64 than on x86-64, and
 * CLOCK_MONOTONIC is 1 on Linux and 6 on macOS. Each implementation maps
 * them, so a number that crosses into the language means the same thing on
 * every target.
 *
 * Paths are NUL-terminated C strings. Refusing an embedded NUL is the
 * caller's job (rt.c's path_ok), because only the caller knows the length.
 */
#ifndef RT_SYS_H
#define RT_SYS_H

#include <stdint.h>

/* ---- errno values: Linux numbering, on every host ----------------------- */

#define SYS_EPERM         1
#define SYS_ENOENT        2
#define SYS_ESRCH         3
#define SYS_EINTR         4
#define SYS_EIO           5
#define SYS_EBADF         9
#define SYS_ECHILD       10
#define SYS_EAGAIN       11
#define SYS_ENOMEM       12
#define SYS_EACCES       13
#define SYS_EEXIST       17
#define SYS_EXDEV        18
#define SYS_ENOTDIR      20
#define SYS_EISDIR       21
#define SYS_EINVAL       22
#define SYS_EMFILE       24
#define SYS_ENOTTY       25
#define SYS_ENOSPC       28
#define SYS_ESPIPE       29
#define SYS_EROFS        30
#define SYS_EPIPE        32
#define SYS_ERANGE       34
#define SYS_ENAMETOOLONG 36
#define SYS_ENOSYS       38
#define SYS_ENOTEMPTY    39
#define SYS_ELOOP        40

/* The socket errnos. Nothing above the layer can act sensibly on a socket
 * without telling "nobody is listening" from "the network is unreachable"
 * from "you are already connected", so they are named here rather than left
 * to pass through as host numbers. */
#define SYS_ENOTSOCK         88
#define SYS_EDESTADDRREQ     89
#define SYS_EMSGSIZE         90
#define SYS_EPROTONOSUPPORT  93
#define SYS_EOPNOTSUPP       95
#define SYS_EAFNOSUPPORT     97
#define SYS_EADDRINUSE       98
#define SYS_EADDRNOTAVAIL    99
#define SYS_ENETUNREACH     101
#define SYS_ECONNABORTED    103
#define SYS_ECONNRESET      104
#define SYS_EISCONN         106
#define SYS_ENOTCONN        107
#define SYS_ETIMEDOUT       110
#define SYS_ECONNREFUSED    111
#define SYS_EHOSTUNREACH    113
#define SYS_EINPROGRESS     115

/* ---- open flags: the layer's own bits ----------------------------------- */

/* The access mode is the low two bits, as it is on every POSIX system. The
 * other values happen to be x86-64 Linux's, so the raw implementation's
 * mapping is the identity there. Close-on-exec is not a flag: every
 * descriptor the runtime opens has it, because a descriptor leaking into a
 * child process is never what a program meant (Go makes the same choice). */
#define SYS_O_RDONLY    0x0000
#define SYS_O_WRONLY    0x0001
#define SYS_O_RDWR      0x0002
#define SYS_O_ACCMODE   0x0003
#define SYS_O_CREAT     0x0040
#define SYS_O_EXCL      0x0080
#define SYS_O_TRUNC     0x0200
#define SYS_O_APPEND    0x0400
#define SYS_O_DIRECTORY 0x10000

#define SYS_SEEK_SET 0
#define SYS_SEEK_CUR 1
#define SYS_SEEK_END 2

#define SYS_CLOCK_REALTIME  0
#define SYS_CLOCK_MONOTONIC 1

/* File type bits in SysStat.mode. These are the historical Unix values, the
 * same on Linux, macOS and the BSDs, so they need no mapping. */
#define SYS_S_IFMT  0170000
#define SYS_S_IFDIR 0040000
#define SYS_S_IFREG 0100000
#define SYS_S_IFLNK 0120000

/* What fstat reports, reduced to what a program asks. The kernel's struct
 * stat has a different layout on every architecture; this one does not. */
typedef struct {
    int64_t size;      /* bytes */
    int64_t mode;      /* type and permission bits, SYS_S_* above */
    int64_t mtime_ns;  /* last modification, nanoseconds since the epoch */
} SysStat;

/* ---- sockets ------------------------------------------------------------ */

/* Address families. Linux's numbers, so the raw mapping is the identity;
 * AF_INET6 is 10 here and 30 on macOS, which is why the libc backend maps. */
#define SYS_AF_UNIX  1
#define SYS_AF_INET  2
#define SYS_AF_INET6 10

/* Socket types. The low bits are the type; SYS_SOCK_NONBLOCK is OR'd in.
 *
 * There is deliberately no SYS_SOCK_CLOEXEC, for the same reason sys_open
 * has no O_CLOEXEC: close-on-exec is not a flag in this layer (§1). Every
 * descriptor it hands out has it, sockets included -- a listening socket
 * inherited by a child is how a port stays bound after a server exits, which
 * is never what a program meant. A caller that wanted the leak would have to
 * clear the bit itself, and nothing here offers to. */
#define SYS_SOCK_STREAM   1
#define SYS_SOCK_DGRAM    2
#define SYS_SOCK_TYPEMASK 0xff    /* the type, without the flags below */
#define SYS_SOCK_NONBLOCK 0x800   /* Linux's SOCK_NONBLOCK, so raw maps by identity */

/* Protocols, for sys_socket's third argument. 0 means "the usual one for
 * this type" -- TCP for a stream, UDP for a datagram -- and is what almost
 * every caller passes. These two are IANA protocol numbers, identical on
 * every operating system, so no backend maps them. */
#define SYS_IPPROTO_TCP  6
#define SYS_IPPROTO_UDP 17

/* sys_shutdown's direction. 0/1/2 on every POSIX system. */
#define SYS_SHUT_RD   0
#define SYS_SHUT_WR   1
#define SYS_SHUT_RDWR 2

/* Socket options, for sys_getsockopt and sys_setsockopt.
 *
 * These are the layer's own dense numbering, not the host's, and each one
 * names a LEVEL and an OPTION together: SYS_SO_REUSEADDR is (SOL_SOCKET,
 * SO_REUSEADDR) and SYS_TCP_NODELAY is (IPPROTO_TCP, TCP_NODELAY). Folding
 * the level in removes an argument that only ever had one right value per
 * option, and it is what lets every option's value be a single int64_t: the
 * layer converts, so nothing above it ever builds a struct timeval or passes
 * a socklen_t.
 *
 *   SYS_SO_REUSEADDR   0 or 1. Set before bind, so a listening port can be
 *                      re-bound while an old connection is in TIME_WAIT.
 *   SYS_SO_KEEPALIVE   0 or 1.
 *   SYS_TCP_NODELAY    0 or 1. Send small writes at once (no Nagle).
 *   SYS_SO_RCVTIMEO    milliseconds, 0 for "wait forever". A read that
 *   SYS_SO_SNDTIMEO    times out fails with -SYS_EAGAIN, as it would if the
 *                      socket were non-blocking.
 *   SYS_SO_NONBLOCK    0 or 1. Not a socket option at all: it is the
 *                      descriptor's O_NONBLOCK, which the backends reach
 *                      through fcntl. It is in this table because it is the
 *                      one remaining thing a caller changes about a socket
 *                      it already has, and because an ACCEPTED socket needs
 *                      it: accept does not pass the listener's flag on
 *                      (POSIX leaves that unspecified and Linux does not),
 *                      yet accepted sockets are exactly the ones a server
 *                      must not block on. A function of its own for one
 *                      boolean would be the worse trade. Being a descriptor
 *                      flag, it works on any descriptor, not only a socket.
 *   SYS_SO_ERROR       get only. The pending error on the socket, as a
 *                      POSITIVE Linux errno, 0 for none, and the kernel
 *                      clears it. This is how a non-blocking connect reports
 *                      its result once poll says the socket is writable. It
 *                      is positive, unlike everything else in this header,
 *                      because it is an option's VALUE and not a result: a
 *                      negative return still means the getsockopt itself
 *                      failed, and -SYS_EBADF could not otherwise be told
 *                      from "the connection was refused".
 *
 * Booleans read back as exactly 0 or 1 from both backends. The kernel is
 * happy to return 4 for a "true" SO_KEEPALIVE; the layer normalises. */
#define SYS_SO_REUSEADDR 1
#define SYS_SO_KEEPALIVE 2
#define SYS_SO_ERROR     3
#define SYS_SO_RCVTIMEO  4
#define SYS_SO_SNDTIMEO  5
#define SYS_TCP_NODELAY  6
#define SYS_SO_NONBLOCK  7

/* A socket address, in the layer's own shape: ONE record for every family.
 *
 * The kernel has a different struct per family -- sockaddr_in is 16 bytes,
 * sockaddr_in6 is 28 with a flow label and a scope id in the middle,
 * sockaddr_un is 110 -- and the raw backend cannot borrow libc's headers for
 * any of them. Rather than teach everything above the line to tell them
 * apart, each backend converts this record to and from the kernel's at the
 * boundary, which is four short functions in each file and nothing anywhere
 * else.
 *
 * Byte order, explicitly, because it is the classic place to get this wrong:
 *
 *   - `port` is a PLAIN INTEGER in the machine's own order, 0..65535. The
 *     layer does the htons, in the backend, at the boundary. Nothing above
 *     this line ever byte-swaps anything; a program says 8080 and means 8080.
 *   - `addr` is in WIRE order -- 127.0.0.1 is the bytes {127,0,0,1}, and an
 *     IPv6 address is its 16 bytes left to right. This is already network
 *     order, so the backends copy it straight through without swapping. It
 *     is also the order the text forms are written and parsed in, so the
 *     `net` module's address parser and printer need no conversion either.
 *
 * The address bytes and the Unix path share no space: 124 bytes of struct
 * against a union's 108 is not worth a tagged access rule in two backends.
 * `path` is 108 bytes because that is Linux's sun_path; a longer path is
 * refused with -SYS_ENAMETOOLONG rather than truncated, and the libc backend
 * checks against the host's own sun_path, which is 104 on macOS and the BSDs. */
typedef struct {
    int64_t       family;    /* SYS_AF_INET, SYS_AF_INET6 or SYS_AF_UNIX */
    int64_t       port;      /* host order, 0..65535; unused for AF_UNIX */
    unsigned char addr[16];  /* wire order: 4 bytes for INET, 16 for INET6 */
    char          path[108]; /* AF_UNIX only, NUL-terminated; "" if unbound */
} SysAddr;

/* One descriptor's worth of what sys_poll waits for and what it found.
 *
 * This is deliberately the kernel's own `struct pollfd` -- a 32-bit fd and
 * two 16-bit masks, in that order -- rather than the int64 triple the rest of
 * the layer would suggest. sys_poll takes an ARRAY, and converting an array
 * needs somewhere to put the converted copy: the layer has no allocator, and
 * the raw backend is built freestanding, so a fixed-size bounce buffer would
 * put an arbitrary ceiling on how many descriptors a server may wait on.
 * Matching the layout exactly means there is nothing to convert. The
 * assumption is not assumed: both backends _Static_assert the size and the
 * field offsets, and the libc backend checks them against the host's real
 * struct pollfd, so a host that disagreed would fail to build rather than
 * quietly scribble. */
typedef struct {
    int32_t fd;       /* negative: skipped, and revents is cleared */
    int16_t events;   /* what to wait for: SYS_POLL_IN | SYS_POLL_OUT */
    int16_t revents;  /* what happened; the call fills this in */
} SysPollFd;

/* poll bits. ERR, HUP and NVAL are reported whether or not they were asked
 * for. A peer that closed shows up as SYS_POLL_IN with a read of 0, not as
 * HUP alone, so a reader only ever needs IN. */
#define SYS_POLL_IN   0x001
#define SYS_POLL_OUT  0x004
#define SYS_POLL_ERR  0x008
#define SYS_POLL_HUP  0x010
#define SYS_POLL_NVAL 0x020

/* ---- the terminal -------------------------------------------------------
 *
 * What an interactive program needs and cannot get any other way: the line
 * discipline's settings, so it can turn off echo and line buffering, and the
 * window's size. Three calls, no more -- there is no sys_tcdrain, no
 * sys_tcflush and no way to change the size, because a program that draws on
 * a terminal wants none of them.
 *
 * The flag VALUES below are Linux's, so the raw backend's mapping is the
 * identity on every architecture it supports (the termios bits live in
 * include/uapi/asm-generic/termbits.h, which x86-64, aarch64 and riscv64 all
 * use unchanged -- only mips, powerpc, alpha and sparc have their own). The
 * libc backend maps each named bit to the host's, which is again the identity
 * on Linux and is the code a macOS or BSD build would depend on.
 *
 * Which WORD a name belongs to is not in the name, because POSIX's names do
 * not say either and renaming them would make every constant here something a
 * reader has to translate. The three groups are labelled below instead.
 *
 * Several of them share a VALUE across groups -- SYS_TC_IGNBRK, SYS_TC_OPOST
 * and SYS_TC_ISIG are all 1 -- which is how the kernel numbers them and is
 * harmless, because a bit is only ever tested against the word it belongs to.
 * It is also why the words are separate fields rather than one bit set. */

/* Input flags, SysTermios.iflag. */
#define SYS_TC_IGNBRK 0x001  /* ignore a break condition */
#define SYS_TC_BRKINT 0x002  /* a break raises SIGINT */
#define SYS_TC_PARMRK 0x008  /* mark parity and framing errors in the stream */
#define SYS_TC_INPCK  0x010  /* check input parity */
#define SYS_TC_ISTRIP 0x020  /* strip the eighth bit -- fatal to UTF-8 */
#define SYS_TC_INLCR  0x040  /* translate NL to CR on input */
#define SYS_TC_IGNCR  0x080  /* drop CR on input */
#define SYS_TC_ICRNL  0x100  /* translate CR to NL on input: Enter reads as 10 */
#define SYS_TC_IXON   0x400  /* ^S and ^Q stop and start output */

/* Output flags, SysTermios.oflag. */
#define SYS_TC_OPOST  0x001  /* post-process output at all */
#define SYS_TC_ONLCR  0x004  /* translate NL to CR NL on output */

/* Local flags, SysTermios.lflag. */
#define SYS_TC_ISIG   0x0001  /* ^C, ^Z and ^\ raise signals */
#define SYS_TC_ICANON 0x0002  /* line-at-a-time input, with line editing */
#define SYS_TC_ECHO   0x0008  /* echo what is typed */
#define SYS_TC_ECHONL 0x0040  /* echo a newline even with ECHO off */
#define SYS_TC_IEXTEN 0x8000  /* implementation-defined input, ^V among it */

/* Indices into SysTermios.cc. Only the two a non-canonical read is steered
 * by are named; the rest of the array is carried through unread. */
#define SYS_NCCS  19  /* the kernel's NCCS, so the raw copy is a plain loop */
#define SYS_VTIME  5  /* tenths of a second a read waits, 0 for no limit */
#define SYS_VMIN   6  /* bytes a read waits for, 0 with VTIME 0 for "poll" */

/* A terminal's line-discipline settings, in the layer's own shape.
 *
 * The kernel's `struct termios` is 36 bytes of 32-bit words; a C library's is
 * not the same struct (glibc's is 60, with the speeds appended and a larger
 * c_cc), so unlike SysPollFd this one cannot be the host's and is converted
 * at each boundary.
 *
 *   - `iflag`, `oflag` and `lflag` hold the SYS_TC_* bits above. A bit the
 *     layer does not name is carried through unchanged, which is exact on
 *     Linux -- where every bit already has the layer's value, as sys_libc.c
 *     asserts -- and is the one place a port to another kernel must look.
 *   - `cflag` is OPAQUE: the host's own control-mode bits, not the layer's.
 *     Character size, parity and the line speed are properties of a serial
 *     line, nothing above this layer changes them, and a terminal or a pty
 *     comes configured correctly already. It is in the record only so that
 *     a get followed by a set puts back what it found.
 *   - `cc` is indexed by SYS_V* above. The other entries -- the interrupt,
 *     quit, erase and kill characters -- are carried through so that a
 *     program which turns ISIG back on finds ^C still meaning ^C.
 *
 * What the record does NOT model is the line discipline number and, on a C
 * library whose struct carries them separately, the input and output speeds.
 * sys_tcset therefore reads the current settings before writing, so those
 * keep whatever the terminal already had rather than becoming zero -- which
 * for a speed would mean B0, and B0 hangs the line up. */
typedef struct {
    int64_t       iflag;        /* SYS_TC_I* */
    int64_t       oflag;        /* SYS_TC_O* */
    int64_t       cflag;        /* opaque: the host's control-mode word */
    int64_t       lflag;        /* SYS_TC_ISIG, ICANON, ECHO, ECHONL, IEXTEN */
    unsigned char cc[SYS_NCCS]; /* control characters, indexed by SYS_V* */
} SysTermios;

/* ---- operations --------------------------------------------------------- */

/* Descriptors. Each returns what its POSIX namesake returns on success. */
int64_t sys_open(const char *path, int64_t flags, int64_t mode);  /* fd */
int64_t sys_read(int64_t fd, void *buf, int64_t n);               /* bytes, 0 at end */
int64_t sys_write(int64_t fd, const void *buf, int64_t n);        /* bytes, may be short */
int64_t sys_close(int64_t fd);                                    /* 0 */
int64_t sys_lseek(int64_t fd, int64_t off, int64_t whence);       /* new offset */
/* Wait until the file's data and metadata are on stable storage. On a
 * directory opened read-only it makes the names in it durable -- the half
 * of an atomic replace (write a temporary, rename it over) that a rename
 * alone does not promise. macOS's fsync reaches the drive's cache, not the
 * platter (F_FULLFSYNC does that); this is POSIX's promise, no more. */
int64_t sys_fsync(int64_t fd);                                    /* 0 */
int64_t sys_fstat(int64_t fd, SysStat *st);                       /* 0 */
int64_t sys_isatty(int64_t fd);                                   /* 1 or 0, never fails */

/* ---- the terminal -------------------------------------------------------
 *
 * All three fail with -SYS_ENOTTY on a descriptor that is not a terminal,
 * which is the one error a caller acts on: it means "draw plainly, this is a
 * pipe". sys_isatty above is the question asked without an answer to throw
 * away, and it is what the runtime's own output buffering already uses. */

/* The terminal's current settings. */
int64_t sys_tcget(int64_t fd, SysTermios *t);                     /* 0 */

/* Put settings back, at once -- the POSIX TCSANOW, never TCSADRAIN or
 * TCSAFLUSH. Draining is for a change of line speed, which this layer does
 * not offer, and flushing would throw away input the user has already typed,
 * which is the last thing a program entering raw mode should do.
 *
 * This is a READ-MODIFY-WRITE: the current settings are fetched first and
 * the fields SysTermios models are overwritten in them, so the line
 * discipline and the speeds -- which it does not model -- keep the values
 * the terminal already has. A caller that means "exactly what I read" gets
 * it; a caller that built a SysTermios from nothing does not silently set
 * the line speed to zero and hang the terminal up.
 *
 * POSIX lets tcsetattr succeed when only SOME of the settings were applied.
 * A caller that must be sure reads them back; the layer does not do it, for
 * the same reason it does not retry: it would be deciding for the caller. */
int64_t sys_tcset(int64_t fd, const SysTermios *t);               /* 0 */

/* How many character cells the window has. Both are written only on
 * success. A terminal that does not know its size answers 0 by 0 rather
 * than failing -- a serial line has no size to report -- so a caller that
 * needs a number of its own checks for zero and picks 24 by 80.
 *
 * There is no way to be TOLD the size changed: that is SIGWINCH, and this
 * layer has no signal handler (see sys_ignore_sigpipe, and docs/sys-layer.md
 * §2 "Signals"). A program notices a resize by asking again, which is one
 * ioctl and cheap enough to do once per frame. */
int64_t sys_winsize(int64_t fd, int64_t *rows, int64_t *cols);    /* 0 */

/* The file system, relative to the current directory. */
int64_t sys_mkdir(const char *path, int64_t mode);                /* 0 */
int64_t sys_unlink(const char *path);                             /* 0 */
int64_t sys_rmdir(const char *path);                              /* 0 */
int64_t sys_rename(const char *from, const char *to);             /* 0 */
int64_t sys_symlink(const char *target, const char *path);        /* 0 */

/* stat by name. `follow` nonzero follows a final symlink (stat); zero
 * reports the link itself (lstat), which is what lets a tree walk refuse to
 * descend through one. A path, not a descriptor, because opening a file to
 * fstat it needs read permission the question does not, and opening a FIFO
 * blocks. */
int64_t sys_stat(const char *path, int64_t follow, SysStat *st);  /* 0 */

/* The names in a directory, except "." and "..", in the file system's
 * order, each followed by one NUL byte, written into buf as far as `cap`
 * allows. Returns the number of bytes the whole listing needs: if that is
 * more than `cap`, buf holds an incomplete listing and the caller asks
 * again with a buffer at least that large (the directory may have grown in
 * between, so it loops).
 *
 * One stateless call rather than an open/next/close triple, because the
 * two backends keep directory state in incompatible places: the kernel's
 * getdents64 cursor lives in a descriptor, the C library's in a DIR * that
 * owns one. A whole listing per call has no handle for either to leak. */
int64_t sys_listdir(const char *path, char *buf, int64_t cap);    /* bytes needed */

/* ---- sockets ------------------------------------------------------------
 *
 * A socket is a descriptor like any other: sys_read, sys_write and sys_close
 * work on one, and that is the whole reason these return descriptors instead
 * of a handle of their own. Every socket is close-on-exec (above).
 *
 * Reading a stream socket returns 0 exactly when the peer has shut down its
 * writing end -- end of file, the same value a file gives at its end -- so a
 * reader written for files reads a connection unchanged.
 *
 * The one thing a socket does that a file does not is raise SIGPIPE: writing
 * to a connection whose peer has gone away kills the process by default.
 * sys_ignore_sigpipe below is how that is turned off, and `net` calls it
 * before its first write. */

/* Set SIGPIPE's disposition to "ignore", so that a write to a connection
 * whose peer has gone away returns -SYS_EPIPE instead of killing the
 * process. Idempotent, and safe to call from any thread: a disposition is
 * per PROCESS, not per thread, so one call covers every socket a program
 * will ever write to.
 *
 * This is the layer's ONLY signal call, and it is deliberately not a general
 * sigaction. A general one would have to carry a function pointer into the
 * kernel, which means the restorer trampoline -- a piece of per-architecture
 * assembly whose only job is to make `rt_sigreturn` happen when a handler
 * returns -- plus a decision about which of the program's threads runs the
 * handler and what it is allowed to touch. None of that is needed to say
 * "do not kill me": SIG_IGN is never DELIVERED, so no frame is ever built
 * and no restorer is ever called. Narrowing the call to the one disposition
 * that needs no handler is what lets both backends implement it in a dozen
 * lines and be sure they agree.
 *
 * Ignoring rather than blocking, and process-wide rather than around each
 * write, for the reason Go, Rust and libcurl all landed on the same answer:
 * the alternative is MSG_NOSIGNAL on every send (Linux-only, and it does not
 * cover a write(2) to a socket, which is what lib/io.m31's __write does) or
 * pthread_sigmask around every write (three system calls per write, and it
 * still leaves the signal pending). A program that genuinely wants SIGPIPE
 * to kill it -- a filter at the end of a shell pipeline -- is not a program
 * that has imported `net`. */
int64_t sys_ignore_sigpipe(void);                                    /* 0 */

/* A new socket. `type` is SYS_SOCK_STREAM or SYS_SOCK_DGRAM, optionally
 * OR'd with SYS_SOCK_NONBLOCK; `protocol` is 0 for the type's usual one. */
int64_t sys_socket(int64_t domain, int64_t type, int64_t protocol);  /* fd */

/* Take a local address. Port 0 asks the kernel to choose one, which
 * sys_getsockname then reports -- that is how a test, or a server that
 * advertises its port, gets one without guessing. */
int64_t sys_bind(int64_t fd, const SysAddr *addr);                   /* 0 */

/* Start accepting. `backlog` is a hint at how many connections may wait. */
int64_t sys_listen(int64_t fd, int64_t backlog);                     /* 0 */

/* The next waiting connection, as a new close-on-exec descriptor. `peer`
 * may be NULL; otherwise it is filled with the address that connected.
 *
 * The new descriptor does NOT inherit the listening socket's non-blocking
 * flag -- POSIX leaves that unspecified and Linux does not inherit it -- so
 * a server that wants one sets SYS_SO_NONBLOCK on what it gets back. On a
 * non-blocking LISTENER, accept itself fails with -SYS_EAGAIN when nothing
 * is waiting; the two flags are independent. */
int64_t sys_accept(int64_t fd, SysAddr *peer);                       /* fd */

/* Connect to a peer. On a non-blocking socket this returns -SYS_EINPROGRESS
 * at once; the caller then waits for SYS_POLL_OUT and reads SYS_SO_ERROR to
 * learn whether it worked. */
int64_t sys_connect(int64_t fd, const SysAddr *addr);                /* 0 */

/* End one or both directions: SYS_SHUT_WR sends the peer an end of file
 * while this side can still read the answer, which is how a client says "no
 * more requests" without losing the last response. */
int64_t sys_shutdown(int64_t fd, int64_t how);                       /* 0 */

/* One option, one int64 value. `opt` is a SYS_SO_* or SYS_TCP_* above, which
 * names the level too. sys_getsockopt returns the value, so a negative
 * result is always a failed call -- see SYS_SO_ERROR's note above. */
int64_t sys_setsockopt(int64_t fd, int64_t opt, int64_t value);      /* 0 */
int64_t sys_getsockopt(int64_t fd, int64_t opt);                     /* the value */

/* This end's address and the far end's. An unbound or unconnected socket
 * gives a zeroed address of its family, or -SYS_ENOTCONN for the peer. */
int64_t sys_getsockname(int64_t fd, SysAddr *addr);                  /* 0 */
int64_t sys_getpeername(int64_t fd, SysAddr *addr);                  /* 0 */

/* Wait until one of `n` descriptors is ready, or `timeout_ms` passes (0
 * returns at once, negative waits forever). Returns how many entries came
 * back with a non-zero `revents`, or 0 if the timeout ran out.
 *
 * poll and not epoll, on purpose. epoll is faster above a few hundred
 * descriptors -- it reports only the ready ones instead of rescanning the
 * set -- but it is three calls and a descriptor whose lifetime something has
 * to own, it is Linux-only so the libc backend would need a kqueue twin to
 * keep the same shape on macOS, and its advantage only appears once a
 * long-lived registration set exists to amortise. The scheduler in
 * docs/concurrency-decision.md is what will have such a set; when it lands,
 * epoll belongs BESIDE this call as a Linux fast path, not instead of it.
 * One stateless call with nothing to leak is the right primitive first.
 *
 * Interruption is handled here: a signal that arrives mid-wait restarts the
 * call rather than surfacing -SYS_EINTR, because a caller that must reason
 * about EINTR is a caller that will get it wrong, and the layer already
 * hides it in sys_getrandom. The restart offers the FULL timeout again
 * rather than what was left of it, in both backends, so a heavily signalled
 * process can wait longer than it asked. Matching the two backends matters
 * more than the accuracy: a deadline a caller cares about is one it should
 * be checking against sys_clock_ns anyway. */
int64_t sys_poll(SysPollFd *fds, int64_t n, int64_t timeout_ms);     /* ready count */

/* Turn a host name into addresses. Writes up to `cap` of them into `out`
 * with `port` filled in, and returns how many the name HAS -- so a caller
 * whose array was too small asks again with a larger one, exactly as
 * sys_listdir does. `family` narrows the answer to SYS_AF_INET or
 * SYS_AF_INET6; 0 accepts either.
 *
 * THIS IS THE ONE CALL THE RAW BACKEND REFUSES. It returns -SYS_ENOSYS
 * there, always, and a program can handle that: it is a named errno in the
 * layer's numbering like any other, so `from_errno` turns it into an error
 * value rather than a crash.
 *
 * The reason is not laziness. Resolving a name is not a system call; it is
 * getaddrinfo, and on glibc getaddrinfo is the NSS machinery, which dlopens
 * libnss_* at run time to read /etc/hosts, /etc/resolv.conf, mDNS and
 * whatever else nsswitch.conf names. A statically linked binary with no C
 * library cannot dlopen anything, so this can never work on the raw backend
 * -- not "is not written yet", cannot. docs/sys-layer.md §9 says what
 * replaces it: a DNS client in language source over UDP sockets, which is
 * the same choice Go made (a pure-Go resolver, with cgo's getaddrinfo only
 * as a fallback) and the reason a static Go binary resolves names at all. */
int64_t sys_resolve(const char *host, int64_t port, int64_t family,
                    SysAddr *out, int64_t cap);                      /* how many exist */

/* Nanoseconds on SYS_CLOCK_REALTIME (since the epoch) or
 * SYS_CLOCK_MONOTONIC (since an arbitrary start). */
int64_t sys_clock_ns(int64_t clock);

/* Fills all n bytes from the kernel's random source, retrying short reads
 * and interruptions; returns n. Blocks only until the pool is initialised
 * at boot. */
int64_t sys_getrandom(void *buf, int64_t n);

/* Ends the process at once: no atexit handlers, no stdio flush. The runtime
 * flushes its own output before calling this. */
_Noreturn void sys_exit(int64_t code);

/* ---- process launch ------------------------------------------------------
 *
 * A different program image in a CHILD process -- `vim`, `git`, the shell's
 * job -- not to be confused with `spawn` (rt_spawn, runtime/rt.c), which is
 * a pthread inside THIS process and shares its memory. That is a different
 * mechanism at a different layer, which is why nothing here is named
 * sys_spawn: sys_proc_start replaces a process's image, sys_spawn would
 * suggest it replaces a thread's, and this layer needs both words to stay
 * apart the way the language keeps `spawn`/`Chan<T>` apart from this.
 *
 * Two calls, not one that starts and waits, because a caller that wants to
 * do something else while a child runs -- or start several before waiting
 * on any -- needs them apart; lib/os.m31's os.run calls both in a row for
 * the caller who does not.
 *
 * A child is started with file descriptors 0, 1 and 2 completely untouched
 * -- no pipe, no dup2, whatever they already are in this process is what
 * the child gets -- which is the only thing that lets an interactive
 * program the child execs (an editor, a pager) take over the real
 * terminal. Every OTHER descriptor this layer ever handed out is already
 * close-on-exec (sys.h §1), so it closes itself in the child for free; there
 * is deliberately no way to CAPTURE a child's output here (that needs
 * pipe2/dup3 and a reader that will not deadlock on a full pipe, a separate
 * and larger feature) -- this is the inherit-only half.
 *
 * `argv` is NUL-terminated the way execve wants it: argv[argc] is NULL. The
 * caller builds this array (rt_proc_start, runtime/rt.c, from a List<str>)
 * rather than the layer reading the list element by element, for the same
 * reason rt_poll builds its SysPollFd array there and not here: the layer
 * itself may not allocate, and has nowhere to put a copy of arbitrary
 * length.
 *
 * `envp` crosses the same way, and for one more reason: this layer cannot
 * read the process's real environment on its own. The libc backend could --
 * `environ` is a few lines away in sys_libc.c -- but the raw backend has no
 * `environ` unless something already populated one, and runtime/tests/sys_test.c
 * proves the raw backend touches no C library at all by linking a build of
 * it with none; an `extern char **environ` referenced ANYWHERE in
 * sys_linux.c, called or not, would fail that link. So both backends take
 * the array they are handed. rt_proc_start is the one place that reads
 * `environ` -- it already does, for os.env_map -- and "the child inherits
 * the parent's environment" is a decision the wrapper makes once, by
 * passing that array through unchanged.
 *
 * `argv[0]` is searched for on `$PATH` when it names no directory (has no
 * '/'), execvp's own rule and the one every `$EDITOR` relies on -- a full
 * path is tried as given, unsearched. The path searched is THE CHILD'S: the
 * `PATH=` entry of `envp`, or "/bin:/usr/bin" when it has none (Python's
 * os.get_exec_path). Both backends implement this identically: the raw one
 * reads `PATH=` out of `envp` itself and walks it the way execvp does
 * (sys_linux.c), and the libc one does the same walk over posix_spawn
 * rather than posix_spawnp, which would search the CALLING process's PATH
 * and make an `env=` that replaces the environment silently not replace
 * where programs are found.
 *
 * Returns the child's pid on success, or a negative errno if the process
 * could not be started AT ALL -- most commonly -SYS_ENOENT, argv[0] found
 * nowhere on $PATH and not a path of its own. Both backends resolve this
 * synchronously: a command that does not exist never produces a pid to
 * wait for, on either backend, so lib/os.m31's os.run can build its `Err`
 * from this return alone. Once this returns a pid, the caller owns exactly
 * one sys_proc_wait for it -- the kernel keeps a terminated child as a
 * zombie, holding its exit status, until something waits for it, and there
 * is no second way to collect one. */
int64_t sys_proc_start(char *const argv[], char *const envp[]);      /* pid */

/* A wait status, encoded as one non-negative int64_t:
 *
 *   0..255      the process EXITED normally; this is its exit code.
 *   256 and up  the process was KILLED BY A SIGNAL; subtract
 *               SYS_WAIT_SIGNAL_BASE (256) for the signal number.
 *
 * This is a real design decision, not a lookup: there was no encoding here
 * to inherit. The alternative -- pass the kernel's own wait-status word
 * through unchanged -- was rejected for the same reason SysAddr and SysStat
 * exist at all: a value that crosses into the language must mean the same
 * thing on every target, and a raw wait status is exactly the kind of
 * kernel-shaped bit pattern (low 7 bits the signal or 0 for "exited", the
 * next byte the exit code, one more bit for "dumped core") this layer
 * exists to hide, not forward. Both backends decode it identically before
 * returning, from the SAME kernel wait4 result, one directly (sys_linux.c)
 * and one through libc's WIFEXITED/WIFSIGNALED macros (sys_libc.c), which
 * are defined over that identical bit pattern.
 *
 * The two ranges cannot collide: an exit code is 0..255 by construction
 * (os.exit enforces the same range on the way in, lib/os.m31), and Linux's
 * signal numbers top out at 64 (the real-time signals), so 256 is
 * comfortably clear of both without needing more than one int64_t or a
 * second return value. This is exactly why the caller-facing type
 * (lib/os.m31's ExitStatus) is worth having at all: real git's own editor
 * flow treats "killed by a signal" as an abort, distinct from "exited
 * nonzero", and a bare int cannot make a caller ask that question -- it
 * would have to know to keep checking after `!= 0`, the way a shell script
 * does with `$?` and usually gets wrong.
 *
 * Deliberately left out: a core-dump bit. Nothing above this layer has
 * asked what to do with one yet, and 256 leaves headroom above the last
 * real-time signal (64) to add it -- SYS_WAIT_SIGNAL_BASE * 2, say -- the
 * day something does, with no existing caller's arithmetic invalidated.
 *
 * `pid` must be one this process's own sys_proc_start returned and has not
 * already been waited for; anything else is -SYS_ECHILD, the kernel's own
 * answer to "that is not my child". EINTR is hidden, as it is everywhere
 * else in this layer (sys_poll, sys_getrandom): the wait is retried rather
 * than handed to the caller to retry itself. */
int64_t sys_proc_wait(int64_t pid);                                   /* encoded status */

#define SYS_WAIT_SIGNAL_BASE 256

/* ---- child stdio, pipes and signals ----------------------------------------
 *
 * Added for lib/proc.m31 (docs/proc-decision.md): the inherit-only
 * sys_proc_start above cannot capture a child's output, and capturing is
 * "a pipe, a dup2 in the child, and a reader that does not deadlock" -- the
 * pipe and the dup2 are here, the reader is language source.
 *
 * sys_pipe makes a pipe: fds[0] is the read end, fds[1] the write end, both
 * close-on-exec like every descriptor this layer opens (so a pipe given to a
 * child as its stdout is closed again in the child by exec, after the dup
 * made its own copy on 1) and both BLOCKING. A parent's end that the reactor
 * is to park on is made non-blocking afterwards with
 *   sys_setsockopt(fd, SYS_SO_NONBLOCK, 1)
 * which is `fcntl(F_SETFL, O_NONBLOCK)` and therefore works on a pipe as on
 * a socket. The two ends are two open file descriptions, so setting the flag
 * on the parent's end does not reach the end the child holds.
 *
 * sys_proc_start_fds is sys_proc_start with the child's stdio chosen:
 * stdin_fd, stdout_fd and stderr_fd become the child's descriptors 0, 1 and
 * 2 (the child gets its OWN copies; the caller still owns, and must close,
 * its own). -1 leaves that descriptor inherited, exactly as sys_proc_start
 * does. A descriptor numbered 0..2 is accepted only as the inherit spelling
 * for the same slot (0 for stdin_fd, ...); any other 0..2 is -SYS_EINVAL,
 * because dup2'ing onto a slot that is itself a source would make the
 * result depend on the order of the copies. Nothing else is inherited:
 * every other descriptor of this layer is close-on-exec already.
 *
 * `cwd`, when not NULL, is the child's working directory (chdir before the
 * program is looked up, so a relative argv[0] containing '/' and the empty
 * entries of $PATH are relative to it, as with execvp after chdir). A cwd
 * that cannot be entered is reported like a program that cannot be run: a
 * negative errno from THIS call, no pid, no zombie.
 *
 * The child starts with SIGPIPE, SIGINT, SIGQUIT, SIGHUP and SIGTERM back at
 * SIG_DFL and an empty signal mask (a launcher that ran this process with
 * SIGINT ignored, as a CI runner's job shell does, must not make ^C a no-op
 * for every program started). Ignored dispositions survive exec, and this
 * process ignores SIGPIPE
 * (sys_ignore_sigpipe), so without the reset `yes | head`-style programs
 * would get EPIPE errors they never expected instead of the death every
 * Unix program is written for -- Python's subprocess does the same
 * (restore_signals). sys_proc_start is this function with every stdio
 * argument -1 and no cwd.
 *
 * sys_kill sends Linux signal number `sig` (0 only checks that the process
 * exists) to the process `pid`, which must be positive: 0 and negative
 * values would signal process groups, or everything, and are
 * -SYS_EINVAL here. Signal numbers are Linux's on every host; the libc
 * backend translates the common ones for the host, and a number it has no
 * mapping for is -SYS_EINVAL. Killing a pid this process has already waited
 * for may hit an unrelated process that has been given the number since --
 * the caller must not kill after a wait (lib/proc.m31 tracks this). */
int64_t sys_pipe(int64_t fds[2]);                                     /* 0 */
int64_t sys_proc_start_fds(char *const argv[], char *const envp[],
                           const char *cwd, int64_t stdin_fd,
                           int64_t stdout_fd, int64_t stderr_fd);   /* pid */
int64_t sys_kill(int64_t pid, int64_t sig);                           /* 0 */

/* ---- pseudo-terminals -------------------------------------------------------
 *
 * A child that must believe it is on a terminal: line editing, colours, a
 * pager, `stty`, a REPL. Three calls, because the three things are done by
 * different processes at different times (docs/proc-decision.md).
 *
 * sys_pty_open makes a pseudo-terminal: the MASTER descriptor (close-on-exec,
 * blocking; make it non-blocking with sys_setsockopt(SYS_SO_NONBLOCK) for the
 * reactor, as for a pipe) and the NAME of the slave, NUL-terminated into
 * `slave_path` (`cap` bytes; "/dev/pts/7" on Linux). The slave is not opened
 * here: the child opens it by name (below), which is what makes it the child's
 * controlling terminal. -SYS_ENOSPC when `cap` is too small.
 *
 * sys_set_winsize sets the window size, `rows` by `cols` cells, on a terminal
 * master (sys_winsize reads it). The kernel tells the foreground process group
 * with SIGWINCH, so calling it again IS the resize. A new pty has size 0 by 0
 * until this is called.
 *
 * sys_proc_start_pty is sys_proc_start_fds with the child's three streams all
 * on the slave named `slave_path`, opened by the CHILD in a new session of its
 * own, which makes it the controlling terminal -- ^C then reaches the child
 * rather than this process, and `tty` and `stty` work. Everything else is
 * sys_proc_start_fds: `cwd`, the child's own `envp` and `$PATH`, SIGPIPE back
 * at its default, only 0, 1 and 2. A failure of the open is reported like a
 * failed exec: a negative errno, no pid.
 *
 * Reading the master after the child (and everything that inherited the
 * slave) has gone is end-of-file on macOS and EIO on Linux; that difference
 * is not translated here, it is a fact of the descriptor, and lib/proc.m31
 * folds it. */
int64_t sys_pty_open(int64_t *master_fd, char *slave_path, int64_t cap);  /* 0 */
int64_t sys_set_winsize(int64_t fd, int64_t rows, int64_t cols);          /* 0 */
int64_t sys_proc_start_pty(char *const argv[], char *const envp[],
                           const char *cwd, const char *slave_path);      /* pid */

/* The target of the symbolic link `path`: its bytes (no NUL) are written to
 * `buf`, at most `cap` of them, and the number written is returned. A
 * result equal to `cap` may be a truncated target -- the kernel does not say
 * -- so a caller asks again with a larger buffer until the result is below
 * `cap`. -SYS_EINVAL when `path` is not a link. */
int64_t sys_readlink(const char *path, char *buf, int64_t cap);       /* bytes */

/* The absolute path of the process's current directory, written to `buf`
 * followed by a NUL, which needs `cap` to be at least the length plus one.
 * Returns the length, NUL not counted; the path starts with '/' and holds
 * no symbolic link (the kernel's, or the C library's, own answer).
 *
 *   -SYS_ERANGE   `cap` is too small; the caller asks again with a larger
 *                 buffer. Unlike sys_readlink the layer can say so exactly.
 *   -SYS_EINVAL   `cap` is not positive.
 *   -SYS_ENOENT   the directory was removed while the process was in it, or
 *                 it lies outside this process's root (after a chroot); the
 *                 kernel would give the second a path starting "(unreachable)"
 *                 and the layer refuses it as the C library does.
 *   -SYS_EACCES   (libc backend) a host whose getcwd(3) finds the path by
 *                 walking up the tree can fail on a component it cannot
 *                 search; the error is passed on, in Linux's numbering.
 *   -SYS_ENAMETOOLONG  the path is longer than the kernel's PATH_MAX (4096):
 *                 what the raw backend says. The libc backend says what the
 *                 host's getcwd(3) says, which may be an answer.
 *
 * This is how a relative path is made absolute without /proc, which macOS
 * does not have. The libc backend is `getcwd(3)`, which is also the only
 * route there: macOS has no raw backend. */
int64_t sys_getcwd(char *buf, int64_t cap);                           /* length */

#endif /* RT_SYS_H */
