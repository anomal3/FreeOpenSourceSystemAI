using System;
using FossAi.Internal;

namespace FossAi.SystemInfo
{
    /// <summary>
    /// Information about the OS and the computer. On Windows these are the values of Windows itself.
    /// </summary>
    public static class Machine
    {
        private const int KeyVersion = 0;
        private const int KeyArchitecture = 1;
        private const int KeyHostname = 2;
        private const int KeyUser = 3;

        /// <summary>OS name: <c>FossAi</c> (<c>Windows</c> on Windows).</summary>
        public static string OsName => FossAiRuntime.IsFossAi ? "FossAi" : "Windows";

        /// <summary>OS version as text, for example <c>0.9.1205</c>.</summary>
        public static string OsVersion =>
            FossAiRuntime.IsFossAi ? Text(KeyVersion, "unknown") : Environment.OSVersion.Version.ToString();

        /// <summary>Architecture: <c>x86_64</c> or <c>aarch64</c>.</summary>
        public static string Architecture =>
            FossAiRuntime.IsFossAi ? Text(KeyArchitecture, "unknown") : Environment.Is64BitOperatingSystem ? "x86_64" : "x86";

        /// <summary>Computer name.</summary>
        public static string MachineName =>
            FossAiRuntime.IsFossAi ? Text(KeyHostname, "fossai") : Environment.MachineName;

        /// <summary>Name of the signed-in user (<c>root</c> on a live system).</summary>
        public static string UserName =>
            FossAiRuntime.IsFossAi ? Text(KeyUser, "root") : Environment.UserName;

        private static string Text(int key, string fallback) => Interop.SystemText(key) ?? fallback;
    }
}
