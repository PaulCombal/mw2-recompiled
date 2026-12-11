// sampler.so: a profiler for when perf is refused (kernel.perf_event_paranoid above 2).
// An LD_PRELOAD SIGPROF sampler: 1 kHz of the process's CPU time, the pc, the word on top
// of the stack and the thread of each sample, written to SAMPLER_OUT at exit with the
// process's maps and its threads' names. Only an executable named mw2 samples (a build's,
// not a player folder's mw2-sp or mw2-mp), and only with SAMPLER_OUT set.
//
//   cc -O2 -shared -fPIC -o diagnosis/sampler.so tools/sampler/sampler.c
//   LD_PRELOAD=$PWD/diagnosis/sampler.so SAMPLER_OUT=$PWD/diagnosis/x.samples cargo xtask run flight ...
//   cargo xtask report samples diagnosis/x.samples build/mw2 <thread>   (flat, by function)
//   cargo xtask report samples-libs diagnosis/x.samples <thread>        (in shared libraries)
//
// <thread> is a thread's name, or its id for one that exited before the dump: the ring's
// consumer and the recorder have, and show as the two busiest bare ids; the consumer is the
// one with Execute and Draw on top. glibc's memcpy and memset show as
// __nss_database_lookup. No call stacks.
#define _GNU_SOURCE
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <sys/syscall.h>
#include <ucontext.h>
#include <unistd.h>
#include <dirent.h>
#define MAX (1 << 21)
static struct { unsigned long pc, top; int tid; } *samples;
static volatile long count;
static void handler(int sig, siginfo_t* info, void* context)
{
    ucontext_t* u = context;
    long i = __sync_fetch_and_add(&count, 1);
    if (i >= MAX) return;
    samples[i].pc = u->uc_mcontext.gregs[REG_RIP];
    // The word on top of the stack: a leaf such as memcpy's return address.
    samples[i].top = *(unsigned long*)u->uc_mcontext.gregs[REG_RSP];
    samples[i].tid = (int)syscall(SYS_gettid);
}
static void dump(void)
{
    struct itimerval off = {0}; setitimer(ITIMER_PROF, &off, NULL);
    const char* path = getenv("SAMPLER_OUT"); if (!path || !samples) return;
    FILE* f = fopen(path, "w"); if (!f) return;
    FILE* m = fopen("/proc/self/maps", "r"); char line[1024];
    while (m && fgets(line, sizeof line, m)) if (strstr(line, " r-xp ")) fprintf(f, "M %s", line);
    if (m) fclose(m);
    DIR* d = opendir("/proc/self/task"); struct dirent* e;
    while (d && (e = readdir(d))) { if (e->d_name[0] == '.') continue; char p[300], n[64] = "";
        snprintf(p, sizeof p, "/proc/self/task/%s/comm", e->d_name); FILE* c = fopen(p, "r");
        if (c) { if (fgets(n, sizeof n, c)) fprintf(f, "T %s %s", e->d_name, n); fclose(c); } }
    long n = count < MAX ? count : MAX;
    for (long i = 0; i < n; i++) fprintf(f, "S %d %lx %lx\n", samples[i].tid, samples[i].pc, samples[i].top);
    fclose(f);
}
__attribute__((constructor)) static void start(void)
{
    if (!getenv("SAMPLER_OUT")) return;
    char exe[512] = ""; ssize_t n = readlink("/proc/self/exe", exe, sizeof exe - 1);
    if (n < 4 || strcmp(exe + n - 4, "/mw2")) return;
    samples = calloc(MAX, sizeof *samples);
    struct sigaction sa = {0}; sa.sa_sigaction = handler; sa.sa_flags = SA_SIGINFO | SA_RESTART;
    sigaction(SIGPROF, &sa, NULL);
    struct itimerval t = { {0, 1000}, {0, 1000} }; setitimer(ITIMER_PROF, &t, NULL);
    atexit(dump);
}
void _exit(int code) { dump(); syscall(SYS_exit_group, code); __builtin_unreachable(); }
