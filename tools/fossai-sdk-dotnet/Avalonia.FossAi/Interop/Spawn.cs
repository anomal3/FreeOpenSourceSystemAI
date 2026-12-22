// Starting a system program with pipes on its standard input and output (the file dialog
// /bin/filedlg). Not System.Diagnostics.Process: it forks, and a fork of a CoreCLR process with its
// gigabytes of reserved address space is refused by the Linux layer ("Cannot allocate memory").
// posix_spawn of glibc is clone(CLONE_VM | CLONE_VFORK) + execve: nothing is copied.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

namespace Avalonia.FossAi.Interop
{
    internal static unsafe class Spawn
    {
        private const int O_CLOEXEC = 0x80000;
        private const int EINTR = 4;

        [DllImport("libc.so.6", SetLastError = true)]
        private static extern int pipe2(int* fds, int flags);

        [DllImport("libc.so.6")]
        private static extern int posix_spawn_file_actions_init(IntPtr actions);

        [DllImport("libc.so.6")]
        private static extern int posix_spawn_file_actions_adddup2(IntPtr actions, int fd, int newfd);

        [DllImport("libc.so.6")]
        private static extern int posix_spawn_file_actions_destroy(IntPtr actions);

        [DllImport("libc.so.6")]
        private static extern int posix_spawn(out int pid, IntPtr path, IntPtr actions, IntPtr attributes, IntPtr* argv, IntPtr* envp);

        [DllImport("libc.so.6", SetLastError = true)]
        private static extern nint write(int fd, byte* buffer, nint count);

        [DllImport("libc.so.6", SetLastError = true)]
        private static extern nint read(int fd, byte* buffer, nint count);

        [DllImport("libc.so.6")]
        private static extern int close(int fd);

        [DllImport("libc.so.6", SetLastError = true)]
        private static extern int waitpid(int pid, out int status, int options);

        /// <summary>Runs <paramref name="path"/> with <paramref name="input"/> on its standard input and
        /// returns its standard output (blocking: call it off the UI thread). Null - it did not start.</summary>
        public static string? Run(string path, string[] args, string input, out string error)
        {
            error = "";
            var toChild = stackalloc int[2];
            var fromChild = stackalloc int[2];
            if (pipe2(toChild, O_CLOEXEC) != 0)
            {
                error = "pipe: " + Marshal.GetLastPInvokeError();
                return null;
            }
            if (pipe2(fromChild, O_CLOEXEC) != 0)
            {
                error = "pipe: " + Marshal.GetLastPInvokeError();
                close(toChild[0]);
                close(toChild[1]);
                return null;
            }
            var strings = new List<IntPtr>();
            IntPtr Utf8(string s)
            {
                var p = Marshal.StringToCoTaskMemUTF8(s);
                strings.Add(p);
                return p;
            }
            var actions = Marshal.AllocHGlobal(256);
            int pid = -1;
            try
            {
                var argv = new IntPtr[args.Length + 2];
                argv[0] = Utf8(path);
                for (var i = 0; i < args.Length; i++)
                {
                    argv[i + 1] = Utf8(args[i]);
                }
                var env = new List<IntPtr>();
                foreach (DictionaryEntry pair in Environment.GetEnvironmentVariables())
                {
                    env.Add(Utf8($"{pair.Key}={pair.Value}"));
                }
                env.Add(IntPtr.Zero);
                var envp = env.ToArray();
                posix_spawn_file_actions_init(actions);
                // dup2 clears close-on-exec for 0 and 1; the other ends close at exec.
                posix_spawn_file_actions_adddup2(actions, toChild[0], 0);
                posix_spawn_file_actions_adddup2(actions, fromChild[1], 1);
                int answer;
                fixed (IntPtr* a = argv)
                fixed (IntPtr* e = envp)
                {
                    answer = posix_spawn(out pid, argv[0], actions, IntPtr.Zero, a, e);
                }
                posix_spawn_file_actions_destroy(actions);
                if (answer != 0)
                {
                    error = "posix_spawn: error " + answer;
                    close(toChild[0]);
                    close(toChild[1]);
                    close(fromChild[0]);
                    close(fromChild[1]);
                    return null;
                }
            }
            finally
            {
                Marshal.FreeHGlobal(actions);
                foreach (var p in strings)
                {
                    Marshal.FreeCoTaskMem(p);
                }
            }
            close(toChild[0]);
            close(fromChild[1]);
            var bytes = Encoding.UTF8.GetBytes(input);
            fixed (byte* b = bytes)
            {
                nint sent = 0;
                while (sent < bytes.Length)
                {
                    var n = write(toChild[1], b + sent, bytes.Length - sent);
                    if (n < 0 && Marshal.GetLastPInvokeError() == EINTR)
                    {
                        continue;
                    }
                    if (n <= 0)
                    {
                        break;
                    }
                    sent += n;
                }
            }
            close(toChild[1]);
            var output = new List<byte>();
            var chunk = stackalloc byte[4096];
            while (true)
            {
                var n = read(fromChild[0], chunk, 4096);
                if (n < 0 && Marshal.GetLastPInvokeError() == EINTR)
                {
                    continue;
                }
                if (n <= 0)
                {
                    break;
                }
                output.AddRange(new ReadOnlySpan<byte>(chunk, (int)n).ToArray());
            }
            close(fromChild[0]);
            waitpid(pid, out _, 0);
            return Encoding.UTF8.GetString(output.ToArray());
        }
    }
}
