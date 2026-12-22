using System;
using FossAi.Internal;

namespace FossAi
{
    /// <summary>
    /// Which runtime executes the program in FossAi.
    /// </summary>
    public enum FossAiRuntimeKind
    {
        /// <summary>Not FossAi: Windows, Visual Studio, regular .NET elsewhere. SDK members are stubs.</summary>
        None = 0,

        /// <summary>The small FossAi runtime <c>dotnet-lite</c> (<c>crates/clr-vm</c>): WinForms programs and small tools.</summary>
        Lite = 1,

        /// <summary>The real .NET (CoreCLR) of the <c>dotnet</c> component: the SDK talks to the kernel through <c>libfossai.so</c> (P/Invoke).</summary>
        CoreClr = 2,
    }

    /// <summary>
    /// Tells where the program runs: inside FossAi or elsewhere, for example
    /// under Visual Studio on Windows.
    /// </summary>
    public static class FossAiRuntime
    {
        /// <summary>
        /// Version of this SDK's API. It grows when new members appear; old
        /// members stay. It matches <c>fossai_sdk::API_VERSION</c> of the Rust SDK.
        /// </summary>
        public const int ApiVersion = 2;

        private static int state = -1; // -1 - not probed yet, else (int)FossAiRuntimeKind

        /// <summary>
        /// <c>true</c> if the program runs in FossAi - on the FossAi runtime <c>dotnet-lite</c>
        /// or on the real .NET of the <c>dotnet</c> component; on Windows and in regular .NET
        /// elsewhere it is <c>false</c>, and every SDK member works as a stub instead of failing.
        /// </summary>
        public static bool IsFossAi => Kind != FossAiRuntimeKind.None;

        /// <summary>
        /// Which runtime executes the program (<see cref="FossAiRuntimeKind.None"/> outside FossAi).
        /// </summary>
        public static FossAiRuntimeKind Kind
        {
            get
            {
                if (state < 0)
                {
                    state = (int)Probe();
                }
                return (FossAiRuntimeKind)state;
            }
        }

        private static FossAiRuntimeKind Probe()
        {
            try
            {
                if (Host.ProbeLite())
                {
                    return FossAiRuntimeKind.Lite;
                }
            }
            catch (Exception)
            {
                // Regular .NET: the InternalCall has no implementation.
            }
            try
            {
                if (Host.ProbeNative())
                {
                    return FossAiRuntimeKind.CoreClr;
                }
            }
            catch (Exception)
            {
                // No libfossai.so (Windows, Linux outside FossAi) or no gate.
            }
            return FossAiRuntimeKind.None;
        }
    }
}
