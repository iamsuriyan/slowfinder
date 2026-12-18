// Loaded into C, C++ and Rust programs with LD_PRELOAD. Times the library
// calls that can wait, and saves the call stack of those that really did.
#define _GNU_SOURCE
#undef _FORTIFY_SOURCE
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <execinfo.h>
#include <fcntl.h>
#include <link.h>
#include <linux/futex.h>
#include <poll.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/file.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define MIN_WAIT 0.0003
static int out = -1;
// Connections with a question that has not been answered yet.
static char asked[4096];
#define KNOWN(fd) ((fd) >= 0 && (fd) < (int)sizeof asked)

static const char *answer_from(int fd) {
    if (!KNOWN(fd)) return "network";
    const char *kind = asked[fd] ? "network" : "stream";
    asked[fd] = 0;
    return kind;
}

static __thread int busy;
static char program[1000];

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

__attribute__((constructor)) static void start(void) {
    const char *path = getenv("SLOWFINDER_WAITS");
    if (!path) return;
    int fd = open(path, O_WRONLY | O_APPEND | O_CLOEXEC);
    // A high number, so the program gets the same file numbers as usual.
    if (fd >= 0) {
        out = fcntl(fd, F_DUPFD_CLOEXEC, 500);
        close(fd);
    }
    if (readlink("/proc/self/exe", program, sizeof program - 1) < 0) program[0] = 0;
    void *warm_up[2]; // the first call loads a library
    backtrace(warm_up, 2);
}

// One line per wait: start, end, process, thread, kind, detail, then the stack.
static void report(double began, double ended, const char *kind, const char *detail) {
    int saved = errno;
    busy = 1;
    char line[4000];
    void *stack[48];
    int depth = backtrace(stack, 48);
    int n = snprintf(line, sizeof line, "%.6f\t%.6f\t%d\t%ld\t%s\t%s", began, ended, getpid(), syscall(SYS_gettid), kind, detail);
    for (int i = 2; i < depth && n < (int)sizeof line - 300; i++) {
        Dl_info info;
        struct link_map *map;
        if (!dladdr1(stack[i], &info, (void **)&map, RTLD_DL_LINKMAP) || !info.dli_fname) continue;
        const char *file = map->l_name && *map->l_name ? map->l_name : program;
        n += snprintf(line + n, sizeof line - n, "\t%.200s\t%lx", file, (long)stack[i] - (long)map->l_addr);
    }
    line[n++] = '\n';
    if (syscall(SYS_write, out, line, n) < 0) out = -1;
    busy = 0;
    errno = saved;
}

// What a file number stands for. Fills in the address of a server.
static const char *kind_of(int fd, char *detail, int size) {
    struct stat st;
    if (fstat(fd, &st)) return "idle";
    if (S_ISREG(st.st_mode) || S_ISBLK(st.st_mode)) return "disk";
    if (!S_ISSOCK(st.st_mode)) return "idle";
    int listening = 0;
    socklen_t len = sizeof listening;
    if (!getsockopt(fd, SOL_SOCKET, SO_ACCEPTCONN, &listening, &len) && listening) return "incoming";
    struct sockaddr_storage a;
    len = sizeof a;
    if (getpeername(fd, (struct sockaddr *)&a, &len)) return "network";
    char host[INET6_ADDRSTRLEN] = "";
    if (a.ss_family == AF_INET) {
        struct sockaddr_in *in = (void *)&a;
        inet_ntop(AF_INET, &in->sin_addr, host, sizeof host);
        snprintf(detail, size, "%s:%d", host, ntohs(in->sin_port));
    } else if (a.ss_family == AF_INET6) {
        struct sockaddr_in6 *in = (void *)&a;
        inet_ntop(AF_INET6, &in->sin6_addr, host, sizeof host);
        snprintf(detail, size, "[%s]:%d", host, ntohs(in->sin6_port));
    }
    return "network";
}

static const char *kind_of_set(const struct pollfd *fds, nfds_t n, char *detail, int size) {
    int servers = 0, server = -1;
    for (nfds_t i = 0; i < n; i++) {
        if (fds[i].fd < 0) continue;
        char peer[80] = "";
        const char *kind = kind_of(fds[i].fd, peer, sizeof peer);
        if (!strcmp(kind, "incoming")) return "idle";
        if (!strcmp(kind, "network")) {
            servers++;
            server = fds[i].fd;
            snprintf(detail, size, "%s", peer);
        }
    }
    // Several at once means the program already overlaps its requests.
    return servers == 1 ? answer_from(server) : "idle";
}

#define REAL(name) static __typeof__(name) *real; if (!real) real = (__typeof__(real))dlsym(RTLD_NEXT, #name)
#define TIMED(type, call) double began = out >= 0 && !busy ? now() : 0; type result = call; double ended = began ? now() : 0
#define SLOW (began && ended - began >= MIN_WAIT)
#define SEND_CALL(type, name, params, args) \
    type name params { \
        REAL(name); \
        if (KNOWN(fd)) asked[fd] = 1; \
        TIMED(type, real args); \
        if (SLOW) { char d[80] = ""; int e = errno; const char *k = kind_of(fd, d, sizeof d); errno = e; report(began, ended, k, d); } \
        return result; \
    }
#define READ_CALL(type, name, params, args) \
    type name params { \
        REAL(name); \
        TIMED(type, real args); \
        if (SLOW) { char d[80] = ""; int e = errno; const char *k = kind_of(fd, d, sizeof d); if (!strcmp(k, "network")) k = answer_from(fd); errno = e; report(began, ended, k, d); } \
        return result; \
    }
#define KIND_CALL(type, name, params, args, kind) \
    type name params { \
        REAL(name); \
        TIMED(type, real args); \
        if (SLOW) report(began, ended, kind, ""); \
        return result; \
    }

READ_CALL(ssize_t, read, (int fd, void *b, size_t n), (fd, b, n))
SEND_CALL(ssize_t, write, (int fd, const void *b, size_t n), (fd, b, n))
READ_CALL(ssize_t, pread, (int fd, void *b, size_t n, off_t o), (fd, b, n, o))
READ_CALL(ssize_t, pread64, (int fd, void *b, size_t n, off64_t o), (fd, b, n, o))
SEND_CALL(ssize_t, pwrite, (int fd, const void *b, size_t n, off_t o), (fd, b, n, o))
SEND_CALL(ssize_t, pwrite64, (int fd, const void *b, size_t n, off64_t o), (fd, b, n, o))
READ_CALL(ssize_t, readv, (int fd, const struct iovec *v, int n), (fd, v, n))
SEND_CALL(ssize_t, writev, (int fd, const struct iovec *v, int n), (fd, v, n))
READ_CALL(ssize_t, recv, (int fd, void *b, size_t n, int f), (fd, b, n, f))
READ_CALL(ssize_t, recvfrom, (int fd, void *b, size_t n, int f, struct sockaddr *a, socklen_t *l), (fd, b, n, f, a, l))
READ_CALL(ssize_t, recvmsg, (int fd, struct msghdr *m, int f), (fd, m, f))
SEND_CALL(ssize_t, send, (int fd, const void *b, size_t n, int f), (fd, b, n, f))
SEND_CALL(ssize_t, sendto, (int fd, const void *b, size_t n, int f, const struct sockaddr *a, socklen_t l), (fd, b, n, f, a, l))
SEND_CALL(ssize_t, sendmsg, (int fd, const struct msghdr *m, int f), (fd, m, f))
SEND_CALL(int, connect, (int fd, const struct sockaddr *a, socklen_t l), (fd, a, l))
// The checked versions that compilers use with _FORTIFY_SOURCE.
ssize_t __read_chk(int, void *, size_t, size_t);
ssize_t __pread_chk(int, void *, size_t, off_t, size_t);
ssize_t __pread64_chk(int, void *, size_t, off64_t, size_t);
ssize_t __recv_chk(int, void *, size_t, size_t, int);
ssize_t __recvfrom_chk(int, void *, size_t, size_t, int, struct sockaddr *, socklen_t *);
int __poll_chk(struct pollfd *, nfds_t, int, size_t);
READ_CALL(ssize_t, __read_chk, (int fd, void *b, size_t n, size_t s), (fd, b, n, s))
READ_CALL(ssize_t, __pread_chk, (int fd, void *b, size_t n, off_t o, size_t s), (fd, b, n, o, s))
READ_CALL(ssize_t, __pread64_chk, (int fd, void *b, size_t n, off64_t o, size_t s), (fd, b, n, o, s))
READ_CALL(ssize_t, __recv_chk, (int fd, void *b, size_t n, size_t s, int f), (fd, b, n, s, f))
READ_CALL(ssize_t, __recvfrom_chk, (int fd, void *b, size_t n, size_t s, int f, struct sockaddr *a, socklen_t *l), (fd, b, n, s, f, a, l))

KIND_CALL(int, fsync, (int fd), (fd), "save")
KIND_CALL(int, fdatasync, (int fd), (fd), "save")
KIND_CALL(int, flock, (int fd, int op), (fd, op), "lock")
KIND_CALL(int, accept, (int fd, struct sockaddr *a, socklen_t *l), (fd, a, l), "idle")
KIND_CALL(int, accept4, (int fd, struct sockaddr *a, socklen_t *l, int f), (fd, a, l, f), "idle")
KIND_CALL(int, epoll_wait, (int fd, struct epoll_event *e, int n, int t), (fd, e, n, t), "idle")
KIND_CALL(int, epoll_pwait, (int fd, struct epoll_event *e, int n, int t, const sigset_t *s), (fd, e, n, t, s), "idle")
KIND_CALL(int, nanosleep, (const struct timespec *t, struct timespec *r), (t, r), "sleep")
KIND_CALL(int, clock_nanosleep, (clockid_t c, int f, const struct timespec *t, struct timespec *r), (c, f, t, r), "sleep")
KIND_CALL(int, usleep, (useconds_t t), (t), "sleep")
KIND_CALL(unsigned, sleep, (unsigned t), (t), "sleep")
KIND_CALL(pid_t, waitpid, (pid_t p, int *s, int o), (p, s, o), "process")
KIND_CALL(pid_t, wait4, (pid_t p, int *s, int o, struct rusage *r), (p, s, o, r), "process")
KIND_CALL(int, waitid, (idtype_t t, id_t p, siginfo_t *i, int o), (t, p, i, o), "process")
KIND_CALL(int, pthread_mutex_lock, (pthread_mutex_t *m), (m), "lock")
KIND_CALL(int, pthread_rwlock_rdlock, (pthread_rwlock_t *l), (l), "lock")
KIND_CALL(int, pthread_rwlock_wrlock, (pthread_rwlock_t *l), (l), "lock")
KIND_CALL(int, pthread_join, (pthread_t t, void **r), (t, r), "idle")
KIND_CALL(int, pthread_cond_wait, (pthread_cond_t *c, pthread_mutex_t *m), (c, m), "idle")
KIND_CALL(int, pthread_cond_timedwait, (pthread_cond_t *c, pthread_mutex_t *m, const struct timespec *t), (c, m, t), "idle")
KIND_CALL(int, pthread_cond_clockwait, (pthread_cond_t *c, pthread_mutex_t *m, clockid_t k, const struct timespec *t), (c, m, k, t), "idle")
KIND_CALL(int, sem_wait, (sem_t *s), (s), "idle")

#define POLL_CALL(name, params, args) \
    int name params { \
        REAL(name); \
        TIMED(int, real args); \
        if (SLOW) { char d[80] = ""; int e = errno; const char *k = kind_of_set(fds, n, d, sizeof d); errno = e; report(began, ended, k, d); } \
        return result; \
    }
POLL_CALL(poll, (struct pollfd *fds, nfds_t n, int t), (fds, n, t))
POLL_CALL(__poll_chk, (struct pollfd *fds, nfds_t n, int t, size_t s), (fds, n, t, s))
POLL_CALL(ppoll, (struct pollfd *fds, nfds_t n, const struct timespec *t, const sigset_t *s), (fds, n, t, s))

int select(int n, fd_set *r, fd_set *w, fd_set *x, struct timeval *t) {
    REAL(select);
    // select() changes the sets, so note which files were asked for.
    struct pollfd asked[16];
    nfds_t count = 0;
    for (int fd = 0; out >= 0 && !busy && fd < n && count < 16; fd++)
        if ((r && FD_ISSET(fd, r)) || (w && FD_ISSET(fd, w))) asked[count++].fd = fd;
    TIMED(int, real(n, r, w, x, t));
    if (SLOW) {
        char d[80] = "";
        int e = errno;
        const char *k = count ? kind_of_set(asked, count, d, sizeof d) : "sleep";
        errno = e;
        report(began, ended, k, d);
    }
    return result;
}

// Rust's locks call the system directly.
long syscall(long number, ...) {
    static long (*real)(long, ...);
    if (!real) real = (long (*)(long, ...))dlsym(RTLD_NEXT, "syscall");
    va_list l;
    va_start(l, number);
    long a = va_arg(l, long), b = va_arg(l, long), c = va_arg(l, long), d = va_arg(l, long), e = va_arg(l, long), f = va_arg(l, long);
    va_end(l);
    if (number != SYS_futex) return real(number, a, b, c, d, e, f);
    int op = b & FUTEX_CMD_MASK;
    TIMED(long, real(number, a, b, c, d, e, f));
    if (SLOW && (op == FUTEX_WAIT || op == FUTEX_WAIT_BITSET)) report(began, ended, "futex", "");
    return result;
}
