using System.Runtime.CompilerServices;

namespace FossAi.Internal
{
    /// <summary>
    /// Bridge to the FossAi runtime. Every method here is an <c>InternalCall</c>:
    /// the FossAi runtime (<c>crates/clr-vm</c>) binds it to Rust by full name
    /// (<c>FossAi.Internal.Interop::Notify(string,string)</c>), like members of the base
    /// library. On Windows and in regular .NET these methods do not exist, so every
    /// call is guarded by <see cref="FossAiRuntime.IsFossAi"/>.
    /// Names and signatures must not change without editing <c>natives.rs</c>.
    /// </summary>
    internal static class Interop
    {
        /// <summary>Always <c>1</c> when the FossAi runtime executes the program.</summary>
        [MethodImpl(MethodImplOptions.InternalCall)]
        internal static extern int IsHost();

        /// <summary>Desktop card; the card number or minus one.</summary>
        [MethodImpl(MethodImplOptions.InternalCall)]
        internal static extern int Notify(string title, string text);

        /// <summary>System string by key (0 version, 1 architecture, 2 computer name, 3 user); <c>null</c> if none.</summary>
        [MethodImpl(MethodImplOptions.InternalCall)]
        internal static extern string? SystemText(int key);

        /// <summary>Raw system call; <c>long.MinValue</c> means the runtime has no calls.</summary>
        [MethodImpl(MethodImplOptions.InternalCall)]
        internal static extern long Syscall(int number, long a0, long a1, long a2);
    }
}
