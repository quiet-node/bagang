/* A full disk at one chosen write, for the tests in disk_full.rs, which compile this file and preload it into the `bagang serve` they start. A small disk refuses only the first write that finds no room, so it never reaches a rename or a sync.
 *
 * While the file NOSPACE_ON exists, each call named NOSPACE_CALL on a path that the pattern NOSPACE_PATH matches fails with ENOSPC, or ends the process when NOSPACE_KILL is set, and adds a line to that file. Every other call goes through. While it exists, no file whose path the pattern NOSPACE_KEEP matches can be removed. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <fnmatch.h>
#include <limits.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define REAL(call) ((__typeof__(&call))dlsym(RTLD_NEXT, #call))

static int full(const char *call, const char *path) {
    const char *on = getenv("NOSPACE_ON");
    if (access(on, F_OK) || strcmp(call, getenv("NOSPACE_CALL")) || fnmatch(getenv("NOSPACE_PATH"), path, 0)) return 0;
    int fired = REAL(open64)(on, O_WRONLY | O_APPEND);
    dprintf(fired, "%s %s\n", call, path);
    close(fired);
    if (getenv("NOSPACE_KILL")) raise(SIGKILL);
    errno = ENOSPC;
    return 1;
}

static int full_file(const char *call, int fd) {
    char link[64], path[PATH_MAX] = "";
    int before = errno;
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    if (readlink(link, path, sizeof path - 1) < 0) errno = before;
    return full(call, path);
}

int mkdir(const char *path, mode_t mode) { return full("mkdir", path) ? -1 : REAL(mkdir)(path, mode); }

int rename(const char *from, const char *to) { return full("rename", to) ? -1 : REAL(rename)(from, to); }

int unlink(const char *path) {
    const char *keep = getenv("NOSPACE_KEEP");
    if (!keep || access(getenv("NOSPACE_ON"), F_OK) || fnmatch(keep, path, 0)) return REAL(unlink)(path);
    errno = EIO;
    return -1;
}

int open64(const char *path, int flags, ...) {
    va_list rest;
    va_start(rest, flags);
    mode_t mode = flags & O_CREAT ? va_arg(rest, mode_t) : 0;
    va_end(rest);
    return flags & O_EXCL && full("create", path) ? -1 : REAL(open64)(path, flags, mode);
}

/* SQLite syncs a file it opened for writing, and the engine one it opened for reading: only the second is a "sync". */
int fsync(int fd) { return (fcntl(fd, F_GETFL) & O_ACCMODE) == O_RDONLY && full_file("sync", fd) ? -1 : REAL(fsync)(fd); }

ssize_t write(int fd, const void *from, size_t size) { return full_file("write", fd) ? -1 : REAL(write)(fd, from, size); }

ssize_t pwrite(int fd, const void *from, size_t size, off_t at) { return full_file("write", fd) ? -1 : REAL(pwrite)(fd, from, size, at); }

ssize_t pwrite64(int fd, const void *from, size_t size, off64_t at) { return full_file("write", fd) ? -1 : REAL(pwrite64)(fd, from, size, at); }

ssize_t copy_file_range(int from, off64_t *start, int to, off64_t *at, size_t size, unsigned flags) {
    return full_file("write", to) ? -1 : REAL(copy_file_range)(from, start, to, at, size, flags);
}
