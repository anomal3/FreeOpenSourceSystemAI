/*
 * fossai-jit-exec PROGRAM [ARG...] (nodejs package of FossAi, 29.11.2026):
 * run a native program installed by npm in the home (OpenCode on Bun,
 * Codex) with the package's `jit` right. A file outside /opt/<pkg> has no
 * right of its own and inherits it from whoever runs it; started from a
 * bash script (the Debian root has no `jit`), Bun's JavaScriptCore found no
 * write+execute memory ("bun:ffi requires the JIT"). This program lives in
 * /opt/nodejs/libexec, so it has the right and passes it on through execv.
 */
#include <stdio.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    if (argc < 2) {
        fputs("usage: fossai-jit-exec PROGRAM [ARG...]\n", stderr);
        return 2;
    }
    execv(argv[1], argv + 1);
    perror(argv[1]);
    return 127;
}
