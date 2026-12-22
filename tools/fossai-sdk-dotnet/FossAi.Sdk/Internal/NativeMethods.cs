using System.Runtime.InteropServices;

namespace FossAi.Internal
{
    /// <summary>
    /// P/Invoke into <c>libfossai.so</c> - the FossAi SDK on the real .NET (CoreCLR).
    /// The library comes with the <c>dotnet</c> component (<c>/opt/dotnet/lib</c>) and makes
    /// the native FossAi call itself (through the SDK gate <c>/dev/fossai-sdk</c> under the
    /// Linux layer). Names and signatures must not change without editing
    /// <c>libc/linux/libfossai.c</c>.
    /// </summary>
    internal static partial class NativeMethods
    {
        private const string Library = "fossai";

        /// <summary><c>1</c> when the library reaches the FossAi kernel.</summary>
        [LibraryImport(Library, EntryPoint = "fossai_is_host")]
        internal static partial int IsHost();

        /// <summary>Desktop card from <paramref name="app"/>; the card number or minus one.</summary>
        [LibraryImport(Library, EntryPoint = "fossai_notify", StringMarshalling = StringMarshalling.Utf8)]
        internal static partial int Notify(string? app, string title, string text);

        /// <summary>System string by key into <paramref name="buffer"/>; its full length or a negative number.</summary>
        [LibraryImport(Library, EntryPoint = "fossai_systext")]
        internal static partial int SystemText(int key, [Out] byte[] buffer, int size);

        /// <summary>Native FossAi call; <c>long.MinValue</c> - no FossAi, <c>long.MinValue + 1</c> - the gate refuses the number.</summary>
        [LibraryImport(Library, EntryPoint = "fossai_syscall")]
        internal static partial long Syscall(int number, long a0, long a1, long a2);
    }
}
