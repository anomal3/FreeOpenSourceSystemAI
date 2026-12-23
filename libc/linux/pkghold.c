/* Программа Linux x86-64 без libc (23.12.2026): открытая программа, чей пакет
 * заменяют. Раз в секунду читает следующую страницу своего файла - страницы
 * образа ядро берёт с диска по обращению, и подменённый файл отдал бы чужие
 * байты. `pkghold [секунд]`; едет в пробных пакетах стенда (`lxhold`, `many`).
 *
 * `pkghold: alive N`, в конце `pkghold: done, every page whole` или
 * `pkghold: FAILED`.
 */

typedef long i64;

__asm__(".section .note.ABI-tag, \"a\", @note\n"
        ".balign 4\n"
        ".long 4, 16, 1\n"
        ".asciz \"GNU\"\n"
        ".long 0, 3, 2, 0\n"
        ".text\n");

enum { SYS_write = 1, SYS_nanosleep = 35, SYS_exit_group = 231 };
enum { PAGES = 240, WORDS = 1024 };

/* По странице на секунду: первое касание каждой - чтение с диска. */
static const volatile unsigned table[PAGES * WORDS] = {[0 ... PAGES * WORDS - 1] = 0x5afe5afe};

static i64 sys3(i64 n, i64 a, i64 b, i64 c) {
    i64 r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory");
    return r;
}

static void say(const char *text, int number) {
    char line[96];
    int at = 0;
    while (*text) line[at++] = *text++;
    if (number >= 0) {
        char digits[12];
        int count = 0;
        do digits[count++] = (char)('0' + number % 10);
        while (number /= 10);
        while (count) line[at++] = digits[--count];
    }
    line[at++] = '\n';
    sys3(SYS_write, 1, (i64)line, at);
}

__attribute__((used)) static void start_c(i64 *stack) {
    int seconds = 0;
    if (stack[0] > 1)
        for (const char *p = (const char *)stack[2]; *p >= '0' && *p <= '9'; p++) seconds = seconds * 10 + (*p - '0');
    if (seconds <= 0 || seconds > PAGES) seconds = 5;
    say("pkghold: holding", -1);
    for (int i = 0; i < seconds; i++) {
        i64 second[2] = {1, 0};
        sys3(SYS_nanosleep, (i64)second, 0, 0);
        for (int w = 0; w < WORDS; w++)
            if (table[i * WORDS + w] != 0x5afe5afe) {
                say("pkghold: FAILED at page ", i);
                sys3(SYS_exit_group, 1, 0, 0);
            }
        say("pkghold: alive ", i + 1);
    }
    say("pkghold: done, every page whole", -1);
    sys3(SYS_exit_group, 0, 0, 0);
}

__asm__(".globl _start\n_start:\n  xor %ebp, %ebp\n  mov %rsp, %rdi\n  and $-16, %rsp\n  call start_c\n");
