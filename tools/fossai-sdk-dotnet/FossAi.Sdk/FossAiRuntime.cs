using System;
using System.Runtime.CompilerServices;
using FossAi.Internal;

namespace FossAi
{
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
        public const int ApiVersion = 1;

        private static int state; // 0 - not probed yet, 1 - FossAi, 2 - not FossAi

        /// <summary>
        /// <c>true</c> if the program is executed by the FossAi runtime (<c>/bin/dotnet</c>);
        /// on Windows and in regular .NET it is <c>false</c>, and every SDK member
        /// works as a stub instead of failing.
        /// </summary>
        public static bool IsFossAi
        {
            get
            {
                if (state == 0)
                {
                    state = Probe() ? 1 : 2;
                }
                return state == 1;
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        private static bool Probe()
        {
            try
            {
                return Interop.IsHost() == 1;
            }
            catch (Exception)
            {
                // Regular .NET: the InternalCall has no implementation.
                return false;
            }
        }
    }
}
