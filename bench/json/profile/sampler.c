/* LD_PRELOAD program-counter sampler for profile.py (x86-64 Linux).
 *
 * SIGPROF every 1 ms of CPU time, which is the sampling gprof uses, without
 * the call counting of -pg that distorts small functions. Each sample is the
 * pc and the stack words that point into the main program's text: possible
 * return addresses, nearest first, not an exact backtrace.
 *
 * SAMP_OUT names the output file; without it the library does nothing.
 * Output: 'M <line of /proc/self/maps>' per executable mapping, then
 * 'S <pc> <word>...' per sample, in hex. */
#define _GNU_SOURCE
#if !defined(__x86_64__) || !defined(__linux__)
#error "sampler.c reads x86-64 Linux registers"
#endif
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <sys/uio.h>
#include <ucontext.h>
#include <unistd.h>

#define MAX_SAMPLES 60000
#define WORDS 12       /* the pc and up to 11 return addresses */
#define STACK_WORDS 96 /* how much of the stack is searched for them */

static uint64_t samples[MAX_SAMPLES][WORDS];
static volatile int taken;
static uint64_t text_lo, text_hi;

static void on_tick(int sig, siginfo_t *info, void *context) {
    (void)sig;
    (void)info;
    int k = __sync_fetch_and_add(&taken, 1);
    if (k >= MAX_SAMPLES) return;
    ucontext_t *c = context;
    uint64_t stack[STACK_WORDS] = {0};
    struct iovec to = {stack, sizeof stack};
    struct iovec from = {(void *)c->uc_mcontext.gregs[REG_RSP], sizeof stack};
    /* A plain read could run off the end of a green thread's stack; this
     * fails instead, and then a shorter read is tried. */
    if (process_vm_readv(getpid(), &to, 1, &from, 1, 0) < 0) {
        from.iov_len = to.iov_len = 256;
        process_vm_readv(getpid(), &to, 1, &from, 1, 0);
    }
    int used = 1;
    for (int j = 0; j < STACK_WORDS && used < WORDS; j++)
        if (stack[j] >= text_lo && stack[j] < text_hi) samples[k][used++] = stack[j];
    samples[k][0] = c->uc_mcontext.gregs[REG_RIP];
}

static void set_timer(long interval_usec, long first_usec) {
    struct itimerval t = {{0, interval_usec}, {0, first_usec}};
    setitimer(ITIMER_PROF, &t, 0);
}

__attribute__((constructor)) static void start(void) {
    if (!getenv("SAMP_OUT")) return;
    char line[512], exe[256];
    ssize_t len = readlink("/proc/self/exe", exe, sizeof exe - 1);
    FILE *maps = fopen("/proc/self/maps", "r");
    if (len < 0 || !maps) return;
    exe[len] = 0;
    while (fgets(line, sizeof line, maps)) {
        uint64_t lo, hi;
        char perms[8];
        if (sscanf(line, "%lx-%lx %7s", &lo, &hi, perms) == 3 && perms[2] == 'x' && strstr(line, exe)) {
            text_lo = lo;
            text_hi = hi;
        }
    }
    fclose(maps);
    struct sigaction sa = {0};
    sa.sa_sigaction = on_tick;
    sa.sa_flags = SA_SIGINFO | SA_RESTART;
    sigaction(SIGPROF, &sa, 0);
    set_timer(1000, 300000); /* skips reading the file and the first parse */
}

__attribute__((destructor)) static void finish(void) {
    char *path = getenv("SAMP_OUT"), line[512];
    if (!path) return;
    set_timer(0, 0);
    FILE *out = fopen(path, "w"), *maps = fopen("/proc/self/maps", "r");
    if (!out || !maps) return;
    while (fgets(line, sizeof line, maps))
        if (strstr(line, " r-xp ")) fprintf(out, "M %s", line);
    fclose(maps);
    int count = taken < MAX_SAMPLES ? taken : MAX_SAMPLES;
    for (int k = 0; k < count; k++) {
        fprintf(out, "S");
        for (int j = 0; j < WORDS && samples[k][j]; j++) fprintf(out, " %lx", samples[k][j]);
        fprintf(out, "\n");
    }
    fclose(out);
}
