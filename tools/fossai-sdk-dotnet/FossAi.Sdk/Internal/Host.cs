using System;
using System.IO;
using System.Runtime.CompilerServices;
using System.Text;

namespace FossAi.Internal
{
    /// <summary>
    /// One door for every SDK member: the FossAi runtime <c>dotnet-lite</c> gets
    /// <see cref="Interop"/> (<c>InternalCall</c>), the real .NET gets <see cref="NativeMethods"/>
    /// (P/Invoke into <c>libfossai.so</c>). Each way lives in its own method, so that
    /// a runtime never compiles the other one's call.
    /// </summary>
    internal static class Host
    {
        /// <summary>Which runtime executes the program (probed once).</summary>
        internal static FossAiRuntimeKind Kind => FossAiRuntime.Kind;

        /// <summary>Desktop card; the card number or minus one.</summary>
        internal static int Notify(string title, string text) =>
            Kind == FossAiRuntimeKind.Lite ? Interop.Notify(title, text) : NotifyNative(title, text);

        /// <summary>System string by key; <c>null</c> if none.</summary>
        internal static string? SystemText(int key) =>
            Kind == FossAiRuntimeKind.Lite ? Interop.SystemText(key) : SystemTextNative(key);

        /// <summary>Raw system call; <c>long.MinValue</c> means no calls, <c>long.MinValue + 1</c> a refused number.</summary>
        internal static long Syscall(int number, long a0, long a1, long a2) =>
            Kind == FossAiRuntimeKind.Lite ? Interop.Syscall(number, a0, a1, a2) : NativeMethods.Syscall(number, a0, a1, a2);

        [MethodImpl(MethodImplOptions.NoInlining)]
        internal static bool ProbeLite() => Interop.IsHost() == 1;

        [MethodImpl(MethodImplOptions.NoInlining)]
        internal static bool ProbeNative() => NativeMethods.IsHost() == 1;

        [MethodImpl(MethodImplOptions.NoInlining)]
        private static int NotifyNative(string title, string text) => NativeMethods.Notify(AppName(), title, text);

        [MethodImpl(MethodImplOptions.NoInlining)]
        private static string? SystemTextNative(int key)
        {
            var buffer = new byte[256];
            var total = NativeMethods.SystemText(key, buffer, buffer.Length);
            if (total < 0)
            {
                return null;
            }
            if (total > buffer.Length)
            {
                buffer = new byte[total];
                total = Math.Min(NativeMethods.SystemText(key, buffer, buffer.Length), buffer.Length);
                if (total < 0)
                {
                    return null;
                }
            }
            return Encoding.UTF8.GetString(buffer, 0, total);
        }

        /// <summary>Who posts the card: the program's file without <c>.dll</c>, as <c>dotnet-lite</c> names it.</summary>
        private static string AppName()
        {
            var args = Environment.GetCommandLineArgs();
            var name = args.Length > 0 ? Path.GetFileName(args[0]) : string.Empty;
            return name.EndsWith(".dll", StringComparison.OrdinalIgnoreCase) ? name.Substring(0, name.Length - 4) : name;
        }
    }
}
