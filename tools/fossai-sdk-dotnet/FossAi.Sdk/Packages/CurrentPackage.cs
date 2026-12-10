using System;
using System.IO;

namespace FossAi.Packages
{
    /// <summary>
    /// The <c>.fpk</c> package the program was started from: name, version, permissions.
    /// The package is found by the path of the main assembly (<c>/opt/&lt;name&gt;/&lt;name&gt;.dll</c>)
    /// and its record in the registry <c>/var/lib/pkg/&lt;name&gt;.pkg</c>. Outside FossAi and
    /// outside a package <see cref="IsInstalled"/> is <c>false</c>.
    /// </summary>
    public static class CurrentPackage
    {
        private static bool loaded;
        private static string name = string.Empty;
        private static string version = string.Empty;
        private static string permissions = string.Empty;
        private static bool installed;

        /// <summary>Whether the program runs from an installed package.</summary>
        public static bool IsInstalled
        {
            get
            {
                Load();
                return installed;
            }
        }

        /// <summary>Package name (empty outside a package).</summary>
        public static string Name
        {
            get
            {
                Load();
                return name;
            }
        }

        /// <summary>Package version (empty if unknown).</summary>
        public static string Version
        {
            get
            {
                Load();
                return version;
            }
        }

        /// <summary>
        /// Whether the package has been granted a permission (<c>net</c>, <c>files</c>, <c>windows</c>,
        /// <c>devices</c>, <c>jit</c>). A program outside a package (and on Windows) has
        /// everything except <c>jit</c>, as in the kernel.
        /// </summary>
        /// <param name="permission">Permission name from the manifest.</param>
        /// <returns><c>true</c> if the permission is granted.</returns>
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
                // No record or no read access - behave as if outside a package.
            }
        }
    }
}
