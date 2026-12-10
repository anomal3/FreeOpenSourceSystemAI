using System;
using System.IO;

namespace FossAi.Packages
{
    /// <summary>
    /// Пакет <c>.fpk</c>, из которого запущена программа: имя, версия, разрешения.
    /// Пакет находится по пути главной сборки (<c>/opt/&lt;имя&gt;/&lt;имя&gt;.dll</c>) и
    /// его записи в реестре <c>/var/lib/pkg/&lt;имя&gt;.pkg</c>. Вне FossAi и вне пакета
    /// <see cref="IsInstalled"/> равно <c>false</c>.
    /// </summary>
    public static class CurrentPackage
    {
        private static bool loaded;
        private static string name = string.Empty;
        private static string version = string.Empty;
        private static string permissions = string.Empty;
        private static bool installed;

        /// <summary>Запущена ли программа из установленного пакета.</summary>
        public static bool IsInstalled
        {
            get
            {
                Load();
                return installed;
            }
        }

        /// <summary>Имя пакета (пустое вне пакета).</summary>
        public static string Name
        {
            get
            {
                Load();
                return name;
            }
        }

        /// <summary>Версия пакета (пустая, если неизвестна).</summary>
        public static string Version
        {
            get
            {
                Load();
                return version;
            }
        }

        /// <summary>
        /// Дано ли пакету разрешение (<c>net</c>, <c>files</c>, <c>windows</c>,
        /// <c>devices</c>, <c>jit</c>). Программа вне пакета (и на Windows) имеет
        /// всё, кроме <c>jit</c> - как в ядре.
        /// </summary>
        /// <param name="permission">Имя разрешения из манифеста.</param>
        public static bool HasPermission(string permission)
        {
            if (string.IsNullOrEmpty(permission))
            {
                return false;
            }
            Load();
            if (!installed)
            {
                return permission != "jit";
            }
            foreach (var item in permissions.Split(' '))
            {
                if (item == permission)
                {
                    return true;
                }
            }
            return false;
        }

        private static void Load()
        {
            if (loaded)
            {
                return;
            }
            loaded = true;
            if (!FossAiRuntime.IsFossAi)
            {
                return;
            }
            try
            {
                var args = Environment.GetCommandLineArgs();
                var path = args.Length > 0 ? args[0] : string.Empty;
                const string root = "/opt/";
                if (!path.StartsWith(root, StringComparison.Ordinal))
                {
                    return;
                }
                var rest = path.Substring(root.Length);
                var slash = rest.IndexOf('/');
                var package = slash < 0 ? rest : rest.Substring(0, slash);
                var record = "/var/lib/pkg/" + package + ".pkg";
                if (!File.Exists(record))
                {
                    return;
                }
                name = package;
                installed = true;
                foreach (var raw in File.ReadAllLines(record))
                {
                    var line = raw.Trim();
                    if (line.StartsWith("version=", StringComparison.Ordinal))
                    {
                        version = line.Substring("version=".Length).Trim();
                    }
                    else if (line.StartsWith("permissions=", StringComparison.Ordinal))
                    {
                        permissions = line.Substring("permissions=".Length).Trim();
                    }
                }
            }
            catch (Exception)
            {
                // Нет записи или нет чтения - ведём себя как вне пакета.
            }
        }
    }
}
