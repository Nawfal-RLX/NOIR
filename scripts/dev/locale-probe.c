// A test tool, never shipped: an LD_PRELOAD shim that records every call a process makes to
// setlocale(), with the three frames above it, and dumps the state of every locale category when it
// receives SIGUSR2. It is how the locale audit in docs/LOCALE.md was made: it shows who changes the
// locale (NOIR's own start-up call, GTK's gtk_init, ...) and what each category is at any moment.
//
//   gcc -shared -fPIC -O1 -o liblocale-probe.so locale-probe.c -ldl
//   LOCALE_PROBE_LOG=/tmp/probe.log LD_PRELOAD=$PWD/liblocale-probe.so ./noir
//   kill -USR2 <pid>      # appends "state: LC_NUMERIC=C LC_CTYPE=en_US.UTF-8 ..." for that process
#define _GNU_SOURCE
#include <dlfcn.h>
#include <execinfo.h>
#include <fcntl.h>
#include <locale.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static char *(*real_setlocale)(int, const char *);
static int out_fd = -1;
static __thread int busy;

static const struct {
  int id;
  const char *name;
} CATEGORIES[] = {
    {LC_CTYPE, "LC_CTYPE"},       {LC_NUMERIC, "LC_NUMERIC"}, {LC_TIME, "LC_TIME"},
    {LC_COLLATE, "LC_COLLATE"},   {LC_MONETARY, "LC_MONETARY"}, {LC_MESSAGES, "LC_MESSAGES"},
};

static const char *category_name(int c) {
  if (c == LC_ALL) return "LC_ALL";
  for (unsigned i = 0; i < sizeof CATEGORIES / sizeof *CATEGORIES; i++)
    if (CATEGORIES[i].id == c) return CATEGORIES[i].name;
  return "LC_?";
}

static void say(const char *fmt, ...) {
  char line[1024];
  va_list ap;
  va_start(ap, fmt);
  int n = vsnprintf(line, sizeof line, fmt, ap);
  va_end(ap);
  if (n > 0 && out_fd >= 0) (void)!write(out_fd, line, (size_t)(n < (int)sizeof line ? n : (int)sizeof line - 1));
}

static void init(void) {
  if (!real_setlocale) real_setlocale = dlsym(RTLD_NEXT, "setlocale");
  if (out_fd < 0) {
    const char *path = getenv("LOCALE_PROBE_LOG");
    out_fd = open(path ? path : "/dev/null", O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
  }
}

static void dump_state(int sig) {
  (void)sig;
  init();
  char buf[600];
  int len = snprintf(buf, sizeof buf, "[%d] state:", (int)getpid());
  for (unsigned i = 0; i < sizeof CATEGORIES / sizeof *CATEGORIES; i++) {
    const char *v = real_setlocale(CATEGORIES[i].id, NULL);
    len += snprintf(buf + len, sizeof buf - (size_t)len, " %s=%s", CATEGORIES[i].name, v ? v : "(null)");
  }
  buf[len++] = '\n';
  (void)!write(out_fd, buf, (size_t)len);
}

__attribute__((constructor)) static void start(void) {
  init();
  signal(SIGUSR2, dump_state);
}

char *setlocale(int category, const char *locale) {
  init();
  char *result = real_setlocale(category, locale);
  if (!busy) {
    busy = 1;
    say("[%d] setlocale(%s, %s%s%s) -> %s\n", (int)getpid(), category_name(category), locale ? "\"" : "", locale ? locale : "NULL",
        locale ? "\"" : "", result ? result : "NULL");
    void *frames[5];
    int n = backtrace(frames, 5);
    if (n > 1 && out_fd >= 0) backtrace_symbols_fd(frames + 1, n - 1, out_fd);
    busy = 0;
  }
  return result;
}
