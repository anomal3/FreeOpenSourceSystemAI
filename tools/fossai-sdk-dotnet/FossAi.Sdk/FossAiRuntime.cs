using System;
using System.Runtime.CompilerServices;
using FossAi.Internal;

namespace FossAi
{
    /// <summary>
    /// Где работает программа: в FossAi или, например, в Visual Studio на Windows.
    /// </summary>
    public static class FossAiRuntime
    {
        /// <summary>
        /// Версия API этого SDK. Растёт, когда появляются новые члены; старые
        /// остаются. Совпадает с <c>fossai_sdk::API_VERSION</c> Rust-SDK.
        /// </summary>
        public const int ApiVersion = 1;

        private static int state; // 0 - не проверяли, 1 - FossAi, 2 - нет

        /// <summary>
        /// <c>true</c>, если программу исполняет среда FossAi (<c>/bin/dotnet</c>);
        /// на Windows и в обычном .NET - <c>false</c>, и все члены SDK работают
        /// заглушками, а не падают.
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
                // Обычный .NET: у InternalCall нет реализации.
                return false;
            }
        }
    }
}
