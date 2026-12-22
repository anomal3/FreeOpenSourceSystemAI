// "Открыть" / "Сохранить как" / "Выбор папки" of FossAi for Avalonia's StorageProvider: the system
// program /bin/filedlg (the same window as Notepad and WinForms have), modal over the program's
// window. The contract (crates/user-progs/src/filedlg.rs): the request as `key\tvalue` lines on
// the standard input, the answer `\x1efiledlg-answer\tok\t<path>` or `...\tcancel` on the output.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading.Tasks;
using Avalonia.Platform.Storage;

namespace Avalonia.FossAi
{
    internal sealed class FossAiStorageProvider : IStorageProvider
    {
        private const string Program = "/bin/filedlg";
        private const string Answer = "\x1e" + "filedlg-answer\t";

        private static readonly Type? FileType = typeof(IStorageProvider).Assembly.GetType("Avalonia.Platform.Storage.FileIO.BclStorageFile");
        private static readonly Type? FolderType = typeof(IStorageProvider).Assembly.GetType("Avalonia.Platform.Storage.FileIO.BclStorageFolder");

        private readonly FossAiWindow _owner;
        private readonly long _ownerId;

        public FossAiStorageProvider(FossAiWindow owner, long ownerId)
        {
            _owner = owner;
            _ownerId = ownerId;
        }

        public bool CanOpen => File.Exists(Program);
        public bool CanSave => File.Exists(Program);
        public bool CanPickFolder => File.Exists(Program);

        public async Task<IReadOnlyList<IStorageFile>> OpenFilePickerAsync(FilePickerOpenOptions options)
        {
            var path = await Ask("open", options.Title, options.SuggestedStartLocation, null, options.FileTypeFilter, null);
            return path == null ? Array.Empty<IStorageFile>() : new[] { MakeFile(path) };
        }

        public async Task<IStorageFile?> SaveFilePickerAsync(FilePickerSaveOptions options)
        {
            var path = await Ask("save", options.Title, options.SuggestedStartLocation, options.SuggestedFileName, options.FileTypeChoices, options.DefaultExtension);
            return path == null ? null : MakeFile(path);
        }

        public async Task<SaveFilePickerResult> SaveFilePickerWithResultAsync(FilePickerSaveOptions options)
        {
            var file = await SaveFilePickerAsync(options);
            return new SaveFilePickerResult { File = file };
        }

        public async Task<IReadOnlyList<IStorageFolder>> OpenFolderPickerAsync(FolderPickerOpenOptions options)
        {
            var path = await Ask("folder", options.Title, options.SuggestedStartLocation, null, null, null);
            return path == null ? Array.Empty<IStorageFolder>() : new[] { MakeFolder(path) };
        }

        public Task<IStorageBookmarkFile?> OpenFileBookmarkAsync(string bookmark) => Task.FromResult<IStorageBookmarkFile?>(null);

        public Task<IStorageBookmarkFolder?> OpenFolderBookmarkAsync(string bookmark) => Task.FromResult<IStorageBookmarkFolder?>(null);

        public Task<IStorageFile?> TryGetFileFromPathAsync(Uri filePath)
        {
            var path = filePath.IsAbsoluteUri ? filePath.LocalPath : filePath.OriginalString;
            return Task.FromResult<IStorageFile?>(File.Exists(path) ? MakeFile(path) : null);
        }

        public Task<IStorageFolder?> TryGetFolderFromPathAsync(Uri folderPath)
        {
            var path = folderPath.IsAbsoluteUri ? folderPath.LocalPath : folderPath.OriginalString;
            return Task.FromResult<IStorageFolder?>(Directory.Exists(path) ? MakeFolder(path) : null);
        }

        public Task<IStorageFolder?> TryGetWellKnownFolderAsync(WellKnownFolder wellKnownFolder)
        {
            var home = Environment.GetEnvironmentVariable("HOME") ?? "/home";
            var path = wellKnownFolder switch
            {
                WellKnownFolder.Desktop => Path.Combine(home, "Desktop"),
                WellKnownFolder.Documents => Path.Combine(home, "Documents"),
                WellKnownFolder.Downloads => Path.Combine(home, "Downloads"),
                WellKnownFolder.Music => Path.Combine(home, "Music"),
                WellKnownFolder.Pictures => Path.Combine(home, "Pictures"),
                WellKnownFolder.Videos => Path.Combine(home, "Videos"),
                _ => home,
            };
            return Task.FromResult<IStorageFolder?>(Directory.Exists(path) ? MakeFolder(path) : MakeFolder(home));
        }

        private static IStorageFile MakeFile(string path) => (IStorageFile)Activator.CreateInstance(FileType!, BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance, null, new object[] { new FileInfo(path) }, null)!;

        private static IStorageFolder MakeFolder(string path) => (IStorageFolder)Activator.CreateInstance(FolderType!, BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance, null, new object[] { new DirectoryInfo(path) }, null)!;

        private static string Clean(string? text) => (text ?? string.Empty).Replace('\n', ' ').Replace('\r', ' ').Replace('\t', ' ');

        private async Task<string?> Ask(string mode, string? title, IStorageFolder? start, string? name, IReadOnlyList<FilePickerFileType>? types, string? extension)
        {
            var request = new StringBuilder();
            request.Append("mode\t").Append(mode).Append('\n');
            request.Append("owner\t").Append(_ownerId).Append('\n');
            request.Append("tag\t").Append(Clean(Process.GetCurrentProcess().ProcessName)).Append('\n');
            if (!string.IsNullOrWhiteSpace(title))
            {
                request.Append("title\t").Append(Clean(title)).Append('\n');
            }
            var dir = start?.TryGetLocalPath();
            if (!string.IsNullOrEmpty(dir))
            {
                request.Append("dir\t").Append(Clean(dir)).Append('\n');
            }
            if (!string.IsNullOrEmpty(name))
            {
                request.Append("name\t").Append(Clean(name)).Append('\n');
            }
            foreach (var type in types ?? Array.Empty<FilePickerFileType>())
            {
                var exts = (type.Patterns ?? Array.Empty<string>())
                    .Select(p => p.Trim().TrimStart('*').TrimStart('.'))
                    .Where(p => p.Length > 0 && p != "*")
                    .Select(Clean);
                request.Append("filter\t").Append(Clean(type.Name)).Append('\t').Append(string.Join(";", exts)).Append('\n');
            }
            request.Append("index\t0\n");
            request.Append("extension\t").Append(mode == "save" || !string.IsNullOrEmpty(extension) ? '1' : '0').Append('\n');

            FossAiPlatform.Log($"file dialog '{mode}' over window {_ownerId}");
            var (output, error) = await Task.Run(() =>
            {
                var text = Interop.Spawn.Run(Program, new[] { "--stdin" }, request.ToString(), out var why);
                return (text, why);
            });
            if (output == null)
            {
                FossAiPlatform.Log($"file dialog: {Program} did not start: {error}");
                return null;
            }
            string? chosen = null;
            foreach (var line in output.Split('\n'))
            {
                if (line.StartsWith(Answer, StringComparison.Ordinal))
                {
                    var rest = line.Substring(Answer.Length).TrimEnd('\r');
                    chosen = rest.StartsWith("ok\t", StringComparison.Ordinal) && rest.Length > 3 ? rest.Substring(3) : null;
                    break;
                }
            }
            FossAiPlatform.Log(chosen == null ? "file dialog: cancelled" : $"file dialog: chosen {chosen}");
            _ = _owner;
            return chosen;
        }
    }
}
