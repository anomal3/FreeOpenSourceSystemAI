/* Linux x86-64 program without libc (23.12.2026): does the output of a NATIVE
 * FossAi program started by a Linux one reach its parent?
 *
 * Roman's AI agent (Node, `child_process.spawn`) saw nothing of `ddk`: Node
 * gives its children UNIX sockets as 0-2, and `write` of a native program into
 * a socket of the Linux layer was refused. Three kinds of 1/2 - a file, a
 * pipe, a socket pair - two native programs (stdout; stderr) and their exit
 * codes; and stdin through the socket (`cat`).
 *
 * `nativeout: ok <what>` / `nativeout: FAILED <what>`, then `nativeout: N failed`.
 */

typedef unsigned long u64;
typedef long i64;

__asm__(".section .note.ABI-tag, \"a\", @note\n"
        ".balign 4\n"
        ".long 4, 16, 1\n"
        ".asciz \"GNU\"\n"
        ".long 0, 3, 2, 0\n"
        ".text\n");

enum { SYS_read = 0, SYS_write = 1, SYS_open = 2, SYS_close = 3, SYS_lseek = 8, SYS_pipe = 22, SYS_dup2 = 33, SYS_shutdown = 48,
       SYS_socketpair = 53, SYS_fork = 57, SYS_execve = 59, SYS_wait4 = 61, SYS_exit_group = 231 };

static i64 sys4(i64 n, i64 a, i64 b, i64 c, i64 d) {
    register i64 r10 __asm__("r10") = d;
    i64 ret;
    __asm__ volatile("syscall" : "=a"(ret) : "a"(n), "D"(a), "S"(b), "d"(c), "r"(r10) : "rcx", "r11", "memory");
    return ret;
}
#define sys3(n, a, b, c) sys4(n, (i64)(a), (i64)(b), (i64)(c), 0)

void *memset(void *d, int c, u64 n) {
    unsigned char *p = d;
    while (n--) *p++ = (unsigned char)c;
    return d;
}
void *memcpy(void *d, const void *s, u64 n) {
    unsigned char *p = d;
    const unsigned char *q = s;
    while (n--) *p++ = *q++;
    return d;
}
static u64 len(const char *s) {
    u64 n = 0;
    while (s[n]) n++;
    return n;
}
static void put(const char *s) { sys3(SYS_write, 1, s, len(s)); }
static int failed;
static void check(int ok, const char *a, const char *b) {
    char line[160];
    u64 n = 0;
    const char *parts[] = {ok ? "nativeout: ok " : "nativeout: FAILED ", a, b, "\n"};
    for (int i = 0; i < 4; i++)
        for (const char *p = parts[i]; *p && n + 1 < sizeof(line); p++) line[n++] = *p;
    line[n] = 0;
    put(line);
    failed += !ok;
}
static int has(const char *text, i64 n, const char *want) {
    u64 w = len(want);
    for (i64 i = 0; i + (i64)w <= n; i++) {
        u64 j = 0;
        while (j < w && text[i + (i64)j] == want[j]) j++;
        if (j == w) return 1;
    }
    return 0;
}

enum { AS_FILE, AS_PIPE, AS_SOCKET };
static char out[8192];

/* Run `argv` with 1 and 2 (and 0 of the socket) as `kind`; its output into
 * `out`, `*code` - the exit code. */
static i64 run(int kind, char *const argv[], const char *input, int *code) {
    int ends[2] = {-1, -1};
    if (kind == AS_FILE) {
        ends[1] = (int)sys3(SYS_open, "/root/nativeout.txt", 02 | 0100 | 01000, 0644);
        ends[0] = ends[1];
    } else if (kind == AS_PIPE) {
        sys3(SYS_pipe, ends, 0, 0);
    } else {
        sys4(SYS_socketpair, 1, 1, 0, (i64)ends);
    }
    if (ends[1] < 0) return -1;
    i64 pid = sys3(SYS_fork, 0, 0, 0);
    if (pid == 0) {
        static char *const env[] = {"PATH=/bin", 0};
        if (kind == AS_SOCKET) sys3(SYS_dup2, ends[1], 0, 0);
        sys3(SYS_dup2, ends[1], 1, 0);
        sys3(SYS_dup2, ends[1], 2, 0);
        for (int fd = 3; fd < 16; fd++) sys3(SYS_close, fd, 0, 0);
        i64 err = sys3(SYS_execve, argv[0], argv, env);
        sys3(SYS_exit_group, 200 - err, 0, 0); /* 202 - ENOENT, 213 - EACCES */
    }
    if (kind != AS_FILE) sys3(SYS_close, ends[1], 0, 0);
    if (input && kind == AS_SOCKET) {
        sys3(SYS_write, ends[0], input, len(input));
        sys3(SYS_shutdown, ends[0], 1, 0);
    }
    i64 n = 0, got;
    int status = 0;
    if (kind == AS_FILE) {
        sys4(SYS_wait4, pid, (i64)&status, 0, 0);
        sys3(SYS_lseek, ends[0], 0, 0);
    }
    while (n < (i64)sizeof(out) - 1 && (got = sys3(SYS_read, ends[0], out + n, sizeof(out) - 1 - (u64)n)) > 0) n += got;
    if (kind != AS_FILE) sys4(SYS_wait4, pid, (i64)&status, 0, 0);
    sys3(SYS_close, ends[0], 0, 0);
    *code = (status >> 8) & 0xff;
    return n;
}

__attribute__((used)) static void start_c(void) {
    static const char *const names[] = {"a file", "a pipe", "a socket (Node's spawn)"};
    static char *const usage[] = {"/bin/fetch", 0};
    static char *const missing[] = {"/usr/lib/coreutils/bin/ls", "/no-such-23", 0};
    static char *const cat[] = {"/usr/lib/coreutils/bin/cat", 0};
    int code;
    for (int kind = AS_FILE; kind <= AS_SOCKET; kind++) {
        i64 n = run(kind, usage, 0, &code);
        check(n > 0 && has(out, n, "https://"), "stdout of a native program into ", names[kind]);
        check(code == 2, "its exit code, ", names[kind]);
        n = run(kind, missing, 0, &code);
        check(n > 0 && has(out, n, "no-such-23"), "stderr of a native program into ", names[kind]);
        check(code == 2, "the exit code of ls, ", names[kind]);
        if (code >= 200) {
            char why[] = "nativeout: execve failed with 000\n";
            why[29] = (char)('0' + (code - 200) / 100), why[30] = (char)('0' + (code - 200) / 10 % 10), why[31] = (char)('0' + (code - 200) % 10);
            put(why);
        }
    }
    i64 n = run(AS_SOCKET, cat, "through-the-socket\n", &code);
    check(has(out, n, "through-the-socket") && code == 0, "stdin of a native program from ", names[AS_SOCKET]);
    char tail[] = "nativeout: 0 failed\n";
    tail[11] = (char)('0' + (failed > 9 ? 9 : failed));
    put(tail);
    sys3(SYS_exit_group, failed != 0, 0, 0);
}

__asm__(".globl _start\n_start:\n  xor %ebp, %ebp\n  and $-16, %rsp\n  call start_c\n");
