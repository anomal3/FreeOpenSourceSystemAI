// Окно выбора файла на CoreCLR (22.12): системная программа /bin/filedlg - то же окно,
// что у своей среды, Блокнота и Avalonia.FossAi, модальное к окну формы. Договор
// (crates/user-progs/src/filedlg.rs): запрос строками `ключ\tзначение` на стандартный
// ввод, ответ `\x1efiledlg-answer\tok\t<путь>` или `...\tcancel` на вывод. Запуск -
// posix_spawn (Interop/Spawn.cs из Avalonia.FossAi) в фоновом потоке; цикл форм тем
// временем рисует (Application.RunFileDialog).

using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Threading.Tasks;
using Avalonia.FossAi.Interop;

namespace System.Windows.Forms
{
    internal static partial class FreeOsFileDialog
    {
        private const string Program = "/bin/filedlg";
        private const string Answer = "\x1e" + "filedlg-answer\t";

        private static readonly List<Task<string>> Dialogs = new List<Task<string>>();
        private static readonly List<bool> Done = new List<bool>();

        // Номер окна выбора или отрицательное - не открылось.
        internal static int Start(string request, int owner)
        {
            if (!File.Exists(Program))
            {
                FreeOsWindow.Log($"file dialog failed: {Program} is not here");
                return -1;
            }
            var text = new StringBuilder(request);
            long ownerId = owner >= 0 ? FreeOsWindow.DesktopId(owner) : 0;
            text.Append("owner\t").Append(ownerId).Append('\n');
            text.Append("tag\tdotnet\n");
            string full = text.ToString();
            FreeOsWindow.Log($"file dialog over window {ownerId}");
            Task<string> task = Task.Run(() =>
            {
                string output = Spawn.Run(Program, new[] { "--stdin" }, full, out string why);
                if (output == null)
                {
                    FreeOsWindow.Log($"file dialog failed: {why}");
                    return null;
                }
                foreach (string line in output.Split('\n'))
                {
                    if (line.StartsWith(Answer, StringComparison.Ordinal))
                    {
                        string rest = line.Substring(Answer.Length).TrimEnd('\r');
                        return rest.StartsWith("ok\t", StringComparison.Ordinal) && rest.Length > 3 ? rest.Substring(3) : null;
                    }
                }
                return null;
            });
            Dialogs.Add(task);
            Done.Add(false);
            return Dialogs.Count - 1;
        }

        // 0 - ещё открыто, 1 - выбран путь, 2 - отмена.
        internal static int Poll(int dialog, out string path)
        {
            path = null;
            if (dialog < 0 || dialog >= Dialogs.Count || Done[dialog])
            {
                return 2;
            }
            Task<string> task = Dialogs[dialog];
            if (!task.IsCompleted)
            {
                return 0;
            }
            Done[dialog] = true;
            path = task.IsCompletedSuccessfully ? task.Result : null;
            FreeOsWindow.Log(path == null ? "file dialog: cancelled" : $"file dialog: chosen {path}");
            return path == null ? 2 : 1;
        }
    }
}
