using System;
using FossAi.Internal;

namespace FossAi.SystemInfo
{
    /// <summary>
    /// Сведения об ОС и компьютере. На Windows - значения самой Windows.
    /// </summary>
    public static class Machine
    {
        private const int KeyVersion = 0;
        private const int KeyArchitecture = 1;
        private const int KeyHostname = 2;
        private const int KeyUser = 3;

        /// <summary>Название ОС: <c>FossAi</c> (на Windows - <c>Windows</c>).</summary>
        public static string OsName => FossAiRuntime.IsFossAi ? "FossAi" : "Windows";

        /// <summary>Версия ОС словами, например <c>0.9.1205</c>.</summary>
        public static string OsVersion =>
            FossAiRuntime.IsFossAi ? Text(KeyVersion, "unknown") : Environment.OSVersion.Version.ToString();

        /// <summary>Архитектура: <c>x86_64</c> или <c>aarch64</c>.</summary>
        public static string Architecture =>
            FossAiRuntime.IsFossAi ? Text(KeyArchitecture, "unknown") : Environment.Is64BitOperatingSystem ? "x86_64" : "x86";

        /// <summary>Имя компьютера.</summary>
        public static string MachineName =>
            FossAiRuntime.IsFossAi ? Text(KeyHostname, "fossai") : Environment.MachineName;

        /// <summary>Имя того, кто вошёл в систему (<c>root</c> у живой системы).</summary>
        public static string UserName =>
            FossAiRuntime.IsFossAi ? Text(KeyUser, "root") : Environment.UserName;

        private static string Text(int key, string fallback) => Interop.SystemText(key) ?? fallback;
    }
}
